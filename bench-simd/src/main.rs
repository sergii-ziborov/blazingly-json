//! simd-json numbers for the same typed fixture.
//!
//! Copy-then-parse is what a caller pays when the request bytes are immutable.
//! Prepared-mutable is only valid when the application already owns a scratch
//! buffer; it is reported separately so it is neither always taxed nor given
//! away for free.

use serde::Deserialize;
use std::hint::black_box;
use std::time::{Duration, Instant};

const TOOL_CALL: &str = r#"{"jsonrpc":"2.0","id":"req-7","method":"tools/call","params":{"name":"query_graph","arguments":{"query":"entry points","limit":20,"include_source":true}}}"#;

#[derive(Debug, Deserialize, PartialEq)]
struct Call<'a> {
    method: &'a str,
    params: Params<'a>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Params<'a> {
    name: &'a str,
    arguments: Arguments<'a>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Arguments<'a> {
    query: &'a str,
    limit: u64,
    include_source: bool,
}

fn median(mut body: impl FnMut()) -> Duration {
    let mut samples = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        for _ in 0..1_000 {
            body();
        }
        samples.push(start.elapsed() / 1_000);
    }
    samples.sort();
    samples[samples.len() / 2]
}

fn fmt(duration: Duration) -> String {
    format!("{:.2} ns", duration.as_secs_f64() * 1e9)
}

fn main() {
    let bytes = TOOL_CALL.as_bytes();
    let ours = blazingly_json::from_str::<Call<'_>>(TOOL_CALL).unwrap();
    let mut scratch = bytes.to_vec();
    let simd = simd_json::serde::from_slice::<Call<'_>>(&mut scratch).unwrap();
    assert_eq!(ours, simd);

    println!(
        "simd-json ({host}, 1 000 calls / sample, 21 samples)",
        host = std::env::consts::ARCH
    );
    println!(
        "{:28} {}",
        "blazingly from_str typed",
        fmt(median(|| {
            black_box(blazingly_json::from_str::<Call<'_>>(black_box(TOOL_CALL)).unwrap());
        }))
    );
    println!(
        "{:28} {}",
        "simd-json copy then parse",
        fmt(median(|| {
            let mut owned = bytes.to_vec();
            black_box(simd_json::serde::from_slice::<Call<'_>>(&mut owned).unwrap());
        }))
    );
    let mut prepared = bytes.to_vec();
    println!(
        "{:28} {}",
        "simd-json prepared mutable",
        fmt(median(|| {
            prepared.copy_from_slice(bytes);
            black_box(simd_json::serde::from_slice::<Call<'_>>(&mut prepared).unwrap());
        }))
    );
}
