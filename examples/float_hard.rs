//! Times the float parser on the hard cases (and on ordinary floats) against
//! `core`'s `str::parse`, in nanoseconds per number.
//!
//! ```text
//! cargo run --release --example float_hard [reps] [path-to-a-json-array-of-floats]
//! ```
//!
//! Prints `set,op,median_ns,min_ns,max_ns` lines. For stable numbers pin it to
//! one core at high priority and repeat it.
//!
//! Sets: `h1` 17 digits with a decimal exponent outside the 128-bit table;
//! `h2` subnormals; `h3` 20 to 40 digits; `h4` exact halfway points (and their
//! neighbours) with 20 to 37 digits; `h5` 800 random digits; `h6` the exact
//! decimal expansion of a subnormal's halfway point plus a trailing 1 (about 770
//! digits); `r1` ordinary 8 to 17 digit decimals; `r2` the file given, if any.

// A timing driver that builds its inputs from random bits and divides nanoseconds
// by counts: the casts truncate, reinterpret and round on purpose.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

use blazingly_json::{from_str, Document};
use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Instant;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo) as u64 + 1) as i64
    }
}

fn digits(rng: &mut Rng, count: usize) -> String {
    let mut text = String::with_capacity(count);
    text.push(char::from(b'1' + rng.below(9) as u8));
    for _ in 1..count {
        text.push(char::from(b'0' + rng.below(10) as u8));
    }
    text
}

/// `d.ddd` from `count` digits.
fn with_point(text: &str) -> String {
    format!("{}.{}", &text[..1], &text[1..])
}

/// The decimal digits of `n * 5^s`, for a subnormal halfway point.
fn times_pow5(n: u64, s: u32) -> String {
    let mut limbs = vec![n as u32, (n >> 32) as u32];
    for step in 0..s.div_ceil(13) {
        let m: u64 = if (step + 1) * 13 <= s {
            1_220_703_125
        } else {
            5_u64.pow(s - step * 13)
        };
        let mut carry = 0_u64;
        for limb in &mut limbs {
            let t = u64::from(*limb) * m + carry;
            *limb = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            limbs.push(carry as u32);
        }
    }
    let mut chunks = Vec::new();
    while limbs.iter().any(|&l| l != 0) {
        let mut rest = 0_u64;
        for limb in limbs.iter_mut().rev() {
            let cur = (rest << 32) | u64::from(*limb);
            *limb = (cur / 1_000_000_000) as u32;
            rest = cur % 1_000_000_000;
        }
        chunks.push(rest as u32);
    }
    let mut out = chunks.last().unwrap().to_string();
    for chunk in chunks.iter().rev().skip(1) {
        write!(out, "{chunk:09}").unwrap();
    }
    out
}

fn make_set(name: &str, rng: &mut Rng) -> Vec<String> {
    let n = 20_000;
    match name {
        "h1" => (0..n)
            .map(|_| {
                let exp = rng.range(65, 300) * if rng.below(2) == 0 { 1 } else { -1 };
                format!("{}e{exp}", with_point(&digits(rng, 17)))
            })
            .collect(),
        "h2" => (0..n)
            .map(|_| format!("{}e-{}", with_point(&digits(rng, 17)), rng.range(308, 322)))
            .collect(),
        "h3" => (0..n)
            .map(|_| {
                let count = 20 + rng.below(21) as usize;
                let text = digits(rng, count);
                let exp = rng.range(-20, 20);
                format!("{}e{exp}", with_point(&text))
            })
            .collect(),
        "h4" => {
            let mut out = Vec::new();
            while out.len() < n {
                // (2M + 1) / 2^s exactly: the halfway point above M * 2^-s.
                let mantissa = (1_u64 << 52) | (rng.next() >> 12);
                let s = rng.range(1, 27) as u32;
                let value = u128::from(2 * mantissa + 1) * 5_u128.pow(s);
                for delta in [-1_i128, 0, 1] {
                    out.push(format!("{}e-{s}", value as i128 + delta));
                }
            }
            out
        }
        "h5" => (0..2_000)
            .map(|_| {
                let text = digits(rng, 800);
                format!("{}e{}", with_point(&text), rng.range(-20, 20))
            })
            .collect(),
        "h6" => (0..2_000)
            .map(|_| {
                // A subnormal's halfway point: (2M + 1) * 2^-1075, exactly.
                let mantissa = rng.next() >> 13;
                let text = times_pow5(2 * mantissa + 1, 1075);
                format!("{text}1e-1076")
            })
            .collect(),
        "r1" => (0..200_000)
            .map(|_| {
                let count = 8 + rng.below(10) as usize;
                let text = digits(rng, count);
                let point = 1 + rng.below(count as u64 - 1) as usize;
                format!("{}.{}", &text[..point], &text[point..])
            })
            .collect(),
        _ => unreachable!(),
    }
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    values[values.len() / 2]
}

fn time(reps: usize, count: usize, mut body: impl FnMut()) -> (f64, f64, f64) {
    body();
    body();
    let mut samples: Vec<f64> = (0..reps)
        .map(|_| {
            let start = Instant::now();
            body();
            start.elapsed().as_nanos() as f64 / count as f64
        })
        .collect();
    let min = samples.iter().copied().fold(f64::MAX, f64::min);
    let max = samples.iter().copied().fold(0.0, f64::max);
    (median(&mut samples), min, max)
}

fn run_set(name: &str, text: &str, tokens: &[&str], reps: usize) {
    let count = tokens.len();
    let all32 = tokens
        .iter()
        .all(|t| t.parse::<f32>().is_ok_and(f32::is_finite));
    let print = |op: &str, (median, min, max): (f64, f64, f64)| {
        println!("{name},{op},{median:.2},{min:.2},{max:.2}");
    };
    print(
        "bj_f64",
        time(reps, count, || {
            black_box(from_str::<Vec<f64>>(black_box(text)).unwrap());
        }),
    );
    if all32 {
        print(
            "bj_f32",
            time(reps, count, || {
                black_box(from_str::<Vec<f32>>(black_box(text)).unwrap());
            }),
        );
    }
    print(
        "bj_doc",
        time(reps, count, || {
            let doc = Document::parse(black_box(text)).unwrap();
            let mut sum = 0.0;
            for item in doc.root().elements() {
                sum += item.as_f64().unwrap();
            }
            black_box(sum);
        }),
    );
    print(
        "core_f64",
        time(reps, count, || {
            let mut sum = 0.0;
            for token in tokens {
                sum += black_box(token).parse::<f64>().unwrap();
            }
            black_box(sum);
        }),
    );
    if all32 {
        print(
            "core_f32",
            time(reps, count, || {
                let mut sum = 0.0;
                for token in tokens {
                    sum += black_box(token).parse::<f32>().unwrap();
                }
                black_box(sum);
            }),
        );
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let reps: usize = args.next().map_or(21, |a| a.parse().unwrap());
    let file = args.next();
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for name in ["h1", "h2", "h3", "h4", "h5", "h6", "r1"] {
        let tokens = make_set(name, &mut rng);
        let views: Vec<&str> = tokens.iter().map(String::as_str).collect();
        let text = format!("[{}]", tokens.join(","));
        run_set(name, &text, &views, reps);
    }
    if let Some(path) = file {
        let text = std::fs::read_to_string(path).unwrap();
        let inner = text.trim().trim_start_matches('[').trim_end_matches(']');
        let tokens: Vec<&str> = inner.split(',').map(str::trim).collect();
        run_set("r2", &text, &tokens, reps);
    }
}
