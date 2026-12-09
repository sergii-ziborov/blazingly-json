//! Tests of the float slow path against `core`'s `FromStr`.
//!
//! Everything compares bit patterns (so the sign of zero counts) with
//! `str::parse::<f64>` and `str::parse::<f32>`, which are correctly rounded
//! for any input. The one adjustment is a written exponent of 2^16 or more:
//! `core` saturates it before applying it, which is wrong when leading
//! fraction zeros cancel it, so the oracle first normalizes such a token the
//! way 0.2.0 did (`0.DIGITSeP`).
//!
//! The quick differential test runs with `cargo test`. The long one,
//! hundreds of millions of tokens over the hard-case generators, is ignored;
//! run it in release mode:
//!
//! ```text
//! cargo test --release --lib float::slow::tests::differential_long -- --ignored --nocapture
//! ```
//!
//! `BJ_FLOAT_SCALE` (a percentage, default 100) scales its counts,
//! `BJ_FLOAT_THREADS` sets the thread count and `BJ_FLOAT_SEED` the seed.
//!
//! Each token is checked end to end (`parse_f64`, `parse_f32`) and, for a
//! share of them, stage by stage: [`wide`] must either give up or be right,
//! and [`exact`] alone must always be right.

#[cfg(target_pointer_width = "64")]
use super::round_clear_of_halfway;
// The library is `no_std` without the `std` feature; the test harness is not.
extern crate std;

#[cfg(not(feature = "float-table"))]
use super::POW5_STEP;
use super::{
    exact, floor_log2_pow5, leading_digits, mul_64_128, power_of_five, round_top, round_u128, wide,
    Big, Format, F32, F64, MARGIN,
};
use crate::float::{parse_f32, parse_f64, scan};
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use alloc::{format, vec};
use core::fmt::Write as _;
use core::str::FromStr;
use std::println;

// ---------------------------------------------------------------------------
// A small, independent big integer (little-endian u32 limbs).

#[derive(Clone)]
struct Nat(Vec<u32>);

impl Nat {
    fn from_u128(mut x: u128) -> Self {
        let mut limbs = Vec::new();
        while x != 0 {
            limbs.push(x as u32);
            x >>= 32;
        }
        Self(limbs)
    }

    fn pow(base: u32, n: u32) -> Self {
        let mut x = Self::from_u128(1);
        for _ in 0..n {
            x.mul_small(base);
        }
        x
    }

    fn mul_small(&mut self, m: u32) {
        let mut carry = 0_u64;
        for limb in &mut self.0 {
            let t = u64::from(*limb) * u64::from(m) + carry;
            *limb = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            self.0.push(carry as u32);
        }
        self.trim();
    }

    fn shl(&mut self, bits: u32) {
        let mut shifted = vec![0_u32; (bits / 32) as usize];
        let b = bits % 32;
        let mut carry = 0_u32;
        for &limb in &self.0 {
            shifted.push(if b == 0 { limb } else { (limb << b) | carry });
            carry = if b == 0 { 0 } else { limb >> (32 - b) };
        }
        if carry != 0 {
            shifted.push(carry);
        }
        self.0 = shifted;
        self.trim();
    }

    fn bit_len(&self) -> u32 {
        self.0
            .last()
            .map_or(0, |top| self.0.len() as u32 * 32 - top.leading_zeros())
    }

    fn bit(&self, i: i64) -> bool {
        i >= 0
            && self
                .0
                .get((i / 32) as usize)
                .is_some_and(|limb| (limb >> (i % 32)) & 1 == 1)
    }

    /// The top `count` bits (zero-padded below if there are fewer), as an
    /// integer, and whether any bit under them is set.
    fn top_bits(&self, count: u32) -> (u128, bool) {
        let low = i64::from(self.bit_len()) - i64::from(count);
        (self.extract(low, count), (0..low).any(|i| self.bit(i)))
    }

    /// The count bits from bit low up (bits below 0 are zero).
    fn extract(&self, low: i64, count: u32) -> u128 {
        let mut x = 0_u128;
        for k in 0..count {
            if self.bit(low + i64::from(k)) {
                x |= 1 << k;
            }
        }
        x
    }

    fn mul(&self, other: &Self) -> Self {
        let mut out = vec![0_u32; self.0.len() + other.0.len() + 1];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0_u64;
            for (j, &b) in other.0.iter().enumerate() {
                let t = u64::from(a) * u64::from(b) + u64::from(out[i + j]) + carry;
                out[i + j] = t as u32;
                carry = t >> 32;
            }
            out[i + other.0.len()] = carry as u32;
        }
        let mut n = Self(out);
        n.trim();
        n
    }

    fn trim(&mut self) {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
    }

    fn compare(&self, other: &Self) -> core::cmp::Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    /// `self - other`, for `self >= other`.
    fn sub(&self, other: &Self) -> Self {
        let mut out = self.0.clone();
        let mut borrow = 0_i64;
        for (i, limb) in out.iter_mut().enumerate() {
            let t = i64::from(*limb) - i64::from(other.0.get(i).copied().unwrap_or(0)) - borrow;
            *limb = t as u32;
            borrow = i64::from(t < 0);
        }
        assert_eq!(borrow, 0);
        let mut n = Self(out);
        n.trim();
        n
    }

    fn to_decimal(&self) -> Vec<u8> {
        let mut limbs = self.0.clone();
        let mut chunks = Vec::new();
        while !limbs.is_empty() {
            let mut rest = 0_u64;
            for limb in limbs.iter_mut().rev() {
                let cur = (rest << 32) | u64::from(*limb);
                *limb = (cur / 1_000_000_000) as u32;
                rest = cur % 1_000_000_000;
            }
            chunks.push(rest as u32);
            while limbs.last() == Some(&0) {
                limbs.pop();
            }
        }
        let mut out = Vec::new();
        for (i, chunk) in chunks.iter().rev().enumerate() {
            let text = if i == 0 {
                chunk.to_string()
            } else {
                format!("{chunk:09}")
            };
            out.extend_from_slice(text.as_bytes());
        }
        out
    }
}

/// The decimal significant digits (trailing zeros stripped) and the decimal
/// exponent of the leading digit of `n * 2^p`, exactly.
fn exact_decimal(n: u64, p: i64) -> (Vec<u8>, i64) {
    let mut big = Nat::from_u128(u128::from(n));
    let scale = if p >= 0 {
        big.shl(p as u32);
        0
    } else {
        for _ in 0..(-p) / 13 {
            big.mul_small(1_220_703_125);
        }
        for _ in 0..(-p) % 13 {
            big.mul_small(5);
        }
        p
    };
    let mut digits = big.to_decimal();
    let exp10 = digits.len() as i64 - 1 + scale;
    while digits.len() > 1 && digits.last() == Some(&b'0') {
        digits.pop();
    }
    (digits, exp10)
}

// ---------------------------------------------------------------------------
// The oracle.

/// The exponent after `e`/`E`, saturating (0 if there is none).
fn written_exponent(token: &str) -> i64 {
    let Some(at) = token.find(['e', 'E']) else {
        return 0;
    };
    let rest = &token[at + 1..];
    let (negative, digits) = match rest.as_bytes()[0] {
        b'-' => (true, &rest[1..]),
        b'+' => (false, &rest[1..]),
        _ => (false, rest),
    };
    let mut value = 0_i64;
    for byte in digits.bytes() {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    if negative {
        -value
    } else {
        value
    }
}

/// `str::parse`, with a huge written exponent folded into the position of the
/// decimal point first (0.2.0's `core_parse`, which this path replaces).
fn reference<F: FromStr>(token: &str) -> Option<F> {
    let exponent = written_exponent(token);
    if exponent.unsigned_abs() < 0x1_0000 {
        return token.parse().ok();
    }
    let bytes = token.as_bytes();
    let negative = bytes[0] == b'-';
    let body = &bytes[usize::from(negative)..];
    let mantissa_len = body
        .iter()
        .position(|&byte| matches!(byte, b'e' | b'E'))
        .unwrap_or(body.len());
    let mantissa = &body[..mantissa_len];
    let integer_len = mantissa
        .iter()
        .position(|&byte| byte == b'.')
        .unwrap_or(mantissa.len());
    let digits = mantissa.iter().copied().filter(u8::is_ascii_digit);
    let leading_zeros = digits.clone().take_while(|&digit| digit == b'0').count();
    let mut normalized = String::with_capacity(token.len() + 24);
    if negative {
        normalized.push('-');
    }
    normalized.push_str("0.");
    normalized.extend(digits.skip(leading_zeros).map(char::from));
    if normalized.ends_with('.') {
        normalized.push('0');
    }
    let point = (integer_len as i64)
        .saturating_sub(leading_zeros as i64)
        .saturating_add(exponent);
    normalized.push('e');
    normalized.push_str(&point.to_string());
    normalized.parse().ok()
}

// ---------------------------------------------------------------------------
// Checking.

#[derive(Default)]
struct Stats {
    tokens: u64,
    parses_f64: u64,
    parses_f32: u64,
    /// Stage checks: `wide` answered (and was right) / gave up; `exact` alone.
    wide_answered: u64,
    wide_gave_up: u64,
    exact_checked: u64,
    mismatches: u64,
    first: Vec<String>,
}

impl Stats {
    fn add(&mut self, other: Self) {
        self.tokens += other.tokens;
        self.parses_f64 += other.parses_f64;
        self.parses_f32 += other.parses_f32;
        self.wide_answered += other.wide_answered;
        self.wide_gave_up += other.wide_gave_up;
        self.exact_checked += other.exact_checked;
        self.mismatches += other.mismatches;
        for text in other.first {
            if self.first.len() < 20 {
                self.first.push(text);
            }
        }
    }

    fn fail(&mut self, what: &str, token: &str) {
        self.mismatches += 1;
        if self.first.len() < 20 {
            let shown: String = token.chars().take(120).collect();
            self.first
                .push(format!("{what}: {shown} (len {})", token.len()));
        }
    }
}

/// Stage-by-stage check of one format. `want` is the magnitude bit pattern.
fn check_stages(format: &Format, name: &str, token: &str, want: u64, stats: &mut Stats) {
    let Some(scanned) = scan(token.as_bytes()) else {
        return stats.fail("scan", token);
    };
    let (w, q, inexact) = if scanned.truncated {
        leading_digits(token.as_bytes(), scanned.exp10)
    } else {
        (scanned.mantissa, scanned.exp10, false)
    };
    if w == 0 {
        return;
    }
    match wide(format, w, q, inexact) {
        Ok(bits) => {
            stats.wide_answered += 1;
            if bits != want {
                stats.fail(&format!("wide {name} got {bits:#x} want {want:#x}"), token);
            }
        }
        Err(below) => {
            stats.wide_gave_up += 1;
            if below != want && below + 1 != want {
                stats.fail(
                    &format!("wide {name} gave up with {below:#x} for {want:#x}"),
                    token,
                );
            }
        }
    }
    // `exact` alone, whichever neighbour pair it is given (it is only ever
    // reached with `q` in range).
    let neighbours = [want.checked_sub(1), Some(want)];
    if !(format.q_min..=format.q_max).contains(&q) {
        return;
    }
    for below in neighbours.into_iter().flatten() {
        if below >= format.inf_bits {
            continue;
        }
        stats.exact_checked += 1;
        let bits = exact(format, token.as_bytes(), scanned.exp10, below);
        if bits != want {
            stats.fail(
                &format!("exact {name} from {below:#x} got {bits:#x} want {want:#x}"),
                token,
            );
        }
    }
}
/// Checks `token` (a valid JSON number) as `f64` and `f32`; `deep` also runs
/// each stage alone.
fn check(token: &str, deep: bool, stats: &mut Stats) {
    stats.tokens += 1;
    let (Some(want64), Some(want32)) = (reference::<f64>(token), reference::<f32>(token)) else {
        return stats.fail("the oracle cannot parse it", token);
    };
    stats.parses_f64 += 1;
    stats.parses_f32 += 1;
    match parse_f64(token.as_bytes()) {
        Some((value, len)) if len == token.len() && value.to_bits() == want64.to_bits() => {}
        other => {
            let got = other.map(|(v, n)| (v.to_bits(), n));
            stats.fail(
                &format!("f64 got {got:x?} want {:#x}", want64.to_bits()),
                token,
            );
        }
    }
    match parse_f32(token.as_bytes()) {
        Some((value, len)) if len == token.len() && value.to_bits() == want32.to_bits() => {}
        other => {
            let got = other.map(|(v, n)| (v.to_bits(), n));
            stats.fail(
                &format!("f32 got {got:x?} want {:#x}", want32.to_bits()),
                token,
            );
        }
    }
    if deep {
        check_stages(
            &F64,
            "f64",
            token,
            want64.to_bits() & (u64::MAX >> 1),
            stats,
        );
        check_stages(
            &F32,
            "f32",
            token,
            u64::from(want32.to_bits() & (u32::MAX >> 1)),
            stats,
        );
    }
}

// ---------------------------------------------------------------------------
// Generators.

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        ((u128::from(self.next()) * u128::from(n)) >> 64) as u64
    }

    /// Uniform in `lo..=hi`.
    fn range(&mut self, lo: i64, hi: i64) -> i64 {
        lo + self.below((hi - lo) as u64 + 1) as i64
    }

    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
}

/// `count` random decimal digits, the first not zero.
fn random_digits(rng: &mut Rng, count: usize, out: &mut Vec<u8>) {
    out.clear();
    out.push(b'1' + rng.below(9) as u8);
    for _ in 1..count {
        out.push(b'0' + rng.below(10) as u8);
    }
}

fn push_exponent(rng: &mut Rng, buf: &mut String, exp: i64) {
    buf.push(if rng.chance(3) { 'E' } else { 'e' });
    if exp < 0 {
        buf.push('-');
    } else if rng.chance(4) {
        buf.push('+');
    }
    if rng.chance(25) {
        for _ in 0..rng.below(24) {
            buf.push('0');
        }
    }
    write!(buf, "{}", exp.unsigned_abs()).unwrap();
}

/// `digits` with a decimal point after `point` of them (0 means `0.ddd`, and
/// `digits.len()` or more means no point), then the exponent.
fn push_decimal(rng: &mut Rng, buf: &mut String, digits: &[u8], point: usize, exp: Option<i64>) {
    buf.clear();
    if rng.chance(4) {
        buf.push('-');
    }
    let text = core::str::from_utf8(digits).unwrap();
    if point == 0 {
        buf.push_str("0.");
        buf.push_str(text);
    } else if point >= digits.len() {
        buf.push_str(text);
    } else {
        buf.push_str(&text[..point]);
        buf.push('.');
        buf.push_str(&text[point..]);
    }
    if let Some(exp) = exp {
        push_exponent(rng, buf, exp);
    }
}

/// `sig` (leading digit first) times 10^`exp10` of the leading digit, in
/// scientific or positional notation.
fn push_value(rng: &mut Rng, buf: &mut String, sig: &[u8], exp10: i64) {
    buf.clear();
    let text = core::str::from_utf8(sig).unwrap();
    let positional = exp10.abs() < 400 && rng.chance(4);
    if positional {
        if exp10 < 0 {
            buf.push_str("0.");
            for _ in 0..(-exp10 - 1) {
                buf.push('0');
            }
            buf.push_str(text);
        } else if (exp10 + 1) as usize >= sig.len() {
            buf.push_str(text);
            for _ in 0..(exp10 as usize + 1 - sig.len()) {
                buf.push('0');
            }
        } else {
            buf.push_str(&text[..=exp10 as usize]);
            buf.push('.');
            buf.push_str(&text[exp10 as usize + 1..]);
        }
    } else {
        buf.push_str(&text[..1]);
        if sig.len() > 1 {
            buf.push('.');
            buf.push_str(&text[1..]);
        }
        push_exponent(rng, buf, exp10);
    }
    if rng.chance(8) {
        buf.insert(0, '-');
    }
}

/// `sig` with 1 added to (or taken from) the digit at `pos`, with carries; the
/// new decimal exponent of the leading digit. `None` if it would run out.
fn bump(sig: &[u8], exp10: i64, pos: usize, up: bool) -> Option<(Vec<u8>, i64)> {
    let mut d = sig.to_vec();
    let mut exp10 = exp10;
    let mut i = pos;
    if up {
        loop {
            if d[i] == b'9' {
                d[i] = b'0';
                if i == 0 {
                    d.insert(0, b'1');
                    exp10 += 1;
                    break;
                }
                i -= 1;
            } else {
                d[i] += 1;
                break;
            }
        }
    } else {
        loop {
            if d[i] == b'0' {
                d[i] = b'9';
                if i == 0 {
                    return None;
                }
                i -= 1;
            } else {
                d[i] -= 1;
                break;
            }
        }
        while d.len() > 1 && d[0] == b'0' {
            d.remove(0);
            exp10 -= 1;
        }
        if d[0] == b'0' {
            return None;
        }
    }
    Some((d, exp10))
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    /// 1-19 digits, any point, exponent in -400..=400.
    Random,
    /// Exponent bands: e-20..e-350, e+290..e+310 (and the f32 edges).
    Bands,
    /// 20-40 digits.
    Long20,
    /// 41-200 digits.
    Long41,
    /// 201-800 digits.
    Long201,
    /// 801-5000 digits.
    Long801,
    /// Exact halfway points of random doubles, and variants.
    HalfwayF64,
    /// Exact halfway points of random singles, and variants.
    HalfwayF32,
    /// A float, its neighbours, as 17 digits, shortest, and exact.
    Neighbours,
    /// Hand-picked boundaries with digit variations.
    Boundaries,
    /// 768+ digits near a halfway point.
    LongHalfway,
    /// Spelling variants and special tokens.
    Spelling,
    /// Huge exponents cancelled by zeros.
    Cancelled,
}

/// A random double's halfway point above it: `(2M + 1) * 2^(E - 1)`.
fn halfway_f64(rng: &mut Rng) -> (u64, i64) {
    let field = if rng.chance(8) {
        0
    } else {
        1 + rng.below(2046)
    };
    let mantissa = (rng.next() & ((1 << 52) - 1)) | (u64::from(field != 0) << 52);
    (2 * mantissa + 1, field.max(1) as i64 - 1075 - 1)
}

fn halfway_f32(rng: &mut Rng) -> (u64, i64) {
    let field = if rng.chance(8) { 0 } else { 1 + rng.below(254) };
    let mantissa = (rng.next() & ((1 << 23) - 1)) | (u64::from(field != 0) << 23);
    (2 * mantissa + 1, field.max(1) as i64 - 150 - 1)
}

fn emit(rng: &mut Rng, sig: &[u8], exp10: i64, buf: &mut String, stats: &mut Stats) {
    push_value(rng, buf, sig, exp10);
    check(buf, true, stats);
}

/// Checks `sig`/`exp10` and the variants around it, a halfway point.
fn halfway_variants(rng: &mut Rng, sig: &[u8], exp10: i64, buf: &mut String, stats: &mut Stats) {
    emit(rng, sig, exp10, buf, stats);
    // The 17th, 20th, 50th and last significant digit, one up and one down.
    for pos in [16, 19, 49, sig.len() - 1] {
        if pos < sig.len() {
            for up in [true, false] {
                if let Some((d, e)) = bump(sig, exp10, pos, up) {
                    emit(rng, &d, e, buf, stats);
                }
            }
        }
    }
    // The halfway point plus 0...01 after 10, 1000 and 3000 zeros.
    for zeros in [10, 1_000, 3_000] {
        let mut d = sig.to_vec();
        d.extend(core::iter::repeat(b'0').take(zeros));
        d.push(b'1');
        emit(rng, &d, exp10, buf, stats);
    }
    // The halfway point minus a tiny amount: ...4999...9.
    if let Some((mut d, e)) = bump(sig, exp10, sig.len() - 1, false) {
        d.extend(core::iter::repeat(b'9').take(20 + rng.below(40) as usize));
        emit(rng, &d, e, buf, stats);
    }
    // Cut to 17..=20 digits.
    for n in 17..=20 {
        if n < sig.len() {
            emit(rng, &sig[..n], exp10, buf, stats);
        }
    }
}

fn gen_one(kind: Kind, rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    let mut digits = Vec::new();
    match kind {
        Kind::Random => {
            let count = 1 + rng.below(19) as usize;
            random_digits(rng, count, &mut digits);
            let point = rng.below(count as u64 + 1) as usize;
            let exp = rng.range(-400, 400);
            push_decimal(rng, buf, &digits, point, Some(exp));
            let deep = rng.chance(8);
            check(buf, deep, stats);
        }
        Kind::Bands => {
            let count = 1 + rng.below(25) as usize;
            random_digits(rng, count, &mut digits);
            let exp = match rng.below(8) {
                0 => rng.range(290, 310),
                1 => rng.range(30, 40),
                2 => rng.range(-60, -30),
                _ => rng.range(-350, -20),
            };
            push_value(rng, buf, &digits, exp);
            let deep = rng.chance(8);
            check(buf, deep, stats);
        }
        Kind::Long20 | Kind::Long41 | Kind::Long201 | Kind::Long801 => {
            let count = match kind {
                Kind::Long20 => 20 + rng.below(21),
                Kind::Long41 => 41 + rng.below(160),
                Kind::Long201 => 201 + rng.below(600),
                _ => 801 + rng.below(4200),
            } as usize;
            random_digits(rng, count, &mut digits);
            if rng.chance(8) {
                // Digits that are mostly zeros: round-to-even territory.
                let keep = 1 + rng.below(25) as usize;
                for d in &mut digits[keep.min(count)..] {
                    *d = if rng.chance(50) { b'1' } else { b'0' };
                }
            }
            let exp = match rng.below(3) {
                0 => None,
                1 => Some(rng.range(-30, 30)),
                _ => Some(rng.range(-340, 310)),
            };
            let point = rng.below(count as u64 + 1) as usize;
            push_decimal(rng, buf, &digits, point, exp);
            if rng.chance(6) && buf.contains("0.") {
                // Leading fraction zeros.
                let zeros = "0".repeat(1 + rng.below(30) as usize);
                let at = buf.find("0.").unwrap() + 2;
                buf.insert_str(at, &zeros);
            }
            let deep = rng.chance(4);
            check(buf, deep, stats);
        }
        Kind::HalfwayF64 | Kind::HalfwayF32 => {
            let (n, p) = if matches!(kind, Kind::HalfwayF64) {
                halfway_f64(rng)
            } else {
                halfway_f32(rng)
            };
            let (sig, exp10) = exact_decimal(n, p);
            halfway_variants(rng, &sig, exp10, buf, stats);
        }
        Kind::Neighbours => neighbours(rng, buf, stats),
        Kind::Boundaries => boundaries(rng, buf, stats),
        Kind::LongHalfway => long_halfway(rng, buf, stats),
        Kind::Spelling => spelling(rng, buf, stats),
        Kind::Cancelled => cancelled(rng, buf, stats),
    }
}

fn neighbours(rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    let single = rng.chance(2);
    let exact = rng.chance(8);
    let sign = if rng.chance(4) { "-" } else { "" };
    let emit_text = |text: &str, buf: &mut String, stats: &mut Stats| {
        buf.clear();
        buf.push_str(sign);
        buf.push_str(text);
        check(buf, true, stats);
    };
    if single {
        let bits = if rng.chance(8) {
            (rng.next() as u32) & 0x007F_FFFF
        } else {
            (rng.next() as u32) % 0x7F80_0000
        };
        for b in [bits.wrapping_sub(1), bits, bits + 1] {
            if b > 0x7F7F_FFFF {
                continue;
            }
            let x = f32::from_bits(b);
            emit_text(&format!("{x:.8e}"), buf, stats);
            emit_text(&format!("{x:e}"), buf, stats);
            if exact {
                emit_text(&format!("{x:.120e}"), buf, stats);
            }
        }
    } else {
        let bits = if rng.chance(8) {
            rng.next() & 0x000F_FFFF_FFFF_FFFF
        } else {
            rng.next() % 0x7FF0_0000_0000_0000
        };
        for b in [bits.wrapping_sub(1), bits, bits + 1] {
            if b > 0x7FEF_FFFF_FFFF_FFFF {
                continue;
            }
            let x = f64::from_bits(b);
            emit_text(&format!("{x:.16e}"), buf, stats);
            emit_text(&format!("{x:e}"), buf, stats);
            if exact {
                emit_text(&format!("{x:.767e}"), buf, stats);
            }
        }
    }
}

fn boundaries(rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    const M53: u64 = (1 << 53) - 1;
    const M24: u64 = (1 << 24) - 1;
    // (n, p): the value n * 2^p; the odd ones are halfway points.
    let cases: [(u64, i64); 21] = [
        (M53, 971),
        (2 * M53 + 1, 970),
        (1 << 52, -1074),
        ((1 << 52) - 1, -1074),
        (1, -1074),
        (1, -1075),
        (3, -1075),
        (2 * ((1 << 52) - 1) + 1, -1075),
        ((1 << 53) + 1, 0),
        ((1 << 53) + 3, 0),
        (1, 0),
        (M24, 104),
        (2 * M24 + 1, 103),
        (1 << 23, -149),
        ((1 << 23) - 1, -149),
        (1, -149),
        (1, -150),
        (3, -150),
        (2 * ((1 << 23) - 1) + 1, -150),
        ((1 << 24) + 1, 0),
        ((1 << 24) + 3, 0),
    ];
    for (n, p) in cases {
        let (sig, exp10) = exact_decimal(n, p);
        // Each of the last 30 digits, one up and one down.
        for last in 0..30 {
            if last >= sig.len() {
                break;
            }
            let pos = sig.len() - 1 - last;
            for up in [true, false] {
                if let Some((d, e)) = bump(&sig, exp10, pos, up) {
                    emit(rng, &d, e, buf, stats);
                }
            }
        }
        halfway_variants(rng, &sig, exp10, buf, stats);
    }
    for hand in [
        "1e23",
        "8.41e21",
        "9007199254740993",
        "9007199254740993.0",
        "1.00000000000000011102230246251565404236316680908203125",
        "2.2250738585072011e-308",
        "2.2250738585072012e-308",
        "2.2250738585072014e-308",
        "2.4703282292062327208e-324",
        "2.4703282292062327209e-324",
        "4.9406564584124654e-324",
        "1.7976931348623157e308",
        "1.7976931348623158e308",
        "1.7976931348623159e308",
        "1.797693134862315807e308",
        "3.4028235677973366e38",
        "3.4028235677973362e38",
        "7.00649232162408535461864791644958065640130970938257885878534141944895541342930300743319094181060791015625e-46",
    ] {
        buf.clear();
        buf.push_str(hand);
        check(buf, true, stats);
    }
}

fn long_halfway(rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    // A halfway point with many digits: a subnormal, or a small float.
    let (n, p) = if rng.chance(4) {
        halfway_f32(rng)
    } else if rng.chance(8) {
        halfway_f64(rng)
    } else {
        // The lowest binades have the longest expansions.
        let mantissa = (rng.next() & ((1 << 52) - 1)) | (1 << 52);
        (2 * mantissa + 1, rng.range(-1075, -1000) - 1)
    };
    let (sig, exp10) = exact_decimal(n, p);
    let len = sig.len() as i64;
    let around = [
        0,
        1,
        2,
        100,
        766 - len,
        767 - len,
        768 - len,
        769 - len,
        770 - len,
        rng.range(0, 2_000),
    ];
    for zeros in around {
        if zeros < 0 {
            continue;
        }
        let zeros = zeros as usize;
        // The halfway point, then zeros, then a 1: above it by a hair.
        let mut d = sig.clone();
        d.extend(core::iter::repeat(b'0').take(zeros));
        emit(rng, &d, exp10, buf, stats);
        d.push(b'1');
        emit(rng, &d, exp10, buf, stats);
        // Below it by a hair: ...4999...9.
        if let Some((mut d, e)) = bump(&sig, exp10, sig.len() - 1, false) {
            d.extend(core::iter::repeat(b'9').take(zeros));
            emit(rng, &d, e, buf, stats);
            d.push(b'9');
            emit(rng, &d, e, buf, stats);
        }
    }
}

fn spelling(rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    let mut digits = Vec::new();
    // An exponent spelled with leading zeros and any sign.
    let count = 1 + rng.below(19) as usize;
    random_digits(rng, count, &mut digits);
    let exp = rng.range(-340, 310);
    buf.clear();
    buf.push_str(core::str::from_utf8(&digits[..1]).unwrap());
    buf.push('.');
    buf.push_str(core::str::from_utf8(&digits[1..]).unwrap());
    if digits.len() == 1 {
        buf.push('0');
    }
    buf.push(if rng.chance(2) { 'E' } else { 'e' });
    buf.push(if exp < 0 {
        '-'
    } else if rng.chance(2) {
        '+'
    } else {
        '0'
    });
    for _ in 0..rng.below(40) {
        buf.push('0');
    }
    write!(buf, "{}", exp.unsigned_abs()).unwrap();
    check(buf, true, stats);
    // An integer token over 19 digits.
    let count = 20 + rng.below(30) as usize;
    random_digits(rng, count, &mut digits);
    buf.clear();
    if rng.chance(3) {
        buf.push('-');
    }
    buf.push_str(core::str::from_utf8(&digits).unwrap());
    check(buf, true, stats);
    for hand in [
        "-0.0e-999",
        "0e0",
        "-0",
        "0.000e5",
        "0.0000000000000000000000000000000000001e40",
        "1E400",
        "1e-400",
        "1e0000000000000000000308",
        "1e0000000000000000000309",
        "-1e-0000000000000000000324",
        "5e-0000000000000000000324",
        "123456789012345678901234567890",
        "100000000000000000000000",
        "0.1000000000000000055511151231257827021181583404541015625",
    ] {
        buf.clear();
        buf.push_str(hand);
        check(buf, true, stats);
    }
}

fn cancelled(rng: &mut Rng, buf: &mut String, stats: &mut Stats) {
    let mut digits = Vec::new();
    let count = 1 + rng.below(25) as usize;
    random_digits(rng, count, &mut digits);
    let text = core::str::from_utf8(&digits).unwrap().to_string();
    let p = rng.range(-340, 310);
    let zeros = 400 + rng.below(70_000) as usize;
    // 0.{zeros}D e(zeros + p) = D * 10^(p - len)
    buf.clear();
    buf.push_str("0.");
    buf.extend(core::iter::repeat('0').take(zeros));
    buf.push_str(&text);
    write!(buf, "e{}", zeros as i64 + p).unwrap();
    check(buf, true, stats);
    // D{zeros} e-(zeros + p) = D * 10^-p
    buf.clear();
    buf.push_str(&text);
    buf.extend(core::iter::repeat('0').take(zeros));
    write!(buf, "e-{}", zeros as i64 + p).unwrap();
    check(buf, true, stats);
    // The exponent saturates the integer type.
    for exp in ["99999999999999999999999", "9223372036854775808"] {
        for sign in ["", "-"] {
            buf.clear();
            write!(buf, "1e{sign}{exp}").unwrap();
            check(buf, true, stats);
            buf.clear();
            write!(buf, "0.{}e{sign}{exp}", "0".repeat(100)).unwrap();
            check(buf, true, stats);
        }
    }
}

fn run(kind: Kind, seed: u64, count: u64, stats: &mut Stats) {
    let mut rng = Rng(seed);
    let mut buf = String::new();
    for _ in 0..count {
        gen_one(kind, &mut rng, &mut buf, stats);
    }
}

/// `(generator, iterations at 100%)`. Each iteration emits one token, except
/// the halfway generators (about 15), neighbours (3 to 9), boundaries (a few
/// hundred), the long halfway (40) and the spelling and cancelling ones.
const PLAN: [(Kind, u64); 13] = [
    (Kind::Random, 120_000_000),
    (Kind::Bands, 80_000_000),
    (Kind::Long20, 25_000_000),
    (Kind::Long41, 5_000_000),
    (Kind::Long201, 1_000_000),
    (Kind::Long801, 100_000),
    (Kind::HalfwayF64, 5_000_000),
    (Kind::HalfwayF32, 5_000_000),
    (Kind::Neighbours, 12_000_000),
    (Kind::Boundaries, 20),
    (Kind::LongHalfway, 60_000),
    (Kind::Spelling, 1_000_000),
    (Kind::Cancelled, 5_000),
];

fn run_plan(numerator: u64, denominator: u64, threads: usize, seed: u64) -> Stats {
    let mut total = Stats::default();
    for (index, (kind, full)) in PLAN.iter().enumerate() {
        let count = (full * numerator / denominator).max(1);
        let per_thread = count.div_ceil(threads as u64);
        let part = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..threads)
                .map(|t| {
                    scope.spawn(move || {
                        let mut stats = Stats::default();
                        let seed =
                            seed ^ ((index as u64) << 32) ^ ((t as u64 + 1) * 0x1234_5678_9ABC);
                        run(*kind, seed, per_thread, &mut stats);
                        stats
                    })
                })
                .collect();
            let mut part = Stats::default();
            for handle in handles {
                part.add(handle.join().unwrap());
            }
            part
        });
        println!(
            "{kind:?}: {} tokens, {} mismatches",
            part.tokens, part.mismatches
        );
        total.add(part);
    }
    total
}

fn report(total: &Stats) {
    println!(
        "total: {} tokens, {} f64 parses, {} f32 parses, stage checks: wide answered {} \
         / gave up {} / exact alone {}, mismatches {}",
        total.tokens,
        total.parses_f64,
        total.parses_f32,
        total.wide_answered,
        total.wide_gave_up,
        total.exact_checked,
        total.mismatches
    );
    for text in &total.first {
        println!("MISMATCH {text}");
    }
}

/// The fast tier: a few seconds in a debug build.
#[test]
fn differential_quick() {
    let total = run_plan(1, 2_000, 1, 0xB10C_C0DE);
    report(&total);
    assert_eq!(total.mismatches, 0);
    assert!(total.tokens > 100_000);
    assert!(total.wide_gave_up > 0, "the exact stage was never reached");
}

/// Tokens with more than 19 digits at every exponent the formats can reach
/// (and past it), with the digits after the 19th random, all zeros, all nines,
/// or a lone one at the end: the cases the `float-table` feature's bracketing
/// of `[w, w + 1] * 10^q` decides without the slow path, and the ones it must
/// hand over to it.
#[test]
fn long_tokens_at_every_exponent() {
    let mut rng = Rng(0x10_4E75);
    let mut stats = Stats::default();
    let mut digits = Vec::new();
    let mut buf = String::new();
    for exp in -360_i64..=330 {
        for count in [20_usize, 21, 25, 30, 40, 80] {
            for variant in 0..6 {
                random_digits(&mut rng, count, &mut digits);
                match variant {
                    1 => digits[19..].fill(b'0'),
                    2 => digits[19..].fill(b'9'),
                    3 => {
                        digits[19..].fill(b'0');
                        digits[count - 1] = b'1';
                    }
                    _ => {}
                }
                let point = 1 + rng.below(count as u64 - 1) as usize;
                push_decimal(&mut rng, &mut buf, &digits, point, Some(exp));
                check(&buf, false, &mut stats);
            }
        }
    }
    report(&stats);
    assert_eq!(stats.mismatches, 0);
    assert!(stats.tokens > 20_000);
}

/// The long tier, in release mode (see the module docs).
#[test]
#[ignore = "hundreds of millions of tokens; run with --release -- --ignored"]
fn differential_long() {
    let percent = std::env::var("BJ_FLOAT_SCALE")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100);
    let threads = std::env::var("BJ_FLOAT_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map_or(4, usize::from)
                .min(8)
        });
    let seed = std::env::var("BJ_FLOAT_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x5EED_F10A_7000_0001);
    println!("scale {percent}%, {threads} threads, seed {seed:#x}");
    let total = run_plan(percent, 100, threads, seed);
    report(&total);
    assert_eq!(total.mismatches, 0, "seed {seed:#x}");
}

// ---------------------------------------------------------------------------
// The tables and the arithmetic.

/// The top 128 bits of `5^n` (floor) and the exponent they are scaled by.
fn top128_of_pow5(n: u32) -> (u128, i64) {
    let power = Nat::pow(5, n);
    (power.top_bits(128).0, i64::from(power.bit_len()) - 128)
}

#[cfg(not(feature = "float-table"))]
#[test]
fn step_table_is_exact() {
    for j in [-3_i64, -2, -1, 1, 2] {
        let index = (if j < 0 { j + 3 } else { j + 2 }) as usize;
        let (high, low, exp) = POW5_STEP[index];
        let c = (u128::from(high) << 64) | u128::from(low);
        assert_eq!(c >> 127, 1, "normalized");
        let n = (128 * j.unsigned_abs()) as u32;
        if j > 0 {
            let (want, want_exp) = top128_of_pow5(n);
            assert_eq!(c, want, "5^{}", 128 * j);
            assert_eq!(i64::from(exp), want_exp);
        } else {
            // floor(2^(L + 127) / 5^n) with L the bit length of 5^n:
            // c * 5^n <= 2^(L+127) < (c + 1) * 5^n.
            let power = Nat::pow(5, n);
            let l = power.bit_len();
            assert_eq!(i64::from(exp), -i64::from(l + 127));
            let product = Nat::from_u128(c).mul(&power);
            let mut target = Nat::from_u128(1);
            target.shl(l + 127);
            let next = Nat::from_u128(c + 1).mul(&power);
            assert!(product.compare(&target).is_le());
            assert!(target.compare(&next).is_lt());
        }
    }
}

/// Every entry of the full table (the one behind `float-table`) against big
/// integers: normalized, within one unit of `5^q / 2^e`, and rounded the way
/// Eisel-Lemire's exactness checks assume: down, except for `-27 <= q < 0`,
/// where `5^q` is not exact and the entry is rounded up.
#[test]
fn full_table_is_exact() {
    use crate::float::table::{POW5_128, POW5_HI, POW5_LO};
    assert_eq!(POW5_128.len() as i64, POW5_HI - POW5_LO + 1);
    for q in POW5_LO..=POW5_HI {
        let (high, low) = POW5_128[(q - POW5_LO) as usize];
        let c = (u128::from(high) << 64) | u128::from(low);
        assert_eq!(c >> 127, 1, "q = {q} not normalized");
        if q >= 0 {
            // Truncated: exactly the top 128 bits of 5^q.
            assert_eq!(c, top128_of_pow5(q as u32).0, "5^{q}");
        } else {
            // With p = 5^-q and L its bit length, 5^q * 2^(L + 127) = 2^(L + 127) / p,
            // so f = floor(2^(L + 127) / p) satisfies f * p <= 2^(L + 127) < (f + 1) * p.
            let power = Nat::pow(5, q.unsigned_abs() as u32);
            let mut target = Nat::from_u128(1);
            target.shl(power.bit_len() + 127);
            let f = c - u128::from(q >= -27);
            assert!(
                Nat::from_u128(f).mul(&power).compare(&target).is_le(),
                "5^{q}: too high"
            );
            assert!(
                target.compare(&Nat::from_u128(f + 1).mul(&power)).is_lt(),
                "5^{q}: too low"
            );
        }
    }
}

/// The default 129-entry table is the middle of the full one.
#[cfg(not(feature = "float-table"))]
#[test]
fn default_table_is_a_slice_of_the_full_table() {
    use crate::float::table::POW5_128 as FULL;
    use crate::float::{POW5_128, POW5_HI, POW5_LO};
    for q in POW5_LO..=POW5_HI {
        assert_eq!(
            POW5_128[(q - POW5_LO) as usize],
            FULL[(q + 342) as usize],
            "5^{q}"
        );
    }
}

#[test]
fn floor_log2_pow5_is_within_one() {
    for q in -1_200_i64..=1_200 {
        let bits = i64::from(Nat::pow(5, q.unsigned_abs() as u32).bit_len());
        // floor(log2 5^n) = bits - 1; for q < 0 it is -bits (5^n is no power of two).
        let exact = if q >= 0 { bits - 1 } else { -bits };
        let got = floor_log2_pow5(q);
        assert!(got.abs_diff(exact) <= 1, "q = {q}: {got} vs {exact}");
        if q.abs() < 600 {
            assert_eq!(got, exact, "q = {q}");
        }
    }
}

/// `|c * 2^e - 5^q| < 5 * 2^e` for every `q` the slow path can ask for, and
/// `c` normalized.
#[test]
fn power_of_five_error_is_below_five_units() {
    let mut worst = 0_u128;
    for q in -342_i64..=308 {
        let (c, e) = power_of_five(q);
        assert_eq!(c >> 127, 1, "q = {q} not normalized");
        if q >= 0 {
            let (want, want_exp) = top128_of_pow5(q as u32);
            assert_eq!(e, want_exp, "q = {q}");
            let diff = c.abs_diff(want);
            worst = worst.max(diff);
            assert!(diff <= 5, "q = {q}: off by {diff}");
        } else {
            // 5^q = 1 / 5^n; c * 2^e ~ 1 / 5^n  <=>  c * 5^n ~ 2^-e.
            let power = Nat::pow(5, (-q) as u32);
            let mut target = Nat::from_u128(1);
            target.shl((-e) as u32);
            let product = Nat::from_u128(c).mul(&power);
            let diff = if product.compare(&target).is_ge() {
                product.sub(&target)
            } else {
                target.sub(&product)
            };
            // The error in units is diff / 5^n.
            let units = (0..=5)
                .find(|&u| {
                    let mut t = power.clone();
                    t.mul_small(u);
                    t.compare(&diff).is_ge()
                })
                .unwrap_or(99);
            worst = worst.max(u128::from(units));
            assert!(units < 5, "q = {q}: off by up to {units}");
        }
    }
    println!("worst power-of-five error: {worst} units (bound 5, margin 8)");
}

#[test]
fn round_u128_matches_the_hardware_conversion() {
    let mut rng = Rng(7);
    for i in 0..2_000_000 {
        let x = if i % 3 == 0 {
            // Exactly halfway for f64 (53 bits plus a half bit) or just off it.
            let width = 54 + rng.below(70) as u32;
            let m = (1_u128 << 52) | u128::from(rng.next() >> 12);
            let tie = (m << (width - 53)) | (1 << (width - 54));
            tie + u128::from(rng.below(3)) - 1
        } else {
            ((u128::from(rng.next()) << 64) | u128::from(rng.next())) >> rng.below(128)
        };
        if x == 0 {
            continue;
        }
        assert_eq!(round_u128(&F64, x, 0), (x as f64).to_bits(), "f64 {x:#x}");
        assert_eq!(
            round_u128(&F32, x, 0),
            u64::from((x as f32).to_bits()),
            "f32 {x:#x}"
        );
    }
    for x in [1_u64 << 63, (1 << 63) | 1, u64::MAX, (1 << 63) | (1 << 10)] {
        assert_eq!(round_top(&F64, x, false, 0), (x as f64).to_bits(), "{x:#x}");
    }
}

#[test]
fn round_top_handles_the_range_ends() {
    // 2^1023 and 2^1024 (infinity); the smallest subnormal and its half.
    assert_eq!(
        round_top(&F64, 1 << 63, false, 1023 - 63),
        0x7FE0_0000_0000_0000
    );
    assert_eq!(round_top(&F64, 1 << 63, false, 1024 - 63), F64.inf_bits);
    assert_eq!(round_top(&F64, 1 << 63, false, -1074 - 63), 1);
    // Exactly half of the smallest subnormal: even, so zero; above it: one.
    assert_eq!(round_top(&F64, 1 << 63, false, -1075 - 63), 0);
    assert_eq!(round_top(&F64, 1 << 63, true, -1075 - 63), 1);
    assert_eq!(round_top(&F64, u64::MAX, true, -1075 - 63), 1);
    assert_eq!(round_top(&F64, u64::MAX, true, -1076 - 63), 0);
    assert_eq!(round_top(&F64, u64::MAX, true, -1200 - 63), 0);
    assert_eq!(round_top(&F32, 1 << 63, false, -149 - 63), 1);
    assert_eq!(round_top(&F32, 1 << 63, false, -150 - 63), 0);
    assert_eq!(round_top(&F32, 1 << 63, false, 127 - 63), 0x7F00_0000);
    assert_eq!(round_top(&F32, 1 << 63, false, 128 - 63), F32.inf_bits);
    // A huge exponent must not overflow the shifts.
    assert_eq!(round_top(&F64, 1 << 63, false, 100_000), F64.inf_bits);
    assert_eq!(round_top(&F64, 1 << 63, false, -100_000), 0);
}

#[test]
fn big_arithmetic_matches_the_test_integer() {
    let mut rng = Rng(11);
    for _ in 0..2_000 {
        let mut big = Big::new();
        let mut nat = Nat(Vec::new());
        for _ in 0..=rng.below(60) {
            let m = rng.next() as u32 | 1;
            let a = rng.next() as u32;
            big.mul_add(m, a);
            nat.mul_small(m);
            // nat += a
            let mut carry = u64::from(a);
            if nat.0.is_empty() {
                nat.0.push(0);
            }
            for limb in &mut nat.0 {
                let t = u64::from(*limb) + carry;
                *limb = t as u32;
                carry = t >> 32;
                if carry == 0 {
                    break;
                }
            }
            if carry != 0 {
                nat.0.push(carry as u32);
            }
        }
        assert_eq!(&big.limbs[..big.len], &nat.0[..]);
        let shift = rng.below(200) as u32;
        let mut shifted = Big::new();
        shifted.limbs[..big.len].copy_from_slice(&big.limbs[..big.len]);
        shifted.len = big.len;
        shifted.shl(shift);
        let mut copy = nat.clone();
        copy.shl(shift);
        assert_eq!(&shifted.limbs[..shifted.len], &copy.0[..]);
        // The order agrees with the test integer's.
        assert_eq!(big.compare(&shifted), nat.compare(&copy));
        assert_eq!(shifted.compare(&big), copy.compare(&nat));
        assert_eq!(big.compare(&big), core::cmp::Ordering::Equal);
        // Powers of five and `from_u64`.
        let n = rng.next() >> rng.below(64);
        let mut a = Big::from_u64(n);
        let mut b = Nat::from_u128(u128::from(n));
        let k = rng.below(60) as u32;
        a.mul_pow5(k);
        for _ in 0..k {
            b.mul_small(5);
        }
        assert_eq!(&a.limbs[..a.len], &b.0[..]);
    }
}

/// The comparison alone: a token's value against the halfway point above the
/// float `below`, where the two are as close as the format allows.
#[test]
fn exact_decides_near_the_halfway_point() {
    let mut rng = Rng(21);
    let mut buf = String::new();
    let mut stats = Stats::default();
    for _ in 0..3_000 {
        let (n, p) = if rng.chance(2) {
            halfway_f64(&mut rng)
        } else {
            halfway_f32(&mut rng)
        };
        let (sig, exp10) = exact_decimal(n, p);
        halfway_variants(&mut rng, &sig, exp10, &mut buf, &mut stats);
    }
    assert_eq!(stats.mismatches, 0, "{:?}", stats.first);
}
/// The one-product shortcut (64-bit targets) agrees with rounding both bounds:
/// whenever it answers, so do they, with the same bits; and it never answers
/// where they disagree. Half the inputs sit within a few units of a halfway
/// point.
#[cfg(target_pointer_width = "64")]
#[test]
fn clear_of_halfway_agrees_with_the_two_bounds() {
    let mut rng = Rng(5);
    let (mut certain, mut uncertain) = (0_u32, 0_u32);
    for _ in 0..1_000_000 {
        for format in [&F64, &F32] {
            let base_shift = 63 - i64::from(format.mant);
            let inf_biased = (format.inf_bits >> format.mant) as i64;
            let biased = if rng.chance(2) {
                rng.range(1, inf_biased)
            } else {
                rng.range(base_shift - 62, 0)
            };
            let shift = if biased >= 1 {
                base_shift
            } else {
                base_shift + 1 - biased
            };
            let lz = rng.below(2) as u32;
            let low_bits = 64 + shift as u32;
            let mask = (1_u128 << low_bits) - 1;
            let half = 1_u128 << (low_bits - 1);
            let random = (u128::from(rng.next()) << 64) | u128::from(rng.next());
            let rest = if rng.chance(2) {
                (half as i128 + i128::from(rng.range(-12, 12))) as u128
            } else {
                random & mask
            };
            let n = ((random.rotate_left(17) | (1 << 127)) & !mask | rest) & !u128::from(lz == 1);
            let x = n >> lz;
            let e2 = biased - 63 - format.bias - 64 + i64::from(lz);
            let pair = {
                let (a, b) = (
                    round_u128(format, x.saturating_sub(MARGIN), e2),
                    round_u128(format, x + MARGIN, e2),
                );
                (a == b).then_some(a)
            };
            let quick = round_clear_of_halfway(format, x, e2);
            if let Some(bits) = quick {
                certain += 1;
                assert_eq!(pair, Some(bits), "x = {x:#x}, e2 = {e2}");
            } else {
                uncertain += 1;
            }
            if pair.is_none() {
                assert_eq!(quick, None, "x = {x:#x}, e2 = {e2}");
            }
        }
    }
    println!("clear of halfway: {certain} answered, {uncertain} not");
    assert!(certain > 100_000 && uncertain > 100_000);
}

/// The product the slow path brackets, `floor(w * c / 2^64)` with `c` the
/// composed power of five, is within 6 units of the exact `w * 5^q / 2^(e+64)`
/// (the margin is 8), for every `q` and the extremes of `w`.
#[test]
fn product_error_is_below_the_margin() {
    let mut rng = Rng(99);
    let mut worst = 0_u128;
    for q in -342_i64..=308 {
        let (c, e5) = power_of_five(q);
        let power = Nat::pow(5, q.unsigned_abs() as u32);
        for k in 0..24 {
            let w = match k {
                0 => 1,
                1 => u64::MAX,
                2 => 9_999_999_999_999_999_999,
                3 => 1 << 63,
                _ => (rng.next() >> rng.below(64)).max(1),
            };
            let w = w << w.leading_zeros();
            let x = mul_64_128(w, c);
            let units = if q >= 0 {
                let product = Nat::from_u128(u128::from(w)).mul(&power);
                x.abs_diff(product.extract(e5 + 64, 128))
            } else {
                // x ~ w / 5^n / 2^(e5 + 64)  <=>  x * 5^n ~ w * 2^-(e5 + 64).
                let mut target = Nat::from_u128(u128::from(w));
                target.shl((-(e5 + 64)) as u32);
                let product = Nat::from_u128(x).mul(&power);
                let diff = if product.compare(&target).is_ge() {
                    product.sub(&target)
                } else {
                    target.sub(&product)
                };
                (0..=9)
                    .find(|&u| {
                        let mut t = power.clone();
                        t.mul_small(u);
                        t.compare(&diff).is_ge()
                    })
                    .map_or(99, u128::from)
            };
            worst = worst.max(units);
            assert!(units < MARGIN, "q = {q}, w = {w:#x}: {units} units");
        }
    }
    println!("worst product error: {worst} units (margin {MARGIN})");
}
