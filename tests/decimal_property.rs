//! Randomised tests of `Decimal` against an independent reference: a schoolbook
//! big integer (`Vec<u32>` limbs) and rational rounding written from the
//! definition of each mode, not from the library's code. A deterministic
//! generator keeps every run reproducible and needs no new dependency.
//!
//! The number of cases per property is `BJ_DECIMAL_CASES` (default 20 000):
//! `BJ_DECIMAL_CASES=2000000 cargo test --release --test decimal_property`.
// The reference is arithmetic on digit limbs: single-letter names are the usual
// ones for operands and the casts are between small bounded values.
#![allow(
    clippy::many_single_char_names,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::similar_names
)]

use std::cmp::Ordering;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use blazingly_json::{Decimal, DecimalErrorKind, RoundingMode};

fn cases() -> u64 {
    std::env::var("BJ_DECIMAL_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(20_000)
}

// ---------------------------------------------------------------- generator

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

    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }

    fn u128(&mut self) -> u128 {
        (u128::from(self.next()) << 64) | u128::from(self.next())
    }

    /// A magnitude of 1..=38 random digits, biased towards the edges of the
    /// range: all nines, a power of ten, one off those, and 19-digit halves.
    fn magnitude(&mut self) -> u128 {
        let max = 10_u128.pow(38) - 1;
        match self.below(10) {
            0 => max - u128::from(self.below(4)),
            1 => 10_u128.pow(self.below(38) as u32),
            2 => (10_u128.pow(self.below(38) as u32)).saturating_sub(1),
            3 => 10_u128.pow(self.below(38) as u32) + u128::from(self.below(3)),
            4 => 0,
            5 => {
                // Close to 10^19 squared: products and quotients near the limit.
                let half = 10_u128.pow(19);
                half - u128::from(self.below(1000)) * u128::from(self.next() % 3)
            }
            _ => {
                let digits = 1 + self.below(38) as u32;
                self.u128() % 10_u128.pow(digits)
            }
        }
    }

    fn scale(&mut self) -> u32 {
        match self.below(6) {
            0 => 0,
            1 => 2,
            2 => 38,
            3 => self.below(5) as u32,
            _ => self.below(39) as u32,
        }
    }

    fn decimal(&mut self) -> Decimal {
        let mut magnitude = self.magnitude();
        if self.chance(5) {
            // Trailing zeros, which scales and normalization must treat alike.
            magnitude = magnitude / 10 * 10;
        }
        let mantissa = magnitude as i128;
        let mantissa = if self.chance(2) { -mantissa } else { mantissa };
        Decimal::new(mantissa, self.scale()).unwrap()
    }

    fn mode(&mut self) -> RoundingMode {
        ALL_MODES[self.below(7) as usize]
    }
}

const ALL_MODES: [RoundingMode; 7] = [
    RoundingMode::HalfEven,
    RoundingMode::HalfAwayFromZero,
    RoundingMode::HalfTowardZero,
    RoundingMode::AwayFromZero,
    RoundingMode::TowardZero,
    RoundingMode::Ceiling,
    RoundingMode::Floor,
];

// ---------------------------------------------------------------- reference

/// Unsigned big integer, little-endian `u32` limbs, no trailing zero limbs.
#[derive(Clone, PartialEq, Eq, Debug)]
struct Big(Vec<u32>);

impl Big {
    fn zero() -> Self {
        Big(Vec::new())
    }

    fn from_u128(mut value: u128) -> Self {
        let mut limbs = Vec::new();
        while value != 0 {
            limbs.push(value as u32);
            value >>= 32;
        }
        Big(limbs)
    }

    fn pow10(exponent: u32) -> Self {
        let mut value = Big::from_u128(1);
        for _ in 0..exponent {
            value = value.mul(&Big::from_u128(10));
        }
        value
    }

    fn is_zero(&self) -> bool {
        self.0.is_empty()
    }

    fn trim(mut self) -> Self {
        while self.0.last() == Some(&0) {
            self.0.pop();
        }
        self
    }

    fn to_u128(&self) -> Option<u128> {
        if self.0.len() > 4 {
            return None;
        }
        Some(
            self.0
                .iter()
                .rev()
                .fold(0_u128, |acc, &limb| (acc << 32) | u128::from(limb)),
        )
    }

    fn cmp(&self, other: &Self) -> Ordering {
        self.0
            .len()
            .cmp(&other.0.len())
            .then_with(|| self.0.iter().rev().cmp(other.0.iter().rev()))
    }

    fn add(&self, other: &Self) -> Self {
        let mut out = Vec::new();
        let mut carry = 0_u64;
        for index in 0..self.0.len().max(other.0.len()) {
            let sum = u64::from(*self.0.get(index).unwrap_or(&0))
                + u64::from(*other.0.get(index).unwrap_or(&0))
                + carry;
            out.push(sum as u32);
            carry = sum >> 32;
        }
        if carry != 0 {
            out.push(carry as u32);
        }
        Big(out).trim()
    }

    /// `self - other`, `self >= other`.
    fn sub(&self, other: &Self) -> Self {
        assert_ne!(self.cmp(other), Ordering::Less);
        let mut out = Vec::new();
        let mut borrow = 0_i64;
        for index in 0..self.0.len() {
            let mut diff =
                i64::from(self.0[index]) - i64::from(*other.0.get(index).unwrap_or(&0)) - borrow;
            borrow = i64::from(diff < 0);
            if diff < 0 {
                diff += 1 << 32;
            }
            out.push(diff as u32);
        }
        Big(out).trim()
    }

    fn mul(&self, other: &Self) -> Self {
        let mut out = vec![0_u32; self.0.len() + other.0.len()];
        for (i, &a) in self.0.iter().enumerate() {
            let mut carry = 0_u64;
            for (j, &b) in other.0.iter().enumerate() {
                let cell = u64::from(out[i + j]) + u64::from(a) * u64::from(b) + carry;
                out[i + j] = cell as u32;
                carry = cell >> 32;
            }
            out[i + other.0.len()] = carry as u32;
        }
        Big(out).trim()
    }

    fn bit(&self, index: usize) -> bool {
        self.0
            .get(index / 32)
            .is_some_and(|limb| limb >> (index % 32) & 1 == 1)
    }

    fn bit_len(&self) -> usize {
        self.0
            .last()
            .map_or(0, |limb| self.0.len() * 32 - limb.leading_zeros() as usize)
    }

    fn shl1_or(&self, bit: bool) -> Self {
        let mut out = Vec::with_capacity(self.0.len() + 1);
        let mut carry = u32::from(bit);
        for &limb in &self.0 {
            out.push(limb << 1 | carry);
            carry = limb >> 31;
        }
        if carry != 0 {
            out.push(carry);
        }
        Big(out)
    }

    /// Binary long division, one bit at a time.
    fn divrem(&self, divisor: &Self) -> (Self, Self) {
        assert!(!divisor.is_zero());
        let mut quotient = vec![0_u32; self.0.len()];
        let mut rem = Big::zero();
        for index in (0..self.bit_len()).rev() {
            rem = rem.shl1_or(self.bit(index));
            if rem.cmp(divisor) != Ordering::Less {
                rem = rem.sub(divisor);
                quotient[index / 32] |= 1 << (index % 32);
            }
        }
        (Big(quotient).trim(), rem)
    }

    fn to_decimal_string(&self) -> String {
        if self.is_zero() {
            return "0".to_owned();
        }
        let mut digits = Vec::new();
        let mut rest = self.clone();
        let ten = Big::from_u128(10);
        while !rest.is_zero() {
            let (quotient, rem) = rest.divrem(&ten);
            digits.push(b'0' + rem.to_u128().unwrap() as u8);
            rest = quotient;
        }
        digits.reverse();
        String::from_utf8(digits).unwrap()
    }

    fn from_digits(digits: &str) -> Self {
        let mut value = Big::zero();
        let ten = Big::from_u128(10);
        for byte in digits.bytes() {
            value = value
                .mul(&ten)
                .add(&Big::from_u128(u128::from(byte - b'0')));
        }
        value
    }

    fn digit_count(&self) -> usize {
        self.to_decimal_string().len()
    }
}

/// A signed value as sign, magnitude and scale (value = +-mag / 10^scale).
#[derive(Clone, Debug)]
struct Ref {
    negative: bool,
    mag: Big,
    scale: u32,
}

impl Ref {
    fn of(value: Decimal) -> Self {
        Ref {
            negative: value.mantissa() < 0,
            mag: Big::from_u128(value.mantissa().unsigned_abs()),
            scale: value.scale(),
        }
    }

    /// The library value this reference stands for, if it fits 38 digits and scale 38.
    fn to_decimal(&self) -> Option<Decimal> {
        if self.scale > 38 || self.mag.cmp(&Big::pow10(38)) != Ordering::Less {
            return None;
        }
        let magnitude = self.mag.to_u128()? as i128;
        Decimal::new(
            if self.negative { -magnitude } else { magnitude },
            self.scale,
        )
    }

    /// The magnitude scaled to a larger scale.
    fn at_scale(&self, scale: u32) -> Big {
        self.mag.mul(&Big::pow10(scale - self.scale))
    }
}

fn signed_add(a: &Ref, b: &Ref) -> Ref {
    let scale = a.scale.max(b.scale);
    let (x, y) = (a.at_scale(scale), b.at_scale(scale));
    let (negative, mag) = if a.negative == b.negative {
        (a.negative, x.add(&y))
    } else if x.cmp(&y) != Ordering::Less {
        (a.negative, x.sub(&y))
    } else {
        (b.negative, y.sub(&x))
    };
    Ref {
        negative: negative && !mag.is_zero(),
        mag,
        scale,
    }
}

fn negated(value: &Ref) -> Ref {
    Ref {
        negative: !value.negative && !value.mag.is_zero(),
        ..value.clone()
    }
}

/// `num / den` rounded to an integer magnitude with `mode`, from the
/// floor and ceiling of the signed rational, not from the library's rules.
fn round_ratio(negative: bool, num: &Big, den: &Big, mode: RoundingMode) -> Big {
    let (quotient, rem) = num.divrem(den);
    if rem.is_zero() {
        return quotient;
    }
    let one = Big::from_u128(1);
    let up = quotient.add(&one); // the neighbour farther from zero
    let twice = rem.add(&rem);
    let half = twice.cmp(den);
    let pick_up = match mode {
        RoundingMode::AwayFromZero => true,
        RoundingMode::TowardZero => false,
        // The signed ceiling is the larger neighbour: farther from zero when positive.
        RoundingMode::Ceiling => !negative,
        RoundingMode::Floor => negative,
        RoundingMode::HalfAwayFromZero => half != Ordering::Less,
        RoundingMode::HalfTowardZero => half == Ordering::Greater,
        RoundingMode::HalfEven => match half {
            Ordering::Less => false,
            Ordering::Greater => true,
            Ordering::Equal => quotient.0.first().is_some_and(|limb| limb & 1 == 1),
        },
        _ => unreachable!("a mode this test does not know"),
    };
    if pick_up {
        up
    } else {
        quotient
    }
}

/// `value` at `scale`, rounded: the reference for `round_dp` (never pads) and `rescale`.
fn ref_rescale(value: &Ref, scale: u32, mode: RoundingMode) -> Ref {
    let mag = if scale >= value.scale {
        value.at_scale(scale)
    } else {
        round_ratio(
            value.negative,
            &value.mag,
            &Big::pow10(value.scale - scale),
            mode,
        )
    };
    Ref {
        negative: value.negative && !mag.is_zero(),
        mag,
        scale,
    }
}

fn same(actual: Option<Decimal>, expected: &Ref) -> bool {
    match (actual, expected.to_decimal()) {
        (Some(a), Some(e)) => a.is_identical(e),
        (None, None) => true,
        _ => false,
    }
}

fn describe(value: Decimal) -> String {
    format!(
        "{value} (mantissa {}, scale {})",
        value.mantissa(),
        value.scale()
    )
}

fn hash_of(value: Decimal) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

// ---------------------------------------------------------------- the reference itself

#[test]
fn reference_big_integer_is_sound() {
    let mut rng = Rng(7);
    for _ in 0..2_000 {
        let a = rng.u128() >> (1 + rng.below(127));
        let b = (rng.u128() >> (1 + rng.below(127))).max(1);
        let (big_a, big_b) = (Big::from_u128(a), Big::from_u128(b));
        assert_eq!(big_a.add(&big_b).to_u128(), Some(a + b));
        let (q, r) = big_a.divrem(&big_b);
        assert_eq!(q.to_u128(), Some(a / b));
        assert_eq!(r.to_u128(), Some(a % b));
        assert_eq!(Big::from_digits(&a.to_string()), big_a);
        assert_eq!(big_a.to_decimal_string(), a.to_string());
        let (hi, lo) = (a.max(b), a.min(b));
        assert_eq!(
            Big::from_u128(hi).sub(&Big::from_u128(lo)).to_u128(),
            Some(hi - lo)
        );
        assert_eq!(big_a.cmp(&big_b), a.cmp(&b));
        // (a >> 64) * (b >> 64) fits a u128.
        let (a64, b64) = (a >> 64, b >> 64);
        assert_eq!(
            Big::from_u128(a64).mul(&Big::from_u128(b64)).to_u128(),
            Some(a64 * b64)
        );
    }
    assert_eq!(Big::pow10(38).to_u128(), Some(10_u128.pow(38)));
    assert_eq!(Big::pow10(40).digit_count(), 41);
    // (10^38)^2 = 10^76.
    assert_eq!(Big::pow10(38).mul(&Big::pow10(38)), Big::pow10(76));
}

// ---------------------------------------------------------------- properties

#[test]
fn text_round_trip_is_identical() {
    let mut rng = Rng(11);
    for _ in 0..cases() {
        let value = rng.decimal();
        let text = value.to_string();
        let parsed: Decimal = text.parse().unwrap();
        assert!(parsed.is_identical(value), "{}", describe(value));
        assert_eq!(&*value.to_text(), text);
        // The reference prints the same digits.
        let reference = Ref::of(value);
        let mut digits = reference.mag.to_decimal_string();
        if reference.scale > 0 {
            while digits.len() <= reference.scale as usize {
                digits.insert(0, '0');
            }
            digits.insert(digits.len() - reference.scale as usize, '.');
        }
        if reference.negative {
            digits.insert(0, '-');
        }
        assert_eq!(text, digits);
        // Display with a precision of the scale is the same text.
        assert_eq!(format!("{:.*}", value.scale() as usize, value), text);
    }
}

#[test]
fn display_precision_matches_the_reference() {
    let mut rng = Rng(12);
    for _ in 0..cases() / 4 {
        let value = rng.decimal();
        let precision = rng.below(42) as u32;
        let shown = format!("{value:.*}", precision as usize);
        let expected = if precision < value.scale() {
            // Rounded half to even: never carries past 38 digits.
            ref_rescale(&Ref::of(value), precision, RoundingMode::HalfEven)
                .to_decimal()
                .unwrap()
                .to_string()
        } else {
            // Padded with zeros, whatever the length.
            let mut text = value.to_string();
            if value.scale() == 0 && precision > 0 {
                text.push('.');
            }
            text.push_str(&"0".repeat((precision - value.scale()) as usize));
            text
        };
        assert_eq!(shown, expected, "{} .{precision}", describe(value));
    }
}
#[test]
fn parse_of_random_text_agrees_with_the_reference() {
    let mut rng = Rng(13);
    for _ in 0..cases() {
        // Digits, an optional fraction and an optional exponent, some of them huge.
        let negative = rng.chance(2);
        let int_len = 1 + rng.below(40) as usize;
        let mut integer = String::new();
        for index in 0..int_len {
            let low = u64::from(index == 0 && int_len > 1);
            integer.push(char::from(b'0' + (low + rng.below(10 - low)) as u8));
        }
        if rng.chance(8) {
            integer = "0".to_owned();
        }
        let fraction_len = if rng.chance(3) {
            0
        } else {
            rng.below(45) as usize
        };
        let fraction: String = (0..fraction_len)
            .map(|_| char::from(b'0' + rng.below(10) as u8))
            .collect();
        let exponent: Option<String> = match rng.below(6) {
            0 | 1 => None,
            2 => Some(format!("{}", rng.below(60))),
            3 => Some(format!("-{}", rng.below(60))),
            4 => Some(format!("+{}", rng.below(60))),
            _ => Some(format!(
                "{}{}",
                if rng.chance(2) { "-" } else { "" },
                "9".repeat(1 + rng.below(30) as usize)
            )),
        };
        let mut text = String::new();
        if negative {
            text.push('-');
        }
        text.push_str(&integer);
        if fraction_len > 0 {
            text.push('.');
            text.push_str(&fraction);
        }
        if let Some(exponent) = &exponent {
            text.push(if rng.chance(2) { 'e' } else { 'E' });
            text.push_str(exponent);
        }
        let result = text.parse::<Decimal>();

        // Reference: mantissa digits and scale = fraction digits - exponent.
        let mantissa = Big::from_digits(&format!("{integer}{fraction}"));
        let exp = exponent.as_deref().map_or(0_i128, |digits| {
            // Exponents above 30 digits do not occur; saturate like the library would.
            digits
                .trim_start_matches('+')
                .parse::<i128>()
                .unwrap_or(i128::MAX)
        });
        let scale = fraction_len as i128 - exp;
        let expected: Option<Ref> = if scale < 0 {
            if mantissa.is_zero() {
                Some(Ref {
                    negative: false,
                    mag: Big::zero(),
                    scale: 0,
                })
            } else if -scale > 76 {
                None
            } else {
                let mag = mantissa.mul(&Big::pow10((-scale) as u32));
                Some(Ref {
                    negative: negative && !mag.is_zero(),
                    mag,
                    scale: 0,
                })
            }
        } else if scale > 38 {
            None
        } else {
            Some(Ref {
                negative: negative && !mantissa.is_zero(),
                mag: mantissa,
                scale: scale as u32,
            })
        };
        match (result, expected) {
            (Ok(value), Some(expected)) => {
                assert!(
                    same(Some(value), &expected),
                    "{text}: got {}",
                    describe(value)
                );
            }
            (Err(error), expected) => {
                assert_eq!(error.kind(), DecimalErrorKind::OutOfRange, "{text}");
                assert!(
                    expected.is_none_or(|reference| reference.to_decimal().is_none()),
                    "{text} should have parsed"
                );
            }
            (Ok(value), None) => panic!("{text} should be out of range, got {}", describe(value)),
        }
    }
}

#[test]
fn add_and_sub_match_the_reference() {
    let mut rng = Rng(21);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(), rng.decimal());
        let (ra, rb) = (Ref::of(a), Ref::of(b));
        assert!(
            same(a.checked_add(b), &signed_add(&ra, &rb)),
            "{} + {} = {:?}",
            describe(a),
            describe(b),
            a.checked_add(b)
        );
        assert!(
            same(a.checked_sub(b), &signed_add(&ra, &negated(&rb))),
            "{} - {}",
            describe(a),
            describe(b)
        );
        // Commutativity and the inverse.
        assert_eq!(a.checked_add(b), b.checked_add(a));
        if let Some(sum) = a.checked_add(b) {
            if let Some(back) = sum.checked_sub(b) {
                assert_eq!(back, a);
            }
        }
    }
}

#[test]
fn mul_matches_the_reference() {
    let mut rng = Rng(22);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(), rng.decimal());
        let (ra, rb) = (Ref::of(a), Ref::of(b));
        let exact = Ref {
            negative: ra.negative != rb.negative && !ra.mag.mul(&rb.mag).is_zero(),
            mag: ra.mag.mul(&rb.mag),
            scale: ra.scale + rb.scale,
        };
        assert!(
            same(a.checked_mul(b), &exact),
            "{} * {}",
            describe(a),
            describe(b)
        );
        assert_eq!(a.checked_mul(b), b.checked_mul(a));
    }
}

#[test]
fn mul_round_matches_the_reference() {
    let mut rng = Rng(23);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(), rng.decimal());
        let (scale, mode) = (rng.scale(), rng.mode());
        let (ra, rb) = (Ref::of(a), Ref::of(b));
        let product = Ref {
            negative: ra.negative != rb.negative,
            mag: ra.mag.mul(&rb.mag),
            scale: ra.scale + rb.scale,
        };
        let expected = ref_rescale(&product, scale, mode);
        assert!(
            same(a.checked_mul_round(b, scale, mode), &expected),
            "{} * {} to {scale} {mode:?}: {:?}",
            describe(a),
            describe(b),
            a.checked_mul_round(b, scale, mode)
        );
    }
}
#[test]
fn div_round_matches_the_reference() {
    let mut rng = Rng(24);
    let mut done = 0;
    while done < cases() {
        let (a, b) = (rng.decimal(), rng.decimal());
        if b.is_zero() {
            assert_eq!(a.checked_div_round(b, 2, RoundingMode::HalfEven), None);
            continue;
        }
        done += 1;
        let (scale, mode) = (rng.scale(), rng.mode());
        let (ra, rb) = (Ref::of(a), Ref::of(b));
        // a/b at `scale` = round(ma * 10^(sb + scale) / (mb * 10^sa)).
        let num = ra.mag.mul(&Big::pow10(rb.scale + scale));
        let den = rb.mag.mul(&Big::pow10(ra.scale));
        let negative = ra.negative != rb.negative;
        let mag = round_ratio(negative, &num, &den, mode);
        let expected = Ref {
            negative: negative && !mag.is_zero(),
            mag,
            scale,
        };
        assert!(
            same(a.checked_div_round(b, scale, mode), &expected),
            "{} / {} to {scale} {mode:?}: {:?}",
            describe(a),
            describe(b),
            a.checked_div_round(b, scale, mode)
        );
    }
}

#[test]
fn division_error_bound_per_mode() {
    // |a - q*b| < b * 10^-scale for the directed modes and <= half of it for the
    // nearest modes, checked in the reference.
    let mut rng = Rng(25);
    let mut done = 0;
    while done < cases() / 2 {
        let (a, b) = (rng.decimal(), rng.decimal());
        if b.is_zero() {
            continue;
        }
        let (scale, mode) = (rng.scale(), rng.mode());
        let Some(q) = a.checked_div_round(b, scale, mode) else {
            continue;
        };
        done += 1;
        let (ra, rb, rq) = (Ref::of(a), Ref::of(b), Ref::of(q));
        // a - q*b at the common scale sa.max(sq + sb), as a magnitude.
        let qb = Ref {
            negative: rq.negative != rb.negative,
            mag: rq.mag.mul(&rb.mag),
            scale: rq.scale + rb.scale,
        };
        let diff = signed_add(&ra, &negated(&qb));
        // bound = b * 10^-scale at scale rb.scale + scale.
        let bound = Ref {
            negative: false,
            mag: rb.mag.clone(),
            scale: rb.scale + scale,
        };
        let common = diff.scale.max(bound.scale);
        let (d, bd) = (diff.at_scale(common), bound.at_scale(common));
        let nearest = matches!(
            mode,
            RoundingMode::HalfEven | RoundingMode::HalfAwayFromZero | RoundingMode::HalfTowardZero
        );
        if nearest {
            assert!(
                d.add(&d).cmp(&bd) != Ordering::Greater,
                "{} / {} {mode:?}",
                describe(a),
                describe(b)
            );
        } else {
            assert!(
                d.cmp(&bd) == Ordering::Less,
                "{} / {} {mode:?}",
                describe(a),
                describe(b)
            );
        }
    }
}

#[test]
fn round_dp_rescale_and_minor_units_match_the_reference() {
    let mut rng = Rng(26);
    for _ in 0..cases() {
        let value = rng.decimal();
        let (scale, mode) = (rng.scale(), rng.mode());
        let reference = Ref::of(value);
        let expected_round = if scale >= value.scale() {
            reference.clone()
        } else {
            ref_rescale(&reference, scale, mode)
        };
        let got = value.round_dp(scale, mode);
        assert!(
            same(Some(got), &expected_round),
            "round_dp {} {scale} {mode:?}",
            describe(value)
        );
        // Idempotent.
        assert!(got.round_dp(scale, mode).is_identical(got));
        // rescale: exactly `scale` digits, or None on overflow.
        let expected = ref_rescale(&reference, scale, mode);
        let rescaled = value.rescale(scale, mode);
        assert!(
            same(rescaled, &expected),
            "rescale {} {scale} {mode:?}",
            describe(value)
        );
        if let Some(rescaled) = rescaled {
            assert_eq!(rescaled.scale(), scale);
            assert_eq!(rescaled.rescale(scale, mode), Some(rescaled));
        }
        // rescale_exact: Some iff no non-zero digit is dropped and it fits.
        let exact = value.rescale_exact(scale);
        let lossless = ref_rescale(&reference, scale, RoundingMode::TowardZero);
        let back = Ref {
            negative: lossless.negative,
            mag: lossless.mag.clone(),
            scale,
        };
        let drops_digits = scale < value.scale()
            && back.at_scale(value.scale()).cmp(&reference.mag) != Ordering::Equal;
        if drops_digits {
            assert_eq!(exact, None, "rescale_exact {} {scale}", describe(value));
        } else {
            assert!(
                same(exact, &lossless),
                "rescale_exact {} {scale}",
                describe(value)
            );
        }
        // to_minor_units: rescale, then an i64.
        let minor = value.to_minor_units(scale, mode);
        let expected_minor = expected
            .to_decimal()
            .and_then(|decimal| i64::try_from(decimal.mantissa()).ok());
        assert_eq!(
            minor,
            expected_minor,
            "minor {} {scale} {mode:?}",
            describe(value)
        );
    }
}

#[test]
fn ordering_and_equality_match_the_reference() {
    let mut rng = Rng(27);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(), rng.decimal());
        // Make equal values at different scales common.
        let b = if rng.chance(4) {
            a.rescale(rng.scale(), RoundingMode::TowardZero)
                .filter(|padded| *padded == a)
                .unwrap_or(b)
        } else {
            b
        };
        let (ra, rb) = (Ref::of(a), Ref::of(b));
        let scale = ra.scale.max(rb.scale);
        let (x, y) = (ra.at_scale(scale), rb.at_scale(scale));
        let signed = |negative: bool, mag: &Big| {
            if mag.is_zero() {
                0
            } else if negative {
                -1
            } else {
                1
            }
        };
        let (sa, sb) = (signed(ra.negative, &ra.mag), signed(rb.negative, &rb.mag));
        let expected = match sa.cmp(&sb) {
            Ordering::Equal => match sa {
                0 => Ordering::Equal,
                1 => x.cmp(&y),
                _ => y.cmp(&x),
            },
            other => other,
        };
        assert_eq!(a.cmp(&b), expected, "{} vs {}", describe(a), describe(b));
        assert_eq!(b.cmp(&a), expected.reverse());
        assert_eq!(a == b, expected == Ordering::Equal);
        assert_eq!(a.partial_cmp(&b), Some(expected));
        if a == b {
            assert_eq!(hash_of(a), hash_of(b), "{} vs {}", describe(a), describe(b));
        }
        assert_eq!(hash_of(a), hash_of(a.normalize()));
        assert_eq!(a, a.normalize());
        assert!(a.abs() >= Decimal::ZERO);
    }
}

#[test]
fn sum_matches_the_reference_in_any_order() {
    let mut rng = Rng(28);
    for _ in 0..cases() / 4 {
        let count = rng.below(14) as usize;
        let mut items: Vec<Decimal> = (0..count).map(|_| rng.decimal()).collect();
        if count > 1 && rng.chance(3) {
            // Pairs that cancel at extreme magnitudes.
            let extreme = if rng.chance(2) {
                Decimal::MAX
            } else {
                Decimal::MIN
            };
            items[0] = extreme;
            items[1] = -extreme;
        }
        let mut total = Ref {
            negative: false,
            mag: Big::zero(),
            scale: 0,
        };
        for item in &items {
            total = signed_add(&total, &Ref::of(*item));
        }
        let expected = total.to_decimal();
        let got = Decimal::checked_sum(items.iter().copied());
        assert_eq!(got.is_some(), expected.is_some(), "{items:?}");
        if let (Some(got), Some(expected)) = (got, expected) {
            assert!(
                got.is_identical(expected),
                "{items:?}: {} vs {}",
                describe(got),
                describe(expected)
            );
        }
        // Order independence: reversed and rotated.
        let mut reversed = items.clone();
        reversed.reverse();
        assert_eq!(Decimal::checked_sum(reversed.iter().copied()), got);
        if !items.is_empty() {
            let mut rotated = items.clone();
            rotated.rotate_left(rng.below(items.len() as u64) as usize);
            assert_eq!(Decimal::checked_sum(rotated.iter().copied()), got);
        }
    }
}

#[test]
fn rounding_invariants() {
    let mut rng = Rng(29);
    for _ in 0..cases() {
        let value = rng.decimal();
        let scale = rng.below(value.scale().max(1).into()) as u32;
        // Floor <= value <= Ceiling, with at most one unit between them.
        let floor = value.round_dp(scale, RoundingMode::Floor);
        let ceil = value.round_dp(scale, RoundingMode::Ceiling);
        assert!(floor <= value && value <= ceil, "{}", describe(value));
        // Directed modes bracket the nearest ones.
        for mode in [
            RoundingMode::HalfEven,
            RoundingMode::HalfAwayFromZero,
            RoundingMode::HalfTowardZero,
        ] {
            let nearest = value.round_dp(scale, mode);
            assert!(floor <= nearest && nearest <= ceil);
        }
        // TowardZero never increases the magnitude and AwayFromZero never decreases it.
        assert!(value.round_dp(scale, RoundingMode::TowardZero).abs() <= value.abs());
        assert!(value.round_dp(scale, RoundingMode::AwayFromZero).abs() >= value.abs());
        // Negation commutes with the symmetric modes, and swaps Floor and Ceiling.
        for mode in [
            RoundingMode::HalfEven,
            RoundingMode::HalfAwayFromZero,
            RoundingMode::HalfTowardZero,
            RoundingMode::AwayFromZero,
            RoundingMode::TowardZero,
        ] {
            assert_eq!((-value).round_dp(scale, mode), -value.round_dp(scale, mode));
        }
        assert_eq!(
            (-value).round_dp(scale, RoundingMode::Floor),
            -value.round_dp(scale, RoundingMode::Ceiling)
        );
    }
}

#[test]
fn f64_conversions_round_trip() {
    let mut rng = Rng(30);
    for _ in 0..cases() {
        // Every f64 in range survives f64 -> Decimal -> f64.
        let bits = rng.next();
        let value = f64::from_bits(bits);
        if let Some(decimal) = Decimal::from_f64_lossy(value) {
            assert_eq!(
                decimal.to_f64_lossy().to_bits(),
                if value == 0.0 { 0 } else { value.to_bits() },
                "{value:e}"
            );
            assert!(decimal.is_identical(decimal.normalize()));
        }
        // Moderate magnitudes are in range, so most of these convert.
        let moderate = (rng.u128() as f64) / 1e20 * if rng.chance(2) { -1.0 } else { 1.0 };
        if let Some(decimal) = Decimal::from_f64_lossy(moderate) {
            assert_eq!(decimal.to_f64_lossy(), moderate);
        }
        // Decimal -> f64 is the correctly rounded value of the text.
        let decimal = rng.decimal();
        assert_eq!(
            decimal.to_f64_lossy().to_bits(),
            decimal.to_string().parse::<f64>().unwrap().to_bits(),
            "{}",
            describe(decimal)
        );
    }
}

#[test]
fn integer_conversions_round_trip() {
    let mut rng = Rng(31);
    for _ in 0..cases() {
        let value = rng.next() as i64;
        assert_eq!(i64::try_from(Decimal::from(value)), Ok(value));
        let unsigned = rng.next();
        assert_eq!(u64::try_from(Decimal::from(unsigned)), Ok(unsigned));
        let units = rng.next() as i64;
        let scale = rng.below(39) as u32;
        if let Some(decimal) = Decimal::from_minor_units(units, scale) {
            assert_eq!(
                decimal.to_minor_units(scale, RoundingMode::HalfEven),
                Some(units)
            );
            assert_eq!(decimal.mantissa(), i128::from(units));
        }
        let wide = rng.decimal();
        let as_int = i128::try_from(wide);
        assert_eq!(as_int.is_ok(), wide.rescale_exact(0).is_some());
        if let Ok(whole) = as_int {
            assert_eq!(Decimal::try_from(whole).unwrap(), wide);
        }
    }
}
