//! Compare quote-then-validate (memchr) with the shared SWAR special-byte scan.
//!
//! This does not change the canonical scanner. It only measures the two
//! strategies on the lengths that matter for protocol strings.

use blazingly_json::__find_string_special;
use std::hint::black_box;
use std::time::{Duration, Instant};

fn memchr_then_validate(input: &[u8]) -> Option<usize> {
    let end = memchr::memchr(b'"', input)?;
    let value = &input[..end];
    if value.iter().any(|byte| *byte == b'\\' || *byte < 0x20) {
        None
    } else {
        Some(end)
    }
}

fn swar_until_quote(input: &[u8]) -> Option<usize> {
    match __find_string_special(input) {
        Some(end) if input.get(end) == Some(&b'"') => Some(end),
        _ => None,
    }
}

fn payload(kind: &str, inner_len: usize) -> Vec<u8> {
    let mut body = match kind {
        "ascii" => vec![b'x'; inner_len],
        "unicode" => "ф".repeat(inner_len.max(1) / 2).into_bytes(),
        "escaped" => {
            let mut bytes = vec![b'x'; inner_len.max(2)];
            bytes[inner_len / 2] = b'\\';
            bytes[inner_len / 2 + 1] = b'n';
            bytes
        }
        _ => unreachable!(),
    };
    if kind == "unicode" && body.len() > inner_len {
        body.truncate(inner_len);
    }
    body.extend_from_slice(br#"""#);
    body
}

fn median(input: &[u8], scan: impl Fn(&[u8]) -> Option<usize>) -> Duration {
    let mut samples = Vec::new();
    for _ in 0..21 {
        let start = Instant::now();
        for _ in 0..2_000 {
            black_box(scan(black_box(input)));
        }
        samples.push(start.elapsed() / 2_000);
    }
    samples.sort();
    samples[samples.len() / 2]
}

fn main() {
    println!("string scan (2 000 calls / sample, 21 samples)");
    println!(
        "{:10} {:8} {:>12} {:>12}",
        "kind", "len", "memchr+check", "swar"
    );
    for kind in ["ascii", "unicode", "escaped"] {
        for len in [4_usize, 8, 16, 32, 128, 4096] {
            let input = payload(kind, len);
            let memchr = median(&input, memchr_then_validate);
            let swar = median(&input, swar_until_quote);
            println!(
                "{kind:10} {len:<8} {:>10.2} ns {:>10.2} ns",
                memchr.as_secs_f64() * 1e9,
                swar.as_secs_f64() * 1e9
            );
        }
    }
}
