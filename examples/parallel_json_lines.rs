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
use std::ops::Range;
use std::time::Instant;

/// What each thread computes from its lines: how many, and the sum of `n`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Totals {
    lines: usize,
    sum: u64,
}

/// Parses `data[range]`. An error is reported against the whole input, not the
/// chunk: its byte offset is shifted by where the chunk starts, and its line by
/// the number of lines before it (counted only when there is an error to report).
fn parse_chunk(data: &[u8], range: Range<usize>) -> Result<Totals, String> {
    let mut totals = Totals::default();
    for line in blazingly_json::json_lines::<_, Value>(&data[range.clone()]) {
        let value = line.map_err(|error| locate(data, range.start, error))?;
        totals.lines += 1;
        totals.sum += value["n"].as_u64().unwrap_or(0);
    }
    Ok(totals)
}

/// Formats an error found in the chunk that starts at `base` as a position in
/// the whole input.
#[allow(clippy::naive_bytecount)] // runs once, on an error, to keep the example dependency-free
fn locate(data: &[u8], base: usize, error: blazingly_json::Error) -> String {
    let line = error.line() + data[..base].iter().filter(|&&b| b == b'\n').count();
    let column = error.column();
    // The message ends with the chunk's own " at line L column C"; leave it off.
    let text = error.to_string();
    let message = text
        .rsplit_once(" at line ")
        .map_or(&*text, |(head, _)| head);
    match error.with_base_offset(base).byte_offset() {
        Some(offset) => format!("line {line} column {column}, byte offset {offset}: {message}"),
        None => format!("line {line} column {column}: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_in_a_later_chunk_is_located_in_the_whole_input() {
        let data = b"{\"n\":1}\n{\"n\":2}\n{\"n\":3}\n{\"n\":x}\n";
        let whole = parse_chunk(data, 0..data.len()).unwrap_err();
        for parts in 1..=4 {
            let ranges = split_at_line_ends(data, parts);
            let failed: Vec<String> = ranges
                .iter()
                .filter_map(|range| parse_chunk(data, range.clone()).err())
                .collect();
            assert_eq!(failed, [whole.clone()], "{parts} parts");
        }
        assert!(
            whole.starts_with("line 4 column 6, byte offset 29"),
            "{whole}"
        );
    }
}

/// Cuts `data` into at most `parts` ranges that each end at a `\n` (or at the
/// end of the data), so no line is split between two threads.
fn split_at_line_ends(data: &[u8], parts: usize) -> Vec<Range<usize>> {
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
            chunks.push(start..end);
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
    let one = parse_chunk(&data, 0..data.len())?;
    let one_time = started.elapsed();

    let started = Instant::now();
    let chunks = split_at_line_ends(&data, threads);
    let many = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|range| scope.spawn(|| parse_chunk(&data, range.clone())))
            .collect();
        let mut total = Totals::default();
        for handle in handles {
            let part = handle.join().expect("a parser thread panicked")?;
            total.lines += part.lines;
            total.sum += part.sum;
        }
        Ok::<_, String>(total)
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
