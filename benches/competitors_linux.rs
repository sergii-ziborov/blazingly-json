//! Cross-engine snapshot for the protocol fixture on any host.
//!
//! `simd-json` lives in `bench-simd/` so it is not an `--all-features`
//! dependency of this crate. That crate measures a copied buffer and a
//! prepared mutable buffer separately.
//!
//! The Serde typed rows use a borrowed model that ignores envelope fields.
//! When the `derive` feature is on, `JsonObject` rows use the full wire
//! shape so the exact-layout recognizer can hit.

use serde::Deserialize;
use std::hint::black_box;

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

#[cfg(feature = "derive")]
mod exact {
    use blazingly_json::JsonObject;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq, JsonObject)]
    pub struct Call<'a> {
        pub jsonrpc: &'a str,
        pub id: &'a str,
        pub method: &'a str,
        pub params: Params<'a>,
    }

    #[derive(Debug, Deserialize, PartialEq, JsonObject)]
    pub struct Params<'a> {
        pub name: &'a str,
        pub arguments: Arguments<'a>,
    }

    #[derive(Debug, Deserialize, PartialEq, JsonObject)]
    pub struct Arguments<'a> {
        pub query: &'a str,
        pub limit: u64,
        pub include_source: bool,
    }
}

fn median_ns(iters: u32, mut body: impl FnMut()) -> f64 {
    let mut samples = Vec::new();
    for _ in 0..iters {
        let start = std::time::Instant::now();
        for _ in 0..1_000 {
            body();
        }
        samples.push(start.elapsed().as_secs_f64() * 1e9 / 1_000.0);
    }
    samples.sort_by(|left, right| left.partial_cmp(right).unwrap());
    samples[samples.len() / 2]
}

fn fmt(ns: f64) -> String {
    format!("{ns:.2} ns")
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
        "{:36} {}",
        "blazingly from_str typed",
        fmt(median_ns(21, || {
            black_box(blazingly_json::from_str::<Call<'_>>(black_box(TOOL_CALL)).unwrap());
        }))
    );
    println!(
        "{:36} {}",
        "serde_json from_str typed",
        fmt(median_ns(21, || {
            black_box(serde_json::from_str::<Call<'_>>(black_box(TOOL_CALL)).unwrap());
        }))
    );

    #[cfg(feature = "derive")]
    {
        use blazingly_json::JsonObject;
        let exact = exact::Call::from_json_str(TOOL_CALL).unwrap();
        let recognized = exact::Call::recognize_str(TOOL_CALL).expect("exact layout must hit");
        assert_eq!(exact, recognized);
        assert_eq!(exact, exact::Call::decode_str(TOOL_CALL).unwrap());

        println!(
            "{:36} {}",
            "JsonObject from_json_str exact",
            fmt(median_ns(21, || {
                black_box(exact::Call::from_json_str(black_box(TOOL_CALL)).unwrap());
            }))
        );
        println!(
            "{:36} {}",
            "JsonObject recognize_str exact",
            fmt(median_ns(21, || {
                black_box(exact::Call::recognize_str(black_box(TOOL_CALL)).unwrap());
            }))
        );
        println!(
            "{:36} {}",
            "serde_json from_str exact model",
            fmt(median_ns(21, || {
                black_box(serde_json::from_str::<exact::Call<'_>>(black_box(TOOL_CALL)).unwrap());
            }))
        );
    }

    println!(
        "{:36} {}",
        "blazingly from_slice Value",
        fmt(median_ns(21, || {
            black_box(
                blazingly_json::from_slice::<blazingly_json::Value>(black_box(bytes)).unwrap(),
            );
        }))
    );
    println!(
        "{:36} {}",
        "serde_json from_slice Value",
        fmt(median_ns(21, || {
            black_box(serde_json::from_slice::<serde_json::Value>(black_box(bytes)).unwrap());
        }))
    );
}
