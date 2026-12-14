//! `blazingly_json::Complex` against `num_complex::Complex` with serde_json
//! (`float_roundtrip`), postcard and serde_test, and its division against an
//! exact rational reference. Every property prints the number of cases it
//! ran (`cargo test --release -- --nocapture`); `BJ_DIFF_CASES` sets it.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::excessive_precision
)]

use blazingly_json::Complex;
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{ToPrimitive, Zero};
use serde_test::{assert_tokens, Configure, Token};

type Num64 = num_complex::Complex<f64>;
type Num32 = num_complex::Complex<f32>;

fn cases() -> u64 {
    std::env::var("BJ_DIFF_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(100_000)
}

fn report(name: &str, count: u64) {
    eprintln!("complex-diff {name}: {count} cases");
}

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

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }

    /// Any bit pattern, special values often.
    fn any_f64(&mut self) -> f64 {
        match self.below(16) {
            0 => [
                0.0,
                -0.0,
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                5e-324,
                f64::MAX,
            ][self.below(7) as usize],
            1 => self.below(1 << 20) as f64 - 524_288.0,
            _ => f64::from_bits(self.next()),
        }
    }

    fn finite_f64(&mut self) -> f64 {
        loop {
            let value = self.any_f64();
            if value.is_finite() {
                return value;
            }
        }
    }

    /// A value of moderate magnitude with a random exponent in `±range`.
    fn scaled(&mut self, range: i32) -> f64 {
        let mantissa = (self.next() >> 11) as f64 / (1_u64 << 53) as f64 + 0.5;
        let exponent = self.below(2 * range as u64 + 1) as i32 - range;
        let sign = if self.next() & 1 == 0 { 1.0 } else { -1.0 };
        sign * mantissa * 2_f64.powi(exponent)
    }
}

fn same(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// Distance in units in the last place between two finite values.
fn ulps(a: f64, b: f64) -> u64 {
    let ordered = |x: f64| {
        let bits = x.to_bits() as i64;
        if bits < 0 {
            i64::MIN.wrapping_sub(bits)
        } else {
            bits
        }
    };
    ordered(a).abs_diff(ordered(b))
}

// ---------------------------------------------------------------- JSON text

/// Finite values cross both ways to the bit, and the bytes match wherever
/// the two crates already print the same `f64`.
#[test]
fn json_cross_reads_to_the_bit() {
    let mut rng = Rng(1);
    let mut equal_bytes = 0_u64;
    let n = cases();
    for _ in 0..n {
        let (re, im) = (rng.finite_f64(), rng.finite_f64());
        let ours = Complex::new(re, im);
        let theirs = Num64::new(re, im);
        let ours_json = blazingly_json::to_string(&ours).unwrap();
        let theirs_json = serde_json::to_string(&theirs).unwrap();
        let read: Complex<f64> = blazingly_json::from_str(&theirs_json).unwrap();
        assert!(same(read.re, re) && same(read.im, im), "{theirs_json}");
        let read: Num64 = serde_json::from_str(&ours_json).unwrap();
        assert!(same(read.re, re) && same(read.im, im), "{ours_json}");
        let scalar =
            |x: f64| blazingly_json::to_string(&x).unwrap() == serde_json::to_string(&x).unwrap();
        if scalar(re) && scalar(im) {
            assert_eq!(ours_json, theirs_json);
            equal_bytes += 1;
        }
    }
    report("json cross-read (finite, both ways, bit-equal)", n);
    report(
        "json byte-equal where each f64 prints the same",
        equal_bytes,
    );
}

/// Where the two disagree on non-finite values, each one fails loudly on the
/// other's bytes: nothing is read as a different number.
#[test]
fn non_finite_parts_fail_loudly_across() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let ours = blazingly_json::to_string(&Complex::new(value, 1.0)).unwrap();
        assert!(serde_json::from_str::<Num64>(&ours).is_err(), "{ours}");
        let theirs = serde_json::to_string(&Num64::new(value, 1.0)).unwrap();
        assert_eq!(theirs, "[null,1.0]");
        assert!(blazingly_json::from_str::<Complex<f64>>(&theirs).is_err());
        // Ours reads back.
        let back: Complex<f64> = blazingly_json::from_str(&ours).unwrap();
        assert!(same(back.re, value));
    }
}

/// `f32` parts from random digit strings: this crate rounds once (equal to
/// `str::parse::<f32>`). (`serde_json` with `float_roundtrip`, as here, does
/// too; the count of its misses is printed, not asserted.)
#[test]
fn f32_parts_round_once() {
    let mut rng = Rng(2);
    let n = cases();
    let mut theirs_wrong = 0_u64;
    let mut example = String::new();
    for _ in 0..n {
        let digits = 1 + rng.below(30) as usize;
        let mut text = String::new();
        if rng.next() & 1 == 0 {
            text.push('-');
        }
        text.push(char::from(b'1' + rng.below(9) as u8));
        for _ in 1..digits {
            text.push(char::from(b'0' + rng.below(10) as u8));
        }
        let exp = rng.below(80) as i32 - 40 - digits as i32;
        text.push_str(&format!("e{exp}"));
        let expected: f32 = text.parse().unwrap();
        if !expected.is_finite() {
            continue;
        }
        let json = format!("[{text},{text}]");
        let ours: Complex<f32> = blazingly_json::from_str(&json).unwrap();
        assert_eq!(ours.re.to_bits(), expected.to_bits(), "{text}");
        assert_eq!(ours.im.to_bits(), expected.to_bits(), "{text}");
        let theirs: Num32 = serde_json::from_str(&json).unwrap();
        if theirs.re.to_bits() != expected.to_bits() {
            theirs_wrong += 1;
            if example.is_empty() {
                example = text;
            }
        }
    }
    report("f32 parts from random digits, this crate exact", n);
    eprintln!(
        "complex-diff f32: serde_json+num_complex rounded {theirs_wrong} of {n} inputs wrongly (e.g. {example})"
    );
    // The midpoint case: correct is 0x3F800001, through f64 it is 1.0.
    let json = "[1.0000000596046447753906250001,0]";
    assert_eq!(
        blazingly_json::from_str::<Complex<f32>>(json)
            .unwrap()
            .re
            .to_bits(),
        0x3F80_0001
    );
    let narrowed = 1.000_000_059_604_644_775_390_625_000_1_f64 as f32;
    assert_eq!(narrowed, 1.0);
}

// ---------------------------------------------------------------- compact formats

/// postcard writes the same bytes for both types, NaN payloads included, and
/// each reads the other's to the bit.
#[test]
fn postcard_bytes_match() {
    let mut rng = Rng(3);
    let n = cases();
    for _ in 0..n {
        let (re, im) = (rng.any_f64(), rng.any_f64());
        let ours = postcard::to_allocvec(&Complex::new(re, im)).unwrap();
        let theirs = postcard::to_allocvec(&Num64::new(re, im)).unwrap();
        assert_eq!(ours, theirs);
        let back: Complex<f64> = postcard::from_bytes(&theirs).unwrap();
        assert_eq!(
            (back.re.to_bits(), back.im.to_bits()),
            (re.to_bits(), im.to_bits())
        );
        let back: Num64 = postcard::from_bytes(&ours).unwrap();
        assert_eq!(
            (back.re.to_bits(), back.im.to_bits()),
            (re.to_bits(), im.to_bits())
        );
        let (re32, im32) = (re as f32, im as f32);
        let ours = postcard::to_allocvec(&Complex::new(re32, im32)).unwrap();
        assert_eq!(
            ours,
            postcard::to_allocvec(&Num32::new(re32, im32)).unwrap()
        );
        let back: Complex<f32> = postcard::from_bytes(&ours).unwrap();
        assert_eq!(back.re.to_bits(), re32.to_bits());
        let integers = Complex::new(rng.next() as i64, rng.next() as i64);
        assert_eq!(
            postcard::to_allocvec(&integers).unwrap(),
            postcard::to_allocvec(&num_complex::Complex::new(integers.re, integers.im)).unwrap()
        );
    }
    report("postcard bytes equal, cross-read bit-equal", n);
}

/// The serde data model, token by token: a tuple of two in both modes; a
/// non-finite float is a string only where the format is human-readable.
#[test]
fn serde_tokens() {
    let tuple = |a: Token, b: Token| [Token::Tuple { len: 2 }, a, b, Token::TupleEnd];
    assert_tokens(
        &Complex::new(1.5_f64, -2.0).compact(),
        &tuple(Token::F64(1.5), Token::F64(-2.0)),
    );
    assert_tokens(
        &Complex::new(1.5_f64, -2.0).readable(),
        &tuple(Token::F64(1.5), Token::F64(-2.0)),
    );
    assert_tokens(
        &Complex::new(3_i32, 4).readable(),
        &tuple(Token::I32(3), Token::I32(4)),
    );
    serde_test::assert_ser_tokens(
        &Complex::new(f64::NAN, f64::NEG_INFINITY).readable(),
        &tuple(Token::Str("NaN"), Token::Str("-Infinity")),
    );
    serde_test::assert_ser_tokens(
        &Complex::new(f32::INFINITY, 0.5).readable(),
        &tuple(Token::Str("Infinity"), Token::F32(0.5)),
    );
    // Compact: the raw float, as num_complex writes it.
    let compact = [
        Token::Tuple { len: 2 },
        Token::F64(f64::INFINITY),
        Token::F64(0.0),
        Token::TupleEnd,
    ];
    serde_test::assert_ser_tokens(&Complex::new(f64::INFINITY, 0.0).compact(), &compact);
    serde_test::assert_ser_tokens(&Num64::new(f64::INFINITY, 0.0), &compact);
    // num_complex's tokens read as this crate's type.
    serde_test::assert_de_tokens(
        &Complex::new(1.0_f64, 2.0).readable(),
        &tuple(Token::F64(1.0), Token::F64(2.0)),
    );
    serde_test::assert_de_tokens(
        &Complex::new(1.0_f32, 2.0).readable(),
        &tuple(Token::F32(1.0), Token::F32(2.0)),
    );
    serde_test::assert_de_tokens(
        &Complex::new(1.0_f32, 2.0).compact(),
        &tuple(Token::F32(1.0), Token::F32(2.0)),
    );
    serde_test::assert_de_tokens(
        &Complex::new(0.5_f64, -1.0).readable(),
        &[
            Token::Map { len: Some(2) },
            Token::Str("im"),
            Token::I64(-1),
            Token::Str("re"),
            Token::F64(0.5),
            Token::MapEnd,
        ],
    );
}

// ---------------------------------------------------------------- arithmetic

/// Multiplication gives num_complex's bits, overflow and all.
#[test]
fn mul_bits_match_num_complex() {
    let mut rng = Rng(4);
    let n = cases();
    for _ in 0..n {
        let (a, b, c, d) = (rng.any_f64(), rng.any_f64(), rng.any_f64(), rng.any_f64());
        let ours = Complex::new(a, b) * Complex::new(c, d);
        let theirs = Num64::new(a, b) * Num64::new(c, d);
        assert!(same(ours.re, theirs.re) && same(ours.im, theirs.im));
        let ours = Complex::new(a, b) + Complex::new(c, d) - Complex::new(d, a);
        let theirs = Num64::new(a, b) + Num64::new(c, d) - Num64::new(d, a);
        assert!(same(ours.re, theirs.re) && same(ours.im, theirs.im));
        assert!(same(
            Complex::new(a, b).norm_sqr(),
            Num64::new(a, b).norm_sqr()
        ));
    }
    report("mul/add/sub/norm_sqr bit-equal to num_complex", n);
}

fn exact(x: f64) -> BigRational {
    BigRational::from_float(x).unwrap()
}

/// The quotient, each part correctly rounded from the exact rational.
fn exact_div(a: f64, b: f64, c: f64, d: f64) -> (f64, f64) {
    let (a, b, c, d) = (exact(a), exact(b), exact(c), exact(d));
    let den = &c * &c + &d * &d;
    let re = (&a * &c + &b * &d) / &den;
    let im = (&b * &c - &a * &d) / &den;
    let round = |x: BigRational| {
        if x.is_zero() {
            0.0
        } else {
            x.to_f64().unwrap()
        }
    };
    (round(re), round(im))
}

struct DivStats {
    cases: u64,
    parts_within_1ulp: u64,
    worst_normwise: f64,
    nonfinite_where_exact_is_finite: u64,
}

fn div_stats(rng: &mut Rng, n: u64, range: i32, ours: bool) -> DivStats {
    let mut stats = DivStats {
        cases: 0,
        parts_within_1ulp: 0,
        worst_normwise: 0.0,
        nonfinite_where_exact_is_finite: 0,
    };
    for _ in 0..n {
        let (a, b, c, d) = (
            rng.scaled(range),
            rng.scaled(range),
            rng.scaled(range),
            rng.scaled(range),
        );
        let (re, im) = exact_div(a, b, c, d);
        let magnitude = re.abs().max(im.abs());
        // Only quotients well inside the range, with normal parts.
        if !(magnitude < 1e300 && magnitude > 1e-300) {
            continue;
        }
        stats.cases += 1;
        let (got_re, got_im) = if ours {
            let q = Complex::new(a, b) / Complex::new(c, d);
            (q.re, q.im)
        } else {
            let q = Num64::new(a, b) / Num64::new(c, d);
            (q.re, q.im)
        };
        if !(got_re.is_finite() && got_im.is_finite()) {
            stats.nonfinite_where_exact_is_finite += 1;
            continue;
        }
        for (got, want) in [(got_re, re), (got_im, im)] {
            if ulps(got, want) <= 1 {
                stats.parts_within_1ulp += 1;
            }
        }
        let error = (got_re - re).abs().max((got_im - im).abs()) / magnitude;
        stats.worst_normwise = stats.worst_normwise.max(error);
    }
    stats
}

/// Smith with the Baudin-Smith refinement against the exact quotient: within
/// a few ulps of the quotient's magnitude always, and never NaN or infinite
/// where the quotient is representable (num_complex's textbook formula is,
/// once `c² + d²` overflows or underflows).
#[test]
fn division_against_the_exact_quotient() {
    let n = cases() / 10;
    for (label, range) in [("moderate", 60), ("wide", 1000)] {
        let ours = div_stats(&mut Rng(5), n, range, true);
        let theirs = div_stats(&mut Rng(5), n, range, false);
        eprintln!(
            "complex-diff division ({label} exponents, {} cases): parts within 1 ulp: ours {:.4}%, num_complex {:.4}%; worst normwise error: ours {:.2} eps, num_complex {:.2} eps; non-finite where the quotient is representable: ours {}, num_complex {}",
            ours.cases,
            100.0 * ours.parts_within_1ulp as f64 / (2 * ours.cases) as f64,
            100.0 * theirs.parts_within_1ulp as f64 / (2 * theirs.cases.max(1)) as f64,
            ours.worst_normwise / f64::EPSILON,
            theirs.worst_normwise / f64::EPSILON,
            ours.nonfinite_where_exact_is_finite,
            theirs.nonfinite_where_exact_is_finite,
        );
        assert_eq!(ours.nonfinite_where_exact_is_finite, 0, "{label}");
        assert!(
            ours.worst_normwise <= 4.0 * f64::EPSILON,
            "{label}: {}",
            ours.worst_normwise
        );
        if range == 1000 {
            assert!(theirs.nonfinite_where_exact_is_finite > 0);
        }
    }
    // The cases the design names.
    let big = Complex::new(1e200, 1e200);
    assert_eq!(big / big, Complex::new(1.0, 0.0));
    assert!((Num64::new(1e200, 1e200) / Num64::new(1e200, 1e200))
        .re
        .is_nan());
    let tiny = Complex::new(1e-200, 1e-200);
    assert_eq!(tiny / tiny, Complex::new(1.0, 0.0));
    assert!((Complex::new(1.0_f64, 1.0) / Complex::new(0.0, 0.0)).is_nan());
    let _ = BigInt::zero();
}

/// Checked integer arithmetic agrees with i128 arithmetic.
#[test]
fn checked_integers() {
    let mut rng = Rng(6);
    let n = cases();
    for _ in 0..n {
        let shift = rng.below(64) as u32;
        let a = Complex::new((rng.next() as i64) >> shift, (rng.next() as i64) >> shift);
        let b = Complex::new((rng.next() as i64) >> shift, (rng.next() as i64) >> shift);
        let wide = |z: Complex<i64>| Complex::new(i128::from(z.re), i128::from(z.im));
        let narrow = |z: Complex<i128>| {
            Some(Complex::new(
                i64::try_from(z.re).ok()?,
                i64::try_from(z.im).ok()?,
            ))
        };
        assert_eq!(a.checked_mul(b), narrow(wide(a) * wide(b)));
        assert_eq!(a.checked_add(b), narrow(wide(a) + wide(b)));
        assert_eq!(a.checked_sub(b), narrow(wide(a) - wide(b)));
        // 128-bit parts against arbitrary precision: exact through 256 bits.
        let shift = rng.below(128) as u32;
        let part = |rng: &mut Rng| {
            ((u128::from(rng.next()) << 64 | u128::from(rng.next())) as i128) >> shift
        };
        let (x, y) = (
            Complex::new(part(&mut rng), part(&mut rng)),
            Complex::new(part(&mut rng), part(&mut rng)),
        );
        let big = |v: i128| BigInt::from(v);
        let fit = |v: BigInt| i128::try_from(v).ok();
        let want = fit(big(x.re) * big(y.re) - big(x.im) * big(y.im))
            .zip(fit(big(x.re) * big(y.im) + big(x.im) * big(y.re)))
            .map(|(re, im)| Complex::new(re, im));
        assert_eq!(x.checked_mul(y), want, "{x:?} * {y:?}");
        let ux = Complex::new(x.re as u128, x.im as u128);
        let uy = Complex::new(y.re as u128, y.im as u128);
        let ubig = |v: u128| BigInt::from(v);
        let ufit = |v: BigInt| u128::try_from(v).ok();
        let want = ufit(ubig(ux.re) * ubig(uy.re) - ubig(ux.im) * ubig(uy.im))
            .zip(ufit(ubig(ux.re) * ubig(uy.im) + ubig(ux.im) * ubig(uy.re)))
            .map(|(re, im)| Complex::new(re, im));
        assert_eq!(ux.checked_mul(uy), want, "{ux:?} * {uy:?}");
        assert_eq!(
            x.checked_norm_sqr(),
            fit(big(x.re) * big(x.re) + big(x.im) * big(x.im))
        );
    }
    // Products past 128 bits whose difference fits, and the edges.
    let big = 1_i128 << 100;
    assert_eq!(
        Complex::new(big, big).checked_mul(Complex::new(big, -big)),
        None
    );
    // 2^64 · 2^63 overflows i128 alone; the part 2^127 − 1 fits.
    assert_eq!(
        Complex::new(1_i128 << 64, 1).checked_mul(Complex::new(1 << 63, 1)),
        Some(Complex::new(i128::MAX, (1 << 64) + (1 << 63)))
    );
    assert_eq!(
        Complex::new(1_u128 << 64, 1).checked_mul(Complex::new(1 << 64, 1)),
        Some(Complex::new(u128::MAX, 1 << 65))
    );
    assert_eq!(
        Complex::new(-(1_i128 << 64), 0).checked_mul(Complex::new(1 << 63, 0)),
        Some(Complex::new(i128::MIN, 0))
    );
    assert_eq!(
        Complex::new(-(1_i128 << 64), 1).checked_mul(Complex::new(1 << 63, 1)),
        None
    );
    report(
        "checked i64 arithmetic against i128, i128/u128 against BigInt",
        n,
    );
}

#[test]
fn conversions_with_num_complex() {
    let z = Num64::new(1.0, -2.0);
    let ours: Complex<f64> = z.into();
    assert_eq!(ours, Complex::new(1.0, -2.0));
    let back: Num64 = ours.into();
    assert_eq!(back, z);
    // Transcendental functions through num_complex.
    let e: Complex<f64> = Num64::from(ours).exp().into();
    assert!((e.re - (1_f64.exp() * (-2_f64).cos())).abs() < 1e-15);
}
