//! Parsing a JSON Lines file on every core, with `std::thread::scope` and no
//! other dependency.
//!
//! The library keeps no global or thread-local state, so independent parses
//! never contend: the input is read once, cut into one chunk per thread at
//! line ends, and each thread parses its own chunk with its own
//! [`blazingly_json::json_lines`] reader.
//!
//! ```text
//! cargo run --release --example parallel_json_lines            # generated input
//! cargo run --release --example parallel_json_lines -- FILE    # a JSON Lines file
//! ```

use blazingly_json::Value;
use std::fmt::Write as _;
use std::time::Instant;

/// What each thread computes from its lines: how many, and the sum of `n`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Totals {
    lines: usize,
    sum: u64,
}

fn parse_chunk(chunk: &[u8]) -> Result<Totals, blazingly_json::Error> {
    let mut totals = Totals::default();
    for line in blazingly_json::json_lines::<_, Value>(chunk) {
        let value = line?;
        totals.lines += 1;
        totals.sum += value["n"].as_u64().unwrap_or(0);
    }
    Ok(totals)
}

/// Cuts `data` into at most `parts` chunks that each end at a `\n` (or at the
/// end of the data), so no line is split between two threads.
fn split_at_line_ends(data: &[u8], parts: usize) -> Vec<&[u8]> {
    let mut chunks = Vec::with_capacity(parts);
    let mut start = 0;
    for part in 1..=parts {
        let mut end = if part == parts {
            data.len()
        } else {
            data.len() / parts * part
        };
        end = end.max(start);
        while end < data.len() && (end == 0 || data[end - 1] != b'\n') {
            end += 1;
        }
        if end > start {
            chunks.push(&data[start..end]);
            start = end;
        }
    }
    chunks
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data = if let Some(path) = std::env::args().nth(1) {
        std::fs::read(path)?
    } else {
        let mut text = String::new();
        for n in 0..400_000_u32 {
            writeln!(
                text,
                r#"{{"n":{n},"name":"device {n}","ok":true,"readings":[1.5,2.25,{n}]}}"#
            )?;
        }
        text.into_bytes()
    };
    let threads = std::thread::available_parallelism().map_or(1, usize::from);

    let started = Instant::now();
    let one = parse_chunk(&data)?;
    let one_time = started.elapsed();

    let started = Instant::now();
    let chunks = split_at_line_ends(&data, threads);
    let many = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| scope.spawn(|| parse_chunk(chunk)))
            .collect();
        let mut total = Totals::default();
        for handle in handles {
            let part = handle.join().expect("a parser thread panicked")?;
            total.lines += part.lines;
            total.sum += part.sum;
        }
        Ok::<_, blazingly_json::Error>(total)
    })?;
    let many_time = started.elapsed();

    assert_eq!(many, one, "the chunks add up to the whole input");
    #[allow(clippy::cast_precision_loss)]
    let megabytes = data.len() as f64 / 1e6;
    println!(
        "{} lines, {megabytes:.1} MB, sum of n = {}",
        one.lines, one.sum
    );
    println!(
        "1 thread: {:.1} ms ({:.0} MB/s)",
        one_time.as_secs_f64() * 1e3,
        megabytes / one_time.as_secs_f64()
    );
    println!(
        "{} threads: {:.1} ms ({:.0} MB/s)",
        chunks.len(),
        many_time.as_secs_f64() * 1e3,
        megabytes / many_time.as_secs_f64()
    );
    Ok(())
}
