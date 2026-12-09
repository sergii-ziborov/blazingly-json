//! Streams the elements of a top-level JSON array from a file, standard input
//! or a built-in sample, one element at a time, so memory stays proportional
//! to the largest element and not to the array.
//!
//! ```text
//! cargo run --release --example array_stream [path | -]
//! ```
//!
//! With no argument it reads a small sample. `-` reads standard input, for
//! example `curl -s https://example.com/big.json | cargo run --release
//! --example array_stream -`. Each element must be an object with a numeric
//! `id`; the program prints how many elements it saw and the sum of their ids,
//! or the position of the first error.

use std::fs::File;
use std::io::{self, Read};

use blazingly_json::{array_from_reader_with, Limits};
use serde::Deserialize;

#[derive(Deserialize)]
struct Record {
    id: u64,
}

const SAMPLE: &str = r#"[
    {"id": 1, "name": "first"},
    {"id": 2, "name": "second", "tags": ["a", "b"]},
    {"id": 3}
]"#;

fn run(reader: impl Read) {
    // No element may be longer than 1 MiB: that bounds the memory the stream
    // uses (the limit applies to one element, not to the array).
    let limits = Limits::DEFAULT.max_input(1 << 20);
    let mut stream = array_from_reader_with::<_, Record>(reader, limits);
    let (mut count, mut sum) = (0_u64, 0_u64);
    for item in &mut stream {
        match item {
            Ok(record) => {
                count += 1;
                sum += record.id;
            }
            Err(error) => {
                // Positions refer to the whole input, not to one element.
                eprintln!(
                    "error after {count} elements: {error} (byte {})",
                    error.byte_offset().unwrap_or_default()
                );
                return;
            }
        }
    }
    println!(
        "{count} elements, sum of ids {sum}, {} bytes read",
        stream.byte_offset()
    );
}

fn main() -> io::Result<()> {
    match std::env::args().nth(1).as_deref() {
        None => run(SAMPLE.as_bytes()),
        Some("-") => run(io::stdin().lock()),
        // No BufReader needed: the stream reads in 64 KiB pieces.
        Some(path) => run(File::open(path)?),
    }
    Ok(())
}
