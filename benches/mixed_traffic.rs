//! Mixed-traffic codec bench: one model, four decoders, a shuffled stream.
//!
//! The same `ToolCall` is decoded through:
//! - `JsonObject::from_json_slice` (exact layout, then fallback)
//! - `JsonObject::decode_slice` (forced general decoder)
//! - `blazingly_json::from_slice` (Serde)
//! - `serde_json::from_slice`
//!
//! Valid near-misses (whitespace, reorder, extra field) stay in the success
//! stream. Truncated input is measured separately as error work.

use blazingly_json::JsonObject;
use serde::Deserialize;
use std::hint::black_box;
use std::time::Instant;

const HIT: &str =
    r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true}}"#;
const WHITESPACE: &str = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source": true}}"#;
const REORDERED: &str =
    r#"{"params":{"include_source":true,"limit":20,"query":"entry points"},"method":"tools/call"}"#;
const EXTRA_FIELD: &str = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true,"extra":1}}"#;
const OPTIONAL_ABSENT: &str = r#"{"method":"ping"}"#;
const OPTIONAL_PRESENT: &str = r#"{"method":"ping","id":7}"#;
const OPTIONAL_SPACED: &str = r#"{ "method" : "ping" , "id" : 7 }"#;
const UNICODE: &str =
    r#"{"method":"tools/call","params":{"query":"вход","limit":20,"include_source":true}}"#;
const ESCAPED: &str = r#"{"method":"tools/call","params":{"query":"entry\tpoints","limit":20,"include_source":true}}"#;
const LATE_MISS: &str =
    r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true"#;

const SUCCESS: &[&str] = &[
    HIT,
    WHITESPACE,
    REORDERED,
    EXTRA_FIELD,
    OPTIONAL_ABSENT,
    OPTIONAL_PRESENT,
    OPTIONAL_SPACED,
    UNICODE,
    ESCAPED,
    HIT,
    OPTIONAL_PRESENT,
    WHITESPACE,
    REORDERED,
    HIT,
    OPTIONAL_ABSENT,
    ESCAPED,
];

#[derive(Debug, PartialEq, JsonObject, Deserialize)]
struct Ping<'a> {
    method: &'a str,
    #[serde(default)]
    id: Option<u64>,
}

#[derive(Debug, PartialEq, JsonObject, Deserialize)]
struct Arguments<'a> {
    #[serde(borrow)]
    query: std::borrow::Cow<'a, str>,
    limit: u64,
    include_source: bool,
}

#[derive(Debug, PartialEq, JsonObject, Deserialize)]
struct ToolCall<'a> {
    method: &'a str,
    params: Arguments<'a>,
}

fn median_ns(iters: u32, mut body: impl FnMut()) -> f64 {
    let mut samples = Vec::new();
    for _ in 0..iters {
        let start = Instant::now();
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
    for input in SUCCESS {
        let via_object = if input.contains("tools/call") {
            ToolCall::from_json_str(input).unwrap();
        } else {
            Ping::from_json_str(input).unwrap();
        };
        black_box(via_object);
        if input.contains("tools/call") {
            let object = ToolCall::from_json_str(input).unwrap();
            let forced = ToolCall::decode_str(input).unwrap();
            let ours = blazingly_json::from_str::<ToolCall<'_>>(input).unwrap();
            let reference = serde_json::from_str::<ToolCall<'_>>(input).unwrap();
            assert_eq!(object, forced);
            assert_eq!(object, ours);
            assert_eq!(object, reference);
        } else {
            let object = Ping::from_json_str(input).unwrap();
            let forced = Ping::decode_str(input).unwrap();
            let ours = blazingly_json::from_str::<Ping<'_>>(input).unwrap();
            let reference = serde_json::from_str::<Ping<'_>>(input).unwrap();
            assert_eq!(object, forced);
            assert_eq!(object, ours);
            assert_eq!(object, reference);
        }
    }
    println!(
        "mixed traffic ({host}, 1 000 calls / sample, 21 samples)",
        host = std::env::consts::ARCH
    );
    println!("cpu={} rustc-host features=derive", std::env::consts::ARCH);

    let compact = HIT.as_bytes();
    println!(
        "{:36} {}",
        "JsonObject from_json_slice compact",
        fmt(median_ns(21, || {
            black_box(ToolCall::from_json_slice(black_box(compact)).unwrap());
        }))
    );
    println!(
        "{:36} {}",
        "JsonObject decode_slice compact",
        fmt(median_ns(21, || {
            black_box(ToolCall::decode_slice(black_box(compact)).unwrap());
        }))
    );
    println!(
        "{:36} {}",
        "blazingly from_slice compact",
        fmt(median_ns(21, || {
            black_box(blazingly_json::from_slice::<ToolCall<'_>>(black_box(compact)).unwrap());
        }))
    );
    println!(
        "{:36} {}",
        "serde_json from_slice compact",
        fmt(median_ns(21, || {
            black_box(serde_json::from_slice::<ToolCall<'_>>(black_box(compact)).unwrap());
        }))
    );

    let mut object_index = 0usize;
    println!(
        "{:36} {}",
        "JsonObject shuffled success",
        fmt(median_ns(21, || {
            let input = SUCCESS[object_index % SUCCESS.len()];
            object_index += 1;
            if input.contains("tools/call") {
                black_box(ToolCall::from_json_slice(black_box(input.as_bytes())).unwrap());
            } else {
                black_box(Ping::from_json_slice(black_box(input.as_bytes())).unwrap());
            }
        }))
    );
    let mut decode_index = 0usize;
    println!(
        "{:36} {}",
        "JsonObject decode shuffled",
        fmt(median_ns(21, || {
            let input = SUCCESS[decode_index % SUCCESS.len()];
            decode_index += 1;
            if input.contains("tools/call") {
                black_box(ToolCall::decode_slice(black_box(input.as_bytes())).unwrap());
            } else {
                black_box(Ping::decode_slice(black_box(input.as_bytes())).unwrap());
            }
        }))
    );
    let mut ours_index = 0usize;
    println!(
        "{:36} {}",
        "blazingly from_slice shuffled",
        fmt(median_ns(21, || {
            let input = SUCCESS[ours_index % SUCCESS.len()];
            ours_index += 1;
            if input.contains("tools/call") {
                black_box(
                    blazingly_json::from_slice::<ToolCall<'_>>(black_box(input.as_bytes()))
                        .unwrap(),
                );
            } else {
                black_box(
                    blazingly_json::from_slice::<Ping<'_>>(black_box(input.as_bytes())).unwrap(),
                );
            }
        }))
    );
    let mut serde_index = 0usize;
    println!(
        "{:36} {}",
        "serde_json from_slice shuffled",
        fmt(median_ns(21, || {
            let input = SUCCESS[serde_index % SUCCESS.len()];
            serde_index += 1;
            if input.contains("tools/call") {
                black_box(
                    serde_json::from_slice::<ToolCall<'_>>(black_box(input.as_bytes())).unwrap(),
                );
            } else {
                black_box(serde_json::from_slice::<Ping<'_>>(black_box(input.as_bytes())).unwrap());
            }
        }))
    );
    println!(
        "{:36} {}",
        "JsonObject truncated error",
        fmt(median_ns(21, || {
            black_box(ToolCall::from_json_str(black_box(LATE_MISS)).unwrap_err());
        }))
    );
}
