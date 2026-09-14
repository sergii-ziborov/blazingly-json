//! Cross-engine snapshot for the protocol fixture on any host.
//!
//! `simd-json` lives in `bench-simd/` so it is not an `--all-features`
//! dependency of this crate. That crate measures a copied buffer and a
//! prepared mutable buffer separately.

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

fn median(iters: u32, mut body: impl FnMut()) -> Duration {
    let mut samples = Vec::new();
    for _ in 0..iters {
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
    let reference = serde_json::from_str::<Call<'_>>(TOOL_CALL).unwrap();
    assert_eq!(ours, reference);

    println!(
        "competitors ({host}, 1 000 calls / sample, 21 samples)",
        host = std::env::consts::ARCH
    );
    println!(
        "{:28} {}",
        "blazingly from_str typed",
        fmt(median(21, || {
            black_box(blazingly_json::from_str::<Call<'_>>(black_box(TOOL_CALL)).unwrap());
        }))
    );
    println!(
        "{:28} {}",
        "serde_json from_str typed",
        fmt(median(21, || {
            black_box(serde_json::from_str::<Call<'_>>(black_box(TOOL_CALL)).unwrap());
        }))
    );
    println!(
        "{:28} {}",
        "blazingly from_slice Value",
        fmt(median(21, || {
            black_box(
                blazingly_json::from_slice::<blazingly_json::Value>(black_box(bytes)).unwrap(),
            );
        }))
    );
    println!(
        "{:28} {}",
        "serde_json from_slice Value",
        fmt(median(21, || {
            black_box(serde_json::from_slice::<serde_json::Value>(black_box(bytes)).unwrap());
        }))
    );
}
