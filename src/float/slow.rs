//! The slow path of the float parser, in safe Rust and without `core`'s
//! `FromStr`: correctly rounded `f64` and `f32` for every token the fast paths
//! hand over (exponents outside the 128-bit table, more than 19 digits,
//! subnormals, and results too close to a rounding boundary).
//!
//! Two stages, both shared by `f32` and `f64` through a runtime [`Format`] so
//! the code exists once:
//!
//! 1. [`wide`]: Eisel-Lemire over the whole exponent range, with an explicit
//!    error interval. `5^q` is built from the 129-entry table and a 5-entry
//!    table of `5^(128 j)`; its error is below five units in the last of 128
//!    bits. The value is bracketed by a lower and an upper bound (a truncated
//!    digit string widens it by one unit of the last kept digit, the table
//!    error by [`MARGIN`]); rounding is monotone, so if both bounds round to
//!    the same float, that is the answer. The interval is only ever ambiguous
//!    within about 2^-120 of a rounding boundary.
//! 2. [`exact`]: for the rest, the two neighbouring floats the interval ended
//!    between are told apart by comparing the token's value with their halfway
//!    point exactly: both are scaled to integers (the digits, at most 768 plus a
//!    sticky one as in `core`, times a power of five; the halfway point
//!    `(2m + 1) * 2^(p - 1)` times a power of five) in a fixed big integer and
//!    compared. Multiplication and shifts only.
//!
//! No heap, no floating-point arithmetic, no `unsafe`.

// Every cast is range-checked by the callers or follows a comparison, as in the
// parent module; the one-letter names are the maths (w, q, c, x).
#![allow(clippy::cast_possible_wrap, clippy::many_single_char_names)]

#[cfg(not(feature = "float-table"))]
use super::POW5_HI;
use super::{POW5_128, POW5_LO};
use core::cmp::Ordering;

#[cfg(test)]
mod tests;

/// The parameters of an IEEE binary format that rounding needs.
pub(super) struct Format {
    /// Explicit mantissa bits.
    mant: u32,
    /// Exponent bias.
    bias: i64,
    /// The bit pattern of infinity (biased exponent all ones, no mantissa).
    inf_bits: u64,
    /// Below this `q`, `w * 10^q` (w < 2^64) is less than half the smallest
    /// subnormal: the result is zero.
    q_min: i64,
    /// Above this `q`, `w * 10^q` (w >= 1) is beyond the range: infinity.
    q_max: i64,
}

pub(super) const F64: Format = Format {
    mant: 52,
    bias: 1023,
    inf_bits: 0x7FF << 52,
    q_min: -342,
    q_max: 308,
};

pub(super) const F32: Format = Format {
    mant: 23,
    bias: 127,
    inf_bits: 0xFF << 23,
    q_min: -64,
    q_max: 38,
};

/// `5^(128 j)` for `j` in `-3..=-1` and `1..=2`, as `(high, low, exponent)`:
/// the 128-bit normalized significand (truncated; for `j < 0` the floor of
/// `2^k / 5^(128 |j|)`) and the power of two it is scaled by. A unit test
/// recomputes every entry with a big integer.
#[cfg(not(feature = "float-table"))]
#[rustfmt::skip]
#[allow(clippy::unreadable_literal)]
const POW5_STEP: [(u64, u64, i16); 5] = [
    (0xA686E3E8B11B0857, 0x88DB9FFFD5E6810E, -1019), // 5^-384
    (0xC0314325637A1939, 0xFA911155FEFB5308, -722),  // 5^-256
    (0xDDD0467C64BCE4A0, 0xAC7CB3F6D05DDBDE, -425),  // 5^-128
    (0x93BA47C980E98CDF, 0xC66F336C36B10137, 170),   // 5^128
    (0xAA7EEBFB9DF9DE8D, 0xDDBB901B98FEEAB7, 467),   // 5^256
];

/// A rounding tie: exactly half of the bits shifted out.
const HALF: u64 = 1 << 63;

/// Half-width of the error interval, in units of the last of 128 bits: the
/// composed power of five is off by less than 5, and the product with the
/// (at most 64-bit) significand adds less than one more.
const MARGIN: u128 = 8;

/// The most significant digits kept exactly: `core`'s bound. A halfway point
/// between two floats has at most 767 significant digits, so a sticky digit
/// after 768 decides every comparison.
const MAX_DIGITS: usize = 768;

/// 82 limbs of 32 bits: 768 digits plus the sticky digit need 2,555 bits; the
/// halfway side of [`exact`] (54 bits times a power of five of at most 1,092)
/// 2,591. The exponent is bounded because `q` is within `q_min..=q_max` when
/// `exact` is reached.
const LIMBS: usize = 82;

const POW5_13: u32 = 1_220_703_125;

const POW5_U32: [u32; 13] = [
    1,
    5,
    25,
    125,
    625,
    3_125,
    15_625,
    78_125,
    390_625,
    1_953_125,
    9_765_625,
    48_828_125,
    244_140_625,
];

const POW10_U32: [u32; 10] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
];

/// `floor(q * log2(5))`, exact for `|q| < 600` and off by at most one (the
/// constant rounds up) below `|q| < 1,200`.
const fn floor_log2_pow5(q: i64) -> i64 {
    (q * 152_170) >> 16
}

/// The floats' bit pattern (without the sign) of `mantissa * 10^exp10`.
///
/// `mantissa` holds every digit unless `truncated`, in which case the digits
/// of `token` are read again. `mantissa == 0` (all digits zero) is zero.
#[inline(never)]
pub(super) fn slow(
    format: &Format,
    token: &[u8],
    mantissa: u64,
    exp10: i64,
    truncated: bool,
) -> u64 {
    let (w, q, inexact) = if truncated {
        leading_digits(token, exp10)
    } else {
        (mantissa, exp10, false)
    };
    if w == 0 {
        return 0;
    }
    #[cfg(feature = "float-table")]
    if truncated {
        if let Some(bits) = bracket(format, w, q, inexact) {
            return bits;
        }
    }
    match wide(format, w, q, inexact) {
        Ok(bits) => bits,
        Err(below) => exact(format, token, exp10, below),
    }
}

/// The bit pattern of a token with more than 19 digits, when plain
/// Eisel-Lemire is certain about both ends of `[w, w + 1] * 10^q` (the value
/// lies between them, and rounding is monotone) and gives the same float: the
/// way `core` does it. `None` for anything else, which [`wide`] then settles.
///
/// With the full table this covers every exponent; the default table would miss
/// the large ones, so it is not tried there (the default build skips this).
#[cfg(feature = "float-table")]
#[inline]
fn bracket(format: &Format, w: u64, q: i64, inexact: bool) -> Option<u64> {
    let el = |w: u64| {
        if format.mant == 52 {
            super::eisel_f64(q, w)
        } else {
            super::eisel_f32(q, w)
        }
    };
    let (mantissa, power2) = el(w)?;
    // `w` is below 10^19 (the first 19 digits), so `w + 1` cannot overflow.
    if inexact && el(w + 1)? != (mantissa, power2) {
        return None;
    }
    Some((power2 << format.mant) | mantissa)
}

/// The first 19 significant digits of the token as `w`, the exponent that goes
/// with them, and whether a dropped digit was not zero (the value is then in
/// `(w, w + 1) * 10^q`).
fn leading_digits(token: &[u8], exp10: i64) -> (u64, i64, bool) {
    // The exponent part is short: look for its `e` from the end.
    let mantissa_end = token
        .iter()
        .rposition(|&byte| byte == b'e' || byte == b'E')
        .unwrap_or(token.len());
    let mantissa = &token[..mantissa_end];
    let mut w = 0_u64;
    let mut significant = 0_u32;
    let mut index = 0;
    while significant < 19 && index < mantissa.len() {
        // With the full table this is a hot path (the whole of a long token's
        // work after the scan): eight digits at a time once the first one is in.
        #[cfg(feature = "float-table")]
        if significant > 0 && significant <= 11 {
            if let Some(chunk) = mantissa.get(index..index + 8) {
                let digits = u64::from_le_bytes(chunk.try_into().unwrap()) ^ 0x3030_3030_3030_3030;
                let non_digits =
                    (digits.wrapping_add(0x7676_7676_7676_7676) | digits) & 0x8080_8080_8080_8080;
                if non_digits == 0 {
                    w = w * 100_000_000 + super::parse_eight_digits(digits);
                    significant += 8;
                    index += 8;
                    continue;
                }
            }
        }
        let byte = mantissa[index];
        index += 1;
        if byte == b'-' || byte == b'.' || (significant == 0 && byte == b'0') {
            continue;
        }
        w = w * 10 + u64::from(byte - b'0');
        significant += 1;
    }
    // The rest holds digits and at most one `.`; both loops vectorize.
    let rest = &mantissa[index..];
    #[allow(clippy::naive_bytecount)] // a plain loop, so that it vectorizes
    let points = rest.iter().filter(|&&byte| byte == b'.').count();
    let nonzero = rest.iter().fold(0_u8, |any, &byte| {
        any | u8::from((byte ^ b'0').wrapping_sub(1) < 9)
    });
    let dropped = (rest.len() - points) as i64;
    (w, exp10.saturating_add(dropped), nonzero != 0)
}

/// `5^q`'s significand from the table, for `q` in `POW5_LO..=POW5_HI`.
fn table_power(q: i64) -> u128 {
    let (high, low) = POW5_128[(q - POW5_LO) as usize];
    (u128::from(high) << 64) | u128::from(low)
}

/// The 256-bit product of `a` and `b` as `(high, low)` halves.
#[cfg(not(feature = "float-table"))]
#[inline]
fn mul_wide(a: u128, b: u128) -> (u128, u128) {
    // Widening 64-bit multiplications only: written with u128 operands the
    // compiler cannot always see that the halves are 64 bits and emits full
    // 128-bit multiplications.
    let (a_high, a_low) = ((a >> 64) as u64, a as u64);
    let (b_high, b_low) = ((b >> 64) as u64, b as u64);
    let low_low = u128::from(a_low) * u128::from(b_low);
    let cross_1 = u128::from(a_low) * u128::from(b_high);
    let cross_2 = u128::from(a_high) * u128::from(b_low);
    let high_high = u128::from(a_high) * u128::from(b_high);
    let carry = ((low_low >> 64) + u128::from(cross_1 as u64) + u128::from(cross_2 as u64)) >> 64;
    let high = high_high + (cross_1 >> 64) + (cross_2 >> 64) + carry;
    let low = low_low.wrapping_add(cross_1.wrapping_add(cross_2) << 64);
    (high, low)
}
/// `(c, e)` with bit 127 of `c` set and `|c - 5^q / 2^e| < 5`, for `q` in
/// `-342..=308`.
///
/// Inside the table it is the table entry; outside, `q = 128 j + r` with
/// `r` in `-64..64` and the entry for `5^r` times the entry for `5^(128 j)`,
/// the top 128 bits of the exact 256-bit product. With the `float-table`
/// feature the table covers the whole range, and the error is below one unit.
#[cfg(feature = "float-table")]
fn power_of_five(q: i64) -> (u128, i64) {
    (table_power(q), floor_log2_pow5(q) - 127)
}

#[cfg(not(feature = "float-table"))]
fn power_of_five(q: i64) -> (u128, i64) {
    if (POW5_LO..=POW5_HI).contains(&q) {
        return (table_power(q), floor_log2_pow5(q) - 127);
    }
    let j = (q + 64) >> 7;
    let r = q - (j << 7);
    let (step_high, step_low, step_exp) = POW5_STEP[(j + 3 - i64::from(j > 0)) as usize];
    let a = table_power(r);
    let b = (u128::from(step_high) << 64) | u128::from(step_low);
    let (high, low) = mul_wide(a, b);
    let exp = floor_log2_pow5(r) - 127 + i64::from(step_exp);
    // Both factors are in [2^127, 2^128), so the product has 255 or 256 bits;
    // normalize without a branch (which of the two it is looks random).
    let short = (high >> 127) as u32 ^ 1;
    (
        (high << short) | ((low >> 127) & u128::from(short)),
        exp + 128 - i64::from(short),
    )
}

/// The floor of `a * c / 2^64`, the top 128 bits of a 192-bit product.
fn mul_64_128(a: u64, c: u128) -> u128 {
    let (c_high, c_low) = ((c >> 64) as u64, c as u64);
    u128::from(a) * u128::from(c_high) + ((u128::from(a) * u128::from(c_low)) >> 64)
}

/// Rounds `(top + d) * 2^e2` to nearest even, where `top` has bit 63 set and
/// `d` in `[0, 1)` is not zero exactly when `sticky`. Returns the bit pattern
/// of the format without the sign. Monotone in the value, which is what makes
/// [`wide`] sound.
#[allow(clippy::needless_bitwise_bool)]
fn round_top(format: &Format, top: u64, sticky: bool, e2: i64) -> u64 {
    // The biased exponent of the leading bit.
    let biased = e2 + 63 + format.bias;
    if biased >= (format.inf_bits >> format.mant) as i64 {
        return format.inf_bits;
    }
    let base_shift = 63 - i64::from(format.mant);
    // A subnormal has fewer bits: shift out one more per step below 1.
    let shift = if biased >= 1 {
        base_shift
    } else {
        base_shift + 1 - biased
    };
    if shift > 64 {
        // Below half the smallest subnormal.
        return 0;
    }
    let shift = shift as u32;
    let (kept, rest) = if shift == 64 {
        (0, top)
    } else {
        (top >> shift, top << (64 - shift))
    };
    // Bitwise, not short-circuit: whether it rounds up is a coin flip.
    let up = (rest > HALF) | ((rest == HALF) & (sticky | (kept & 1 == 1)));
    // For a normal number `kept` includes the hidden bit, which supplies the
    // exponent field's last step; a carry out of the mantissa moves to the
    // next binade, and the largest finite value rounds into infinity.
    let base = if biased >= 1 { (biased - 1) as u64 } else { 0 };
    ((base << format.mant) + kept + u64::from(up)).min(format.inf_bits)
}

/// Rounds `x * 2^e2` for `x > 0`.
fn round_u128(format: &Format, x: u128, e2: i64) -> u64 {
    if x == 0 {
        return 0;
    }
    let lz = x.leading_zeros();
    let normalized = x << lz;
    round_top(
        format,
        (normalized >> 64) as u64,
        normalized as u64 != 0,
        e2 + 64 - i64::from(lz),
    )
}

/// Eisel-Lemire with an interval: the correctly rounded bit pattern of
/// `w * 10^q` (or of anything in `[w, w + 1) * 10^q` if `inexact`).
///
/// `Err(below)` when a halfway point lies inside the error interval: the value
/// is between the floats `below` and `below + 1` (the interval is far narrower
/// than the gap between floats, so they are neighbours).
fn wide(format: &Format, w: u64, q: i64, inexact: bool) -> Result<u64, u64> {
    if q < format.q_min {
        return Ok(0);
    }
    if q > format.q_max {
        return Ok(format.inf_bits);
    }
    let (c, e5) = power_of_five(q);
    // `w` is below 10^19 when it comes from a truncated token, so `w + 1`
    // cannot overflow; the same shift serves both bounds.
    let w_high = w + u64::from(inexact);
    let lz = w_high.leading_zeros();
    let e2 = e5 + q + 64 - i64::from(lz);
    let x = mul_64_128(w << lz, c);
    // The common case on a 64-bit machine: one product, and a check that no
    // halfway point is within the margin of it. (A 32-bit target skips it: it
    // is faster by a few nanoseconds and costs several hundred bytes.)
    #[cfg(target_pointer_width = "64")]
    if !inexact {
        if let Some(bits) = round_clear_of_halfway(format, x, e2) {
            return Ok(bits);
        }
    }
    let low = x.saturating_sub(MARGIN);
    let high = if inexact {
        mul_64_128(w_high << lz, c)
    } else {
        x
    } + MARGIN;
    let (below, above) = (round_u128(format, low, e2), round_u128(format, high, e2));
    if below == above {
        Ok(below)
    } else {
        Err(below)
    }
}

/// `round_u128(format, x, e2)` if no halfway point lies within [`MARGIN`] of
/// `x`, otherwise (and for results too close to the ends of the range to be
/// checked this way) `None`, which only means "ask the two-bound rounding".
///
/// Rounding `x - MARGIN` and `x + MARGIN` gives the same result exactly when no
/// halfway point is between them: crossing a point where the result changes
/// without a tie (a representable value) changes nothing, because both sides
/// round to it.
#[cfg(target_pointer_width = "64")]
#[inline]
fn round_clear_of_halfway(format: &Format, x: u128, e2: i64) -> Option<u64> {
    let lz = x.leading_zeros();
    let n = x << lz;
    let e = e2 + 64 - i64::from(lz);
    let biased = e + 63 + format.bias;
    let base_shift = 63 - i64::from(format.mant);
    let shift = if biased >= 1 {
        base_shift
    } else {
        base_shift + 1 - biased
    };
    if shift > 63 || biased >= (format.inf_bits >> format.mant) as i64 {
        return None;
    }
    // In `n`, the bits below the kept ones are the low `64 + shift`; a halfway
    // point has the top one of those set and the rest clear.
    let low_bits = 64 + shift as u32;
    let rest = n & ((1_u128 << low_bits) - 1);
    let half = 1_u128 << (low_bits - 1);
    (rest.abs_diff(half) > MARGIN << lz)
        .then(|| round_top(format, (n >> 64) as u64, n as u64 != 0, e))
}

/// A little-endian big integer of fixed capacity. An operation that would
/// outgrow it panics on the index, never wraps: the bounds above make that a
/// logic error, not an input.
struct Big {
    len: usize,
    limbs: [u32; LIMBS],
}

impl Big {
    const fn new() -> Self {
        Self {
            len: 0,
            limbs: [0; LIMBS],
        }
    }

    fn from_u64(n: u64) -> Self {
        let mut big = Self::new();
        big.limbs[0] = n as u32;
        big.limbs[1] = (n >> 32) as u32;
        big.len = if big.limbs[1] != 0 {
            2
        } else {
            usize::from(big.limbs[0] != 0)
        };
        big
    }

    /// `self = self * m + add`.
    fn mul_add(&mut self, m: u32, add: u32) {
        let mut carry = u64::from(add);
        for limb in &mut self.limbs[..self.len] {
            let t = u64::from(*limb) * u64::from(m) + carry;
            *limb = t as u32;
            carry = t >> 32;
        }
        if carry != 0 {
            self.limbs[self.len] = carry as u32;
            self.len += 1;
        }
    }

    /// `self = self * 5^n`.
    fn mul_pow5(&mut self, mut n: u32) {
        while n >= 13 {
            self.mul_add(POW5_13, 0);
            n -= 13;
        }
        if n > 0 {
            self.mul_add(POW5_U32[n as usize], 0);
        }
    }

    /// `self = self << bits`.
    fn shl(&mut self, bits: u32) {
        if self.len == 0 {
            return;
        }
        let (limbs, bits) = ((bits / 32) as usize, bits % 32);
        if bits > 0 {
            let mut carry = 0_u32;
            for limb in &mut self.limbs[..self.len] {
                let value = *limb;
                *limb = (value << bits) | carry;
                carry = value >> (32 - bits);
            }
            if carry != 0 {
                self.limbs[self.len] = carry;
                self.len += 1;
            }
        }
        if limbs > 0 {
            self.limbs.copy_within(..self.len, limbs);
            self.limbs[..limbs].fill(0);
            self.len += limbs;
        }
    }

    fn compare(&self, other: &Self) -> Ordering {
        self.len.cmp(&other.len).then_with(|| {
            let (a, b) = (&self.limbs[..self.len], &other.limbs[..other.len]);
            a.iter().rev().cmp(b.iter().rev())
        })
    }
}

/// Loads the decimal digits of `token` (up to 768 significant ones, in chunks
/// of nine) into `big`. Returns the exponent `e` such that the value is
/// `big * 10^e`, with a digit that did not fit, if it was not zero, represented
/// by an appended `1`: the value stays strictly between the neighbours of the
/// loaded digits, where no halfway point lies.
fn load(big: &mut Big, token: &[u8], exp10: i64) -> i64 {
    let mut started = false;
    let mut loaded = 0_usize;
    let mut chunk = 0_u32;
    let mut chunk_len = 0_usize;
    let mut dropped = 0_i64;
    let mut dropped_nonzero = false;
    for &byte in token {
        match byte {
            b'-' | b'.' => {}
            b'e' | b'E' => break,
            digit => {
                if !started {
                    if digit == b'0' {
                        continue;
                    }
                    started = true;
                }
                // Trailing zeros are folded like any digit: the cut must fall
                // on the 768th digit so the sticky digit lands in a cell that
                // no halfway point can occupy.
                if loaded < MAX_DIGITS {
                    chunk = chunk * 10 + u32::from(digit - b'0');
                    chunk_len += 1;
                    loaded += 1;
                    if chunk_len == 9 {
                        big.mul_add(POW10_U32[9], chunk);
                        chunk = 0;
                        chunk_len = 0;
                    }
                } else {
                    dropped += 1;
                    dropped_nonzero |= digit != b'0';
                }
            }
        }
    }
    if chunk_len > 0 {
        big.mul_add(POW10_U32[chunk_len], chunk);
    }
    if dropped_nonzero {
        big.mul_add(10, 1);
        dropped -= 1;
    }
    exp10.saturating_add(dropped)
}

/// The exact path: which of the floats `below` and `below + 1` is the token's
/// value rounded to nearest even, when the value is between them.
///
/// The halfway point between them is `(2m + 1) * 2^q` with `q = p - 1`, for
/// `below = m * 2^p`. The value is `D * 10^e` for the loaded digits `D`, so
/// both are multiplied up to integers: `D * 5^e * 2^e` against
/// `(2m + 1) * 2^q` for `e >= 0`, and, multiplying through by `10^-e`, `D`
/// against `(2m + 1) * 5^-e * 2^(q - e)` for `e < 0`. Either way the powers of
/// two differ by `e - q`, which is applied to the smaller side by a shift.
#[cold]
#[inline(never)]
fn exact(format: &Format, token: &[u8], exp10: i64, below: u64) -> u64 {
    let mut digits = Big::new();
    let e = load(&mut digits, token, exp10);
    let field = below >> format.mant;
    let fraction = below & ((1 << format.mant) - 1);
    let (m, p) = if field == 0 {
        (fraction, 1 - format.bias - i64::from(format.mant))
    } else {
        (
            fraction | (1 << format.mant),
            field as i64 - format.bias - i64::from(format.mant),
        )
    };
    let q = p - 1;
    let mut half = Big::from_u64(2 * m + 1);
    if e >= 0 {
        digits.mul_pow5(e as u32);
    } else {
        half.mul_pow5(e.unsigned_abs() as u32);
    }
    // Make the powers of two equal.
    let shift = e - q;
    if shift >= 0 {
        digits.shl(shift as u32);
    } else {
        half.shl(shift.unsigned_abs() as u32);
    }
    match digits.compare(&half) {
        Ordering::Greater => below + 1,
        Ordering::Less => below,
        // Exactly halfway: the even one.
        Ordering::Equal => below + (below & 1),
    }
}
