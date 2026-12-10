//! `blazingly_json::Decimal` against `bigdecimal` (the whole 38-digit range) and
//! `rust_decimal` (the range where it stays exact: at most 28 digits, and
//! operand sizes chosen so that no result needs rounding by rust_decimal's own
//! rules). Every property prints the number of cases it ran
//! (`cargo test --release -- --nocapture`); `BJ_DIFF_CASES` sets that number.
// Test code: the generators narrow bounded random values.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]

use std::cmp::Ordering;
use std::str::FromStr;

use bigdecimal::{BigDecimal, RoundingMode as BdMode};
use blazingly_json::{Decimal, DecimalErrorKind, RoundingMode};
use num_bigint::BigInt;
use num_traits::{Signed, Zero};
use rust_decimal::{Decimal as RustDecimal, RoundingStrategy};

fn cases() -> u64 {
    std::env::var("BJ_DIFF_CASES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(100_000)
}

fn report(name: &str, count: u64) {
    eprintln!("decimal-diff {name}: {count} cases");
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

    /// A magnitude of at most `max_digits` digits, biased to the edges of the range.
    fn magnitude(&mut self, max_digits: u32) -> u128 {
        let limit = 10_u128.pow(max_digits);
        match self.below(9) {
            0 => limit - 1 - u128::from(self.below(3)),
            1 => 10_u128.pow(self.below(u64::from(max_digits)) as u32),
            2 => 10_u128.pow(self.below(u64::from(max_digits)) as u32) - 1,
            3 => 0,
            4 => u128::from(self.below(20)),
            _ => {
                let digits = 1 + self.below(u64::from(max_digits)) as u32;
                self.u128() % 10_u128.pow(digits)
            }
        }
    }

    fn scale(&mut self, max_scale: u32) -> u32 {
        match self.below(5) {
            0 => 0,
            1 => 2.min(max_scale),
            2 => max_scale,
            _ => self.below(u64::from(max_scale) + 1) as u32,
        }
    }

    fn decimal(&mut self, max_digits: u32, max_scale: u32) -> Decimal {
        let mut magnitude = self.magnitude(max_digits);
        if self.chance(5) {
            magnitude = magnitude / 10 * 10;
        }
        let mantissa = magnitude as i128;
        let mantissa = if self.chance(2) { -mantissa } else { mantissa };
        Decimal::new(mantissa, self.scale(max_scale)).unwrap()
    }

    fn mode(&mut self) -> RoundingMode {
        MODES[self.below(7) as usize]
    }
}

const MODES: [RoundingMode; 7] = [
    RoundingMode::HalfEven,
    RoundingMode::HalfAwayFromZero,
    RoundingMode::HalfTowardZero,
    RoundingMode::AwayFromZero,
    RoundingMode::TowardZero,
    RoundingMode::Ceiling,
    RoundingMode::Floor,
];

// ---------------------------------------------------------------- bridges

fn to_bd(value: Decimal) -> BigDecimal {
    BigDecimal::new(BigInt::from(value.mantissa()), i64::from(value.scale()))
}

fn to_rd(value: Decimal) -> RustDecimal {
    RustDecimal::try_from_i128_with_scale(value.mantissa(), value.scale())
        .unwrap_or_else(|error| panic!("{value}: {error}"))
}

fn bd_mode(mode: RoundingMode) -> BdMode {
    match mode {
        RoundingMode::HalfEven => BdMode::HalfEven,
        RoundingMode::HalfAwayFromZero => BdMode::HalfUp,
        RoundingMode::HalfTowardZero => BdMode::HalfDown,
        RoundingMode::AwayFromZero => BdMode::Up,
        RoundingMode::TowardZero => BdMode::Down,
        RoundingMode::Ceiling => BdMode::Ceiling,
        RoundingMode::Floor => BdMode::Floor,
        _ => unreachable!(),
    }
}

fn rd_mode(mode: RoundingMode) -> RoundingStrategy {
    match mode {
        RoundingMode::HalfEven => RoundingStrategy::MidpointNearestEven,
        RoundingMode::HalfAwayFromZero => RoundingStrategy::MidpointAwayFromZero,
        RoundingMode::HalfTowardZero => RoundingStrategy::MidpointTowardZero,
        RoundingMode::AwayFromZero => RoundingStrategy::AwayFromZero,
        RoundingMode::TowardZero => RoundingStrategy::ToZero,
        RoundingMode::Ceiling => RoundingStrategy::ToPositiveInfinity,
        RoundingMode::Floor => RoundingStrategy::ToNegativeInfinity,
        _ => unreachable!(),
    }
}

/// What `bigdecimal` holds, as a `Decimal` of the same value and scale, if it
/// fits 38 digits and scale 0..=38 (a negative scale is not representable).
fn from_bd(value: &BigDecimal) -> Option<Decimal> {
    let (mantissa, scale) = value.as_bigint_and_exponent();
    if !(0..=38).contains(&scale) {
        return None;
    }
    let mantissa = i128::try_from(&mantissa).ok()?;
    Decimal::new(mantissa, scale as u32)
}

/// Both are the same digits and scale, or both are absent.
fn identical(ours: Option<Decimal>, theirs: Option<Decimal>) -> bool {
    match (ours, theirs) {
        (Some(a), Some(b)) => a.is_identical(b),
        (None, None) => true,
        _ => false,
    }
}

fn describe(value: Decimal) -> String {
    format!("{value} ({}e-{})", value.mantissa(), value.scale())
}

fn rd_parts(value: RustDecimal) -> (i128, u32) {
    (value.mantissa(), value.scale())
}

fn our_parts(value: Decimal) -> (i128, u32) {
    (value.mantissa(), value.scale())
}

// ---------------------------------------------------------------- parsing

/// A random valid JSON number: plain or with an exponent, up to 45 digits,
/// and sometimes an exponent far beyond anything representable.
fn random_json_number(rng: &mut Rng) -> String {
    let mut text = String::new();
    if rng.chance(2) {
        text.push('-');
    }
    let int_len = 1 + rng.below(40) as usize;
    if rng.chance(8) {
        text.push('0');
    } else {
        for index in 0..int_len {
            let low = u64::from(index == 0);
            text.push(char::from(b'0' + (low + rng.below(10 - low)) as u8));
        }
    }
    if !rng.chance(3) {
        text.push('.');
        for _ in 0..1 + rng.below(44) {
            text.push(char::from(b'0' + rng.below(10) as u8));
        }
    }
    match rng.below(6) {
        0 | 1 => {}
        2 => text.push_str(&format!("e{}", rng.below(60))),
        3 => text.push_str(&format!("E-{}", rng.below(60))),
        4 => text.push_str(&format!("e+{}", rng.below(60))),
        _ => text.push_str(&format!(
            "e{}{}",
            if rng.chance(2) { "-" } else { "" },
            "9".repeat(1 + rng.below(17) as usize)
        )),
    }
    text
}

#[test]
fn parse_matches_bigdecimal() {
    let mut rng = Rng(1);
    let (mut accepted, mut rejected) = (0_u64, 0_u64);
    for _ in 0..cases() {
        let text = random_json_number(&mut rng);
        let theirs = BigDecimal::from_str(&text).unwrap();
        let (mantissa, scale) = theirs.as_bigint_and_exponent();
        // The value of the text in digits and a scale >= 0: a negative scale is applied
        // to the digits, as the JSON number grammar's exponent does.
        let expected = if scale < 0 {
            if mantissa.is_zero() {
                Some(Decimal::ZERO)
            } else if scale < -100 {
                // Far more than 38 digits; bigdecimal would build them.
                None
            } else {
                from_bd(&theirs.with_scale(0))
            }
        } else {
            from_bd(&theirs)
        };
        match (text.parse::<Decimal>(), expected) {
            (Ok(ours), Some(expected)) => {
                accepted += 1;
                assert_eq!(ours, expected, "{text}");
                assert_eq!(to_bd(ours), theirs, "{text}");
                if !text.contains(['e', 'E']) {
                    assert!(ours.is_identical(expected), "{text}: scale as written");
                    // The text prints back as written (a negative zero loses its sign).
                    let written = if ours.is_zero() {
                        text.trim_start_matches('-')
                    } else {
                        &text
                    };
                    assert_eq!(ours.to_string(), written);
                }
            }
            (Err(error), None) => {
                rejected += 1;
                assert_eq!(error.kind(), DecimalErrorKind::OutOfRange, "{text}");
            }
            (ours, expected) => panic!("{text}: ours {ours:?}, bigdecimal says {expected:?}"),
        }
    }
    assert!(accepted > cases() / 10 && rejected > cases() / 10);
    report("parse vs bigdecimal", cases());
}

#[test]
fn parse_matches_rust_decimal_in_its_range() {
    let mut rng = Rng(2);
    let mut compared = 0_u64;
    for _ in 0..cases() {
        let digits = 1 + rng.below(28) as u32;
        let scale = rng.below(u64::from(digits) + 1) as u32;
        let mut magnitude = rng.u128() % 10_u128.pow(digits);
        if rng.chance(4) {
            magnitude = magnitude / 10 * 10;
        }
        let mantissa = magnitude as i128;
        let ours = Decimal::new(if rng.chance(2) { -mantissa } else { mantissa }, scale).unwrap();
        let text = ours.to_string();
        let theirs = RustDecimal::from_str_exact(&text).unwrap();
        assert_eq!(rd_parts(theirs), our_parts(text.parse().unwrap()), "{text}");
        // Exponent forms: the same value, whatever scale the other library picks.
        let scientific = format!("{}e{}", ours.mantissa(), -i64::from(ours.scale()));
        let parsed: Decimal = scientific.parse().unwrap();
        let theirs = RustDecimal::from_scientific(&scientific).unwrap();
        assert_eq!(to_rd(parsed), theirs, "{scientific}");
        assert_eq!(parsed, ours);
        compared += 1;
    }
    report("parse vs rust_decimal", compared);
}

#[test]
fn syntax_matches_serde_json() {
    // Mutations of valid numbers: ours is a syntax error exactly when serde_json
    // says the text is not a JSON number (an overflowing exponent is a range
    // error there and is skipped).
    let mut rng = Rng(3);
    let alphabet = b"0123456789+-.eE_x";
    let mut compared = 0_u64;
    for _ in 0..cases() {
        let mut bytes = random_json_number(&mut rng).into_bytes();
        for _ in 0..1 + rng.below(3) {
            let at = rng.below(bytes.len() as u64 + 1) as usize;
            match rng.below(3) {
                0 if at < bytes.len() => {
                    bytes.remove(at);
                }
                1 => bytes.insert(at, alphabet[rng.below(alphabet.len() as u64) as usize]),
                _ if at < bytes.len() => {
                    bytes[at] = alphabet[rng.below(alphabet.len() as u64) as usize]
                }
                _ => {}
            }
        }
        let text = String::from_utf8(bytes).unwrap();
        let ours = text.parse::<Decimal>().err().map(|error| error.kind());
        match serde_json::from_str::<serde_json::Value>(&text) {
            Ok(value) if value.is_number() => {
                compared += 1;
                assert_ne!(
                    ours,
                    Some(DecimalErrorKind::Syntax),
                    "{text:?} is a JSON number"
                );
            }
            Err(error) if error.to_string().contains("number out of range") => {}
            _ => {
                compared += 1;
                assert_eq!(
                    ours,
                    Some(DecimalErrorKind::Syntax),
                    "{text:?} is not a JSON number"
                );
            }
        }
    }
    report("syntax vs serde_json", compared);
}

// ---------------------------------------------------------------- formatting

#[test]
fn format_matches_rust_decimal_and_bigdecimal() {
    let mut rng = Rng(4);
    for _ in 0..cases() {
        let value = rng.decimal(28, 28);
        assert_eq!(
            value.to_string(),
            to_rd(value).to_string(),
            "{}",
            describe(value)
        );
        // bigdecimal switches to an exponent for some values, so compare through its digits.
        let wide = rng.decimal(38, 38);
        let text = wide.to_string();
        assert_eq!(wide.to_text().as_str(), text);
        assert_eq!(BigDecimal::from_str(&text).unwrap(), to_bd(wide), "{text}");
    }
    report("format vs rust_decimal, bigdecimal", 2 * cases());
}

#[test]
fn display_precision_matches_rust_decimal() {
    // Precision pads with zeros or rounds half to even.
    let mut rng = Rng(5);
    for _ in 0..cases() {
        let value = rng.decimal(12, 12);
        let precision = rng.below(16) as usize;
        let ours = format!("{value:.precision$}");
        // rust_decimal's own Display truncates below the scale; its round_dp is half even.
        let theirs = if precision < value.scale() as usize {
            to_rd(value)
                .round_dp_with_strategy(precision as u32, RoundingStrategy::MidpointNearestEven)
                .to_string()
        } else {
            format!("{:.precision$}", to_rd(value))
        };
        // A negative value that rounds to zero prints "-0.00" in rust_decimal and
        // "0.00" here: there is no negative zero.
        let theirs =
            if theirs.starts_with('-') && theirs.chars().all(|c| matches!(c, '-' | '0' | '.')) {
                theirs.trim_start_matches('-').to_owned()
            } else {
                theirs
            };
        assert_eq!(ours, theirs, "{} .{precision}", describe(value));
    }
    report("display precision vs rust_decimal", cases());
}

// ---------------------------------------------------------------- arithmetic

#[test]
fn add_sub_match_bigdecimal_over_the_whole_range() {
    let mut rng = Rng(6);
    let (mut some, mut none) = (0_u64, 0_u64);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(38, 38), rng.decimal(38, 38));
        // bigdecimal returns the other operand unchanged when one is zero, without
        // aligning the scale; the scale rule is checked against the reference in the
        // library's own property tests.
        if a.is_zero() || b.is_zero() {
            continue;
        }
        for (ours, theirs) in [
            (a.checked_add(b), to_bd(a) + to_bd(b)),
            (a.checked_sub(b), to_bd(a) - to_bd(b)),
        ] {
            assert!(
                identical(ours, from_bd(&theirs)),
                "{} , {}: ours {ours:?}, bigdecimal {theirs}",
                describe(a),
                describe(b)
            );
            if ours.is_some() {
                some += 1;
            } else {
                none += 1;
            }
        }
    }
    assert!(some > cases() / 4 && none > cases() / 20, "{some} {none}");
    report("add/sub vs bigdecimal", 2 * cases());
}

#[test]
fn add_sub_mul_match_rust_decimal_in_its_range() {
    let mut rng = Rng(7);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(13, 14), rng.decimal(13, 14));
        let (ra, rb) = (to_rd(a), to_rd(b));
        assert_eq!(ra.cmp(&rb), a.cmp(&b));
        assert_eq!(ra == rb, a == b);
        // rust_decimal gives a zero result scale 0 and returns the other operand of a
        // zero unchanged; the scale of those is covered by the library's own tests.
        if a.is_zero() || b.is_zero() {
            assert_eq!(
                to_rd(a.checked_add(b).unwrap()),
                ra.checked_add(rb).unwrap()
            );
            assert_eq!(
                to_rd(a.checked_mul(b).unwrap()),
                ra.checked_mul(rb).unwrap()
            );
            continue;
        }
        let add = a.checked_add(b).unwrap();
        assert_eq!(
            rd_parts(ra.checked_add(rb).unwrap()),
            our_parts(add),
            "{} + {}",
            describe(a),
            describe(b)
        );
        let sub = a.checked_sub(b).unwrap();
        assert_eq!(
            rd_parts(ra.checked_sub(rb).unwrap()),
            our_parts(sub),
            "{} - {}",
            describe(a),
            describe(b)
        );
        let mul = a.checked_mul(b).unwrap();
        assert_eq!(
            rd_parts(ra.checked_mul(rb).unwrap()),
            our_parts(mul),
            "{} * {}",
            describe(a),
            describe(b)
        );
    }
    report("add/sub/mul/cmp vs rust_decimal", 5 * cases());
}

#[test]
fn mul_matches_bigdecimal_over_the_whole_range() {
    let mut rng = Rng(8);
    let (mut some, mut none) = (0_u64, 0_u64);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(38, 38), rng.decimal(38, 38));
        // bigdecimal short-cuts a product with zero or one without adding the scales.
        let one = BigDecimal::from(1);
        if a.is_zero() || b.is_zero() || to_bd(a) == one || to_bd(b) == one {
            continue;
        }
        let ours = a.checked_mul(b);
        let theirs = to_bd(a) * to_bd(b);
        assert!(
            identical(ours, from_bd(&theirs)),
            "{} * {}: {theirs}",
            describe(a),
            describe(b)
        );
        if ours.is_some() {
            some += 1;
        } else {
            none += 1;
        }
    }
    assert!(some > cases() / 20 && none > cases() / 4, "{some} {none}");
    report("mul vs bigdecimal", cases());
}

#[test]
fn rounding_matches_bigdecimal_and_rust_decimal() {
    let mut rng = Rng(9);
    for _ in 0..cases() {
        // Whole range against bigdecimal: rescale to a scale and mode.
        let value = rng.decimal(38, 38);
        let (scale, mode) = (rng.scale(38), rng.mode());
        let rounded = to_bd(value).with_scale_round(i64::from(scale), bd_mode(mode));
        assert!(
            identical(value.rescale(scale, mode), from_bd(&rounded)),
            "{} rescale {scale} {mode:?}: {rounded}",
            describe(value)
        );
        // round_dp never pads, and agrees with bigdecimal below the scale.
        let dp = value.round_dp(scale, mode);
        if scale < value.scale() {
            assert!(identical(Some(dp), from_bd(&rounded)));
        } else {
            assert!(dp.is_identical(value));
        }
        // rust_decimal: its round_dp_with_strategy, in its range.
        let small = rng.decimal(28, 28);
        let (dp_scale, mode) = (rng.scale(28), rng.mode());
        let theirs = to_rd(small).round_dp_with_strategy(dp_scale, rd_mode(mode));
        assert_eq!(
            rd_parts(theirs),
            our_parts(small.round_dp(dp_scale, mode)),
            "{} round_dp {dp_scale} {mode:?}",
            describe(small)
        );
    }
    report("round_dp/rescale vs bigdecimal, rust_decimal", 2 * cases());
}

#[test]
fn mul_round_matches_bigdecimal_and_rust_decimal() {
    let mut rng = Rng(10);
    let mut compared_rd = 0_u64;
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(38, 38), rng.decimal(38, 38));
        let (scale, mode) = (rng.scale(38), rng.mode());
        let rounded = (to_bd(a) * to_bd(b)).with_scale_round(i64::from(scale), bd_mode(mode));
        assert!(
            identical(a.checked_mul_round(b, scale, mode), from_bd(&rounded)),
            "{} * {} to {scale} {mode:?}: {rounded}",
            describe(a),
            describe(b)
        );
        // rust_decimal: the exact product, then its rounding.
        let (a, b) = (rng.decimal(13, 14), rng.decimal(13, 14));
        let (scale, mode) = (rng.scale(28), rng.mode());
        let theirs = to_rd(a)
            .checked_mul(to_rd(b))
            .unwrap()
            .round_dp_with_strategy(scale, rd_mode(mode));
        // Padding up to `scale` can need more than 28 digits: nothing to compare then.
        let Some(ours) = a
            .checked_mul_round(b, scale, mode)
            .filter(|ours| ours.digits() <= 28)
        else {
            continue;
        };
        assert_eq!(ours.scale(), scale);
        assert_eq!(
            to_rd(ours),
            theirs,
            "{} * {} to {scale} {mode:?}",
            describe(a),
            describe(b)
        );
        compared_rd += 1;
    }
    assert!(compared_rd > cases() / 4);
    report("mul_round vs bigdecimal", cases());
    report("mul_round vs rust_decimal", compared_rd);
}

#[test]
fn div_round_matches_bigdecimal_and_rust_decimal() {
    let mut rng = Rng(11);
    let (mut compared, mut skipped) = (0_u64, 0_u64);
    for round in 0..cases() {
        // Two thirds of the pairs are of comparable size, so that the quotient fits
        // bigdecimal's 100 digits; the rest span the whole range.
        let (a, b) = if round % 3 == 0 {
            (rng.decimal(38, 38), rng.decimal(38, 38))
        } else {
            (rng.decimal(16, 14), rng.decimal(16, 14))
        };
        let (scale, mode) = (rng.scale(38), rng.mode());
        if b.is_zero() {
            assert_eq!(a.checked_div_round(b, scale, mode), None);
            continue;
        }
        // bigdecimal's quotient has at most 100 significant digits; with fewer the
        // quotient is exact or rounded far below the digit that matters here.
        // A quotient of fewer than 100 digits is exact. A longer one is cut at 100
        // significant digits and used only when 40 more fraction digits than asked for
        // survive: a 38-digit divisor cannot put the quotient closer than that to a
        // rounding boundary without being exactly on it.
        let quotient = to_bd(a) / to_bd(b);
        let fraction_digits = quotient.as_bigint_and_exponent().1;
        if quotient.digits() >= 100 && fraction_digits < i64::from(scale) + 40 {
            skipped += 1;
            continue;
        }
        let rounded = quotient.with_scale_round(i64::from(scale), bd_mode(mode));
        assert!(
            identical(a.checked_div_round(b, scale, mode), from_bd(&rounded)),
            "{} / {} to {scale} {mode:?}: {rounded}",
            describe(a),
            describe(b)
        );
        compared += 1;
    }
    report("div_round vs bigdecimal", compared);
    assert!(compared > cases() / 3, "skipped {skipped}");

    // rust_decimal: its quotient has 28 significant digits; the sizes are chosen so
    // that the digits asked for are far above its last one.
    let mut compared = 0_u64;
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(12, 10), rng.decimal(12, 10));
        if b.is_zero() {
            continue;
        }
        let (scale, mode) = (rng.scale(10), rng.mode());
        let ours = a.checked_div_round(b, scale, mode).unwrap();
        if ours.digits() > 12 {
            continue;
        }
        let theirs = to_rd(a)
            .checked_div(to_rd(b))
            .unwrap()
            .round_dp_with_strategy(scale, rd_mode(mode));
        // rust_decimal never pads: compare by value.
        assert_eq!(
            to_rd(ours),
            theirs,
            "{} / {} to {scale} {mode:?}",
            describe(a),
            describe(b)
        );
        compared += 1;
    }
    report("div_round vs rust_decimal", compared);
    assert!(compared > cases() / 4);
}

#[test]
fn ordering_equality_and_sum_match_bigdecimal() {
    let mut rng = Rng(12);
    for _ in 0..cases() {
        let (a, b) = (rng.decimal(38, 38), rng.decimal(38, 38));
        let b = if rng.chance(4) {
            a.rescale(rng.scale(38), RoundingMode::TowardZero)
                .filter(|padded| *padded == a)
                .unwrap_or(b)
        } else {
            b
        };
        let (x, y) = (to_bd(a), to_bd(b));
        assert_eq!(a.cmp(&b), x.cmp(&y), "{} vs {}", describe(a), describe(b));
        assert_eq!(a == b, x == y);
        // The sum of a few items, at the largest scale, in two orders.
        let items: Vec<Decimal> = (0..rng.below(8)).map(|_| rng.decimal(30, 20)).collect();
        let total = items
            .iter()
            .fold(BigDecimal::zero(), |sum, item| sum + to_bd(*item));
        let expected = if items.is_empty() {
            Some(Decimal::ZERO)
        } else {
            from_bd(&total)
        };
        let got = Decimal::checked_sum(items.iter().copied());
        assert!(identical(got, expected), "{items:?}");
        let mut reversed = items;
        reversed.reverse();
        assert_eq!(Decimal::checked_sum(reversed), got);
    }
    report("cmp/eq/sum vs bigdecimal", 3 * cases());
}

// ---------------------------------------------------------------- floats

#[test]
fn f64_conversions_match_std() {
    let mut rng = Rng(13);
    let mut compared = 0_u64;
    for _ in 0..cases() {
        // Decimal -> f64 is the correctly rounded value of its text (std's parser).
        let value = rng.decimal(38, 38);
        let text = value.to_string();
        assert_eq!(
            value.to_f64_lossy().to_bits(),
            text.parse::<f64>().unwrap().to_bits(),
            "{text}"
        );
        compared += 1;
        // f64 -> Decimal is the shortest round-trip text (std's Display).
        let float = f64::from_bits(rng.next());
        if let Some(decimal) = Decimal::from_f64_lossy(float) {
            // Two shortest texts can differ in the last digit when the value is exactly
            // between them (zmij and std break the tie differently): both must read back
            // as the same float and have the same number of digits.
            let parsed: Decimal = format!("{float}").parse().unwrap();
            assert_eq!(decimal.digits(), parsed.normalize().digits(), "{float:e}");
            assert_eq!(
                parsed.to_f64_lossy().to_bits(),
                decimal.to_f64_lossy().to_bits()
            );
            assert!(decimal.is_identical(decimal.normalize()));
            assert_eq!(
                decimal.to_f64_lossy().to_bits(),
                if float == 0.0 { 0 } else { float.to_bits() }
            );
            compared += 1;
        }
        let moderate = (rng.u128() as f64 / 1e24) * if rng.chance(2) { -1.0 } else { 1.0 };
        if let Some(decimal) = Decimal::from_f64_lossy(moderate) {
            assert_eq!(
                decimal.to_string().parse::<f64>().unwrap().to_bits(),
                moderate.to_bits()
            );
            compared += 1;
        }
    }
    report("f64 conversions vs std", compared);
}

#[test]
fn sign_helpers_and_digits_match_bigdecimal() {
    let mut rng = Rng(14);
    for _ in 0..cases() {
        let value = rng.decimal(38, 38);
        let theirs = to_bd(value);
        assert_eq!(value.is_zero(), theirs.is_zero());
        assert_eq!(value.is_positive(), theirs.is_positive());
        assert_eq!(value.is_negative(), theirs.is_negative());
        assert_eq!(value.is_sign_negative(), theirs.is_negative());
        assert_eq!(value.is_sign_positive(), !theirs.is_negative());
        assert_eq!(value.abs(), from_bd(&theirs.abs()).unwrap());
        let signum = match theirs.cmp(&BigDecimal::zero()) {
            Ordering::Less => -1,
            Ordering::Equal => 0,
            Ordering::Greater => 1,
        };
        assert_eq!(value.signum(), signum);
        assert_eq!(
            u64::from(value.digits()),
            theirs.digits(),
            "{}",
            describe(value)
        );
    }
    report("sign helpers and digits vs bigdecimal", cases());
}

#[test]
fn sign_helpers_match_rust_decimal() {
    // `is_sign_positive` is true for zero in both; there is no negative zero here.
    let mut rng = Rng(15);
    for _ in 0..cases() {
        let value = rng.decimal(28, 28);
        let theirs = to_rd(value);
        assert_eq!(value.is_sign_positive(), theirs.is_sign_positive());
        assert_eq!(value.is_sign_negative(), theirs.is_sign_negative());
        assert_eq!(value.is_zero(), theirs.is_zero());
        assert_eq!(value.is_integer(), theirs.fract().is_zero());
        assert_eq!(value.abs(), theirs.abs().try_into_decimal());
    }
    report("sign helpers vs rust_decimal", cases());
}

trait IntoOurs {
    fn try_into_decimal(self) -> Decimal;
}

impl IntoOurs for RustDecimal {
    fn try_into_decimal(self) -> Decimal {
        Decimal::new(self.mantissa(), self.scale()).unwrap()
    }
}
