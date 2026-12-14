//! 100 000 complex numbers read and written: `blazingly_json::Complex`
//! against `num_complex::Complex` with serde_json, sonic-rs and simd-json.
//! See Cargo.toml for how to run it.

use std::hint::black_box;
use std::time::{Duration, Instant};

use blazingly_json::Complex;

type Num<T> = num_complex::Complex<T>;

/// `Complex` read as `[re, im]` only.
#[derive(serde::Deserialize)]
#[serde(transparent)]
#[allow(dead_code)]
struct Pair<T: blazingly_json::ComplexPart>(
    #[serde(with = "blazingly_json::complex::serde::pair")] Complex<T>,
);

const COUNT: usize = 100_000;

/// `SplitMix64`.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A value such as a spectrum holds: a random sign and mantissa, a
    /// magnitude between 1e-3 and 1e3.
    fn sample(&mut self) -> f64 {
        let unit = (self.next() >> 11) as f64 / (1_u64 << 53) as f64;
        let exponent = (self.next() % 7) as i32 - 3;
        let sign = if self.next() & 1 == 0 { 1.0 } else { -1.0 };
        sign * (1.0 + 9.0 * unit) * 10_f64.powi(exponent)
    }
}

struct Case {
    name: &'static str,
    run: Box<dyn FnMut() -> usize>,
}

fn time(case: &mut Case, iterations: u32) -> Duration {
    let start = Instant::now();
    for _ in 0..iterations {
        black_box((case.run)());
    }
    start.elapsed() / iterations
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        values[mid]
    } else {
        (values[mid - 1] + values[mid]) / 2.0
    }
}

/// Runs the cases of one group interleaved and prints its table. The first
/// case is this crate's.
fn group(title: &str, mut cases: Vec<Case>, rounds: usize, iterations: u32) {
    for case in &mut cases {
        time(case, 2); // warm up
    }
    let n = cases.len();
    let mut times = vec![Vec::with_capacity(rounds); n];
    for round in 0..rounds {
        for k in 0..n {
            let i = (round + k) % n;
            times[i].push(time(&mut cases[i], iterations).as_secs_f64());
        }
    }
    println!("\n### {title} ({rounds} rounds x {iterations} iterations, median per call)\n");
    println!("| case | median ms | MB/s | bj / case (median of paired ratios) | bj wins |");
    println!("|---|---:|---:|---:|---:|");
    let ours = times[0].clone();
    for i in 0..n {
        let mut mine = times[i].clone();
        let med = median(&mut mine);
        let bytes = BYTES.load(std::sync::atomic::Ordering::Relaxed);
        let mbs = bytes as f64 / med / 1e6;
        if i == 0 {
            println!(
                "| {} | {:.3} | {:.0} | - | - |",
                cases[i].name,
                med * 1e3,
                mbs
            );
            continue;
        }
        let mut ratios: Vec<f64> = ours.iter().zip(&times[i]).map(|(a, b)| a / b).collect();
        let wins = ratios.iter().filter(|r| **r < 1.0).count();
        let ratio = median(&mut ratios);
        println!(
            "| {} | {:.3} | {:.0} | {:.3} | {}/{} |",
            cases[i].name,
            med * 1e3,
            mbs,
            ratio,
            wins,
            rounds
        );
    }
}

/// The JSON size of the suite being measured, for MB/s.
static BYTES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn set_bytes(len: usize) {
    BYTES.store(len, std::sync::atomic::Ordering::Relaxed);
}

macro_rules! suite {
    ($t:ty, $label:literal, $rounds:expr, $iterations:expr, $values:expr) => {{
        let ours: Vec<Complex<$t>> = $values;
        let theirs: Vec<Num<$t>> = ours.iter().map(|z| Num::new(z.re, z.im)).collect();
        let json = blazingly_json::to_string(&ours).unwrap();
        assert_eq!(
            json,
            serde_json::to_string(&theirs).unwrap(),
            "the same bytes"
        );
        // Check exact round-trips before timing any of the readers.
        let check: Vec<Num<$t>> = serde_json::from_str(&json).unwrap();
        let back: Vec<Complex<$t>> = blazingly_json::from_str(&json).unwrap();
        let sonic: Vec<Num<$t>> = sonic_rs::from_str(&json).unwrap();
        let mut buffer = json.clone().into_bytes();
        let simd: Vec<Num<$t>> = simd_json::serde::from_slice(&mut buffer).unwrap();
        for (name, len) in [
            ("blazingly-json", back.len()),
            ("serde_json", check.len()),
            ("sonic-rs", sonic.len()),
            ("simd-json", simd.len()),
        ] {
            assert_eq!(len, ours.len(), "{name}: decoded pair count");
        }
        for (index, expected) in ours.iter().enumerate() {
            let expected = (expected.re.to_bits(), expected.im.to_bits());
            let actual = &back[index];
            assert_eq!(
                (actual.re.to_bits(), actual.im.to_bits()),
                expected,
                "blazingly-json: pair {index}"
            );
            for (name, actual) in [
                ("serde_json", &check[index]),
                ("sonic-rs", &sonic[index]),
                ("simd-json", &simd[index]),
            ] {
                assert_eq!(
                    (actual.re.to_bits(), actual.im.to_bits()),
                    expected,
                    "{name}: pair {index}"
                );
            }
        }
        set_bytes(json.len());
        println!(
            "\n{} values of Complex<{}>, {} bytes of JSON ({:.1} bytes per value)",
            COUNT,
            $label,
            json.len(),
            json.len() as f64 / COUNT as f64
        );

        let text = json.clone();
        let read = vec![
            Case {
                name: "bj Complex",
                run: {
                    let text = text.clone();
                    Box::new(move || {
                        blazingly_json::from_str::<Vec<Complex<$t>>>(&text)
                            .unwrap()
                            .len()
                    })
                },
            },
            Case {
                name: "serde_json (float_roundtrip) + num-complex",
                run: {
                    let text = text.clone();
                    Box::new(move || serde_json::from_str::<Vec<Num<$t>>>(&text).unwrap().len())
                },
            },
            Case {
                name: "sonic-rs + num-complex",
                run: {
                    let text = text.clone();
                    Box::new(move || sonic_rs::from_str::<Vec<Num<$t>>>(&text).unwrap().len())
                },
            },
            Case {
                name: "simd-json + num-complex (copy included)",
                run: {
                    let text = text.clone();
                    Box::new(move || {
                        let mut buffer = text.clone().into_bytes();
                        simd_json::serde::from_slice::<Vec<Num<$t>>>(&mut buffer)
                            .unwrap()
                            .len()
                    })
                },
            },
            Case {
                name: "bj + num-complex",
                run: {
                    let text = text.clone();
                    Box::new(move || {
                        blazingly_json::from_str::<Vec<Num<$t>>>(&text)
                            .unwrap()
                            .len()
                    })
                },
            },
            Case {
                name: "bj Complex, with = pair",
                run: {
                    let text = text.clone();
                    Box::new(move || {
                        blazingly_json::from_str::<Vec<Pair<$t>>>(&text)
                            .unwrap()
                            .len()
                    })
                },
            },
        ];
        group(
            concat!("read Vec<Complex<", $label, ">>"),
            read,
            $rounds,
            $iterations,
        );

        let write = vec![
            Case {
                name: "bj Complex",
                run: {
                    let ours = ours.clone();
                    Box::new(move || blazingly_json::to_string(&ours).unwrap().len())
                },
            },
            Case {
                name: "serde_json + num-complex",
                run: {
                    let theirs = theirs.clone();
                    Box::new(move || serde_json::to_string(&theirs).unwrap().len())
                },
            },
            Case {
                name: "sonic-rs + num-complex",
                run: {
                    let theirs = theirs.clone();
                    Box::new(move || sonic_rs::to_string(&theirs).unwrap().len())
                },
            },
            Case {
                name: "simd-json + num-complex",
                run: {
                    let theirs = theirs.clone();
                    Box::new(move || simd_json::serde::to_string(&theirs).unwrap().len())
                },
            },
            Case {
                name: "bj + num-complex",
                run: {
                    let theirs = theirs.clone();
                    Box::new(move || blazingly_json::to_string(&theirs).unwrap().len())
                },
            },
        ];
        group(
            concat!("write Vec<Complex<", $label, ">>"),
            write,
            $rounds,
            $iterations,
        );
    }};
}

fn main() {
    let rounds: usize = std::env::args()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(21);
    let only = std::env::args().nth(2);
    let mut rng = Rng(42);
    let values64: Vec<Complex<f64>> = (0..COUNT)
        .map(|_| Complex::new(rng.sample(), rng.sample()))
        .collect();
    #[allow(clippy::cast_possible_truncation)]
    let values32: Vec<Complex<f32>> = values64
        .iter()
        .map(|z| Complex::new(z.re as f32, z.im as f32))
        .collect();
    if only.as_deref() != Some("f32") {
        suite!(f64, "f64", rounds, 5, values64.clone());
    }
    if only.as_deref() != Some("f64") {
        suite!(f32, "f32", rounds, 5, values32.clone());
    }
}
