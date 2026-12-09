//! `Decimal`: grammar, limits, formatting, ordering, conversions, the Java
//! `RoundingMode` table through every rounding code path, and the cheap
//! denial-of-service cases. Randomised comparison with a reference big integer
//! is in `tests/decimal_property.rs`.
// The `f64` comparisons are against exactly the value the conversion must give.
#![allow(clippy::float_cmp, clippy::too_many_lines)]

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use blazingly_json::{Decimal, DecimalError, DecimalErrorKind, RoundingMode};

fn dec(text: &str) -> Decimal {
    text.parse()
        .unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

fn show(value: Option<Decimal>) -> String {
    value.map_or_else(|| "None".to_owned(), |value| value.to_string())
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

// ---------------------------------------------------------------- layout

fn assert_traits<T: Copy + Send + Sync + Unpin + Default + Eq + Ord + std::hash::Hash>() {}

#[cfg(feature = "std")]
fn assert_error<T: std::error::Error + Copy + Send + Sync + 'static>() {}

const FIVE: Option<Decimal> = Decimal::new(5, 0);

#[test]
fn size_and_traits() {
    assert_eq!(std::mem::size_of::<Decimal>(), 20);
    assert_eq!(std::mem::align_of::<Decimal>(), 4);
    assert_eq!(std::mem::size_of::<Option<Decimal>>(), 20);

    assert_traits::<Decimal>();

    #[cfg(feature = "std")]
    assert_error::<DecimalError>();
}

#[test]
fn constants() {
    assert_eq!(Decimal::MAX_DIGITS, 38);
    assert_eq!(Decimal::MAX_SCALE, 38);
    assert_eq!(Decimal::ZERO.to_string(), "0");
    assert_eq!(Decimal::ONE.to_string(), "1");
    assert_eq!(Decimal::default(), Decimal::ZERO);
    assert_eq!(Decimal::MAX.to_string(), "9".repeat(38));
    assert_eq!(Decimal::MIN.to_string(), format!("-{}", "9".repeat(38)));
    assert_eq!(Decimal::MAX.digits(), 38);
    assert_eq!(Decimal::MIN, -Decimal::MAX);
}

// ---------------------------------------------------------------- grammar

#[test]
fn accepts_json_numbers() {
    let cases: &[(&str, i128, u32)] = &[
        ("0", 0, 0),
        ("-0", 0, 0),
        ("0.0", 0, 1),
        ("-0.00", 0, 2),
        ("1", 1, 0),
        ("-1", -1, 0),
        ("10", 10, 0),
        ("19.90", 1990, 2),
        ("-19.90", -1990, 2),
        ("0.5", 5, 1),
        ("0.0150", 150, 4),
        ("1e2", 100, 0),
        ("1E2", 100, 0),
        ("1e+2", 100, 0),
        ("1.5e2", 150, 0),
        ("1.50E+2", 150, 0),
        ("1.50e-2", 150, 4),
        ("15e-1", 15, 1),
        ("1e0", 1, 0),
        ("0e5", 0, 0),
        ("-0e5", 0, 0),
        ("0.00e5", 0, 0),
        ("0e999999999", 0, 0),
        (
            "123456789012345678901234567890123456.78",
            12_345_678_901_234_567_890_123_456_789_012_345_678,
            2,
        ),
        ("1e37", 10_i128.pow(37), 0),
        ("0.00000000000000000000000000000000000001", 1, 38),
        ("1e-38", 1, 38),
        (
            "9.9999999999999999999999999999999999999",
            99_999_999_999_999_999_999_999_999_999_999_999_999,
            37,
        ),
    ];
    for &(text, mantissa, scale) in cases {
        let value = dec(text);
        assert_eq!(
            (value.mantissa(), value.scale()),
            (mantissa, scale),
            "{text}"
        );
        assert_eq!(Decimal::from_json_number(text.as_bytes()), Ok(value));
    }
}

#[test]
fn rejects_what_is_not_a_json_number() {
    let cases = [
        "",
        "-",
        "+",
        "+1",
        "01",
        "-01",
        "00",
        "1.",
        ".5",
        "-.5",
        "1.e5",
        "1e",
        "1e+",
        "1e-",
        "1E",
        "e5",
        "1_000",
        " 1",
        "1 ",
        "1\n",
        "\t1",
        "NaN",
        "nan",
        "Infinity",
        "-Infinity",
        "inf",
        "0x10",
        "1.5.2",
        "1e5.5",
        "--1",
        "-+1",
        "1,5",
        "1e5e5",
        "١٢",
        "1.5f",
        "1d",
        "0e",
        "0.e1",
        "- 1",
        "1 .5",
        "1\0",
    ];
    for text in cases {
        let error = text.parse::<Decimal>().unwrap_err();
        assert_eq!(error.kind(), DecimalErrorKind::Syntax, "{text:?}");
        assert_eq!(
            Decimal::from_json_number(text.as_bytes())
                .unwrap_err()
                .kind(),
            DecimalErrorKind::Syntax
        );
    }
    // Bytes that are not UTF-8.
    assert_eq!(
        Decimal::from_json_number(&[b'1', 0xFF]).unwrap_err().kind(),
        DecimalErrorKind::Syntax
    );
}

#[test]
fn limits_are_38_digits_and_scale_38() {
    let ok = [
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
        "9999999999999999999999999999999999999.9",
        "0.99999999999999999999999999999999999999",
        "1.0000000000000000000000000000000000000",
        "1e-38",
        "0e10",
        "10000000000000000000000000000000000000",
    ];
    for text in ok {
        assert!(text.parse::<Decimal>().is_ok(), "{text}");
    }
    let out_of_range = [
        "100000000000000000000000000000000000000",
        "-100000000000000000000000000000000000000",
        "99999999999999999999999999999999999999.9",
        "1.00000000000000000000000000000000000000",
        "0.000000000000000000000000000000000000001",
        "1e-39",
        "1e39",
        "1e38",
        "0e-39",
        "0e-50",
        "0.000000000000000000000000000000000000000",
        "1e-400",
        "1e999999999",
        "1e-999999999",
        "0e-999999999",
        "1e99999999999999999999999999999",
        "1e-99999999999999999999999999999",
        "0e-99999999999999999999999999999",
        "0.5e-99999999999999999999999999999",
        "170141183460469231731687303715884105728",
        "340282366920938463463374607431768211455",
        "340282366920938463463374607431768211456",
        "12345678901234567890123456789012345678901",
    ];
    for text in out_of_range {
        let error = text.parse::<Decimal>().unwrap_err();
        assert_eq!(error.kind(), DecimalErrorKind::OutOfRange, "{text}");
    }
    // 10^37 * 10 overflows 38 digits only through the exponent.
    assert!("1e37".parse::<Decimal>().is_ok());
    assert!("10e37".parse::<Decimal>().is_err());
    assert!("0.1e38".parse::<Decimal>().is_ok());
    assert!("0.10e38".parse::<Decimal>().is_ok());
    assert!("1.0e38".parse::<Decimal>().is_err());
}

#[test]
fn syntax_errors_win_over_range_errors() {
    assert_eq!(
        "1e999999999x".parse::<Decimal>().unwrap_err().kind(),
        DecimalErrorKind::Syntax
    );
    assert_eq!(
        format!("{}x", "9".repeat(60))
            .parse::<Decimal>()
            .unwrap_err()
            .kind(),
        DecimalErrorKind::Syntax
    );
    assert_eq!(
        format!("{}.", "9".repeat(60))
            .parse::<Decimal>()
            .unwrap_err()
            .kind(),
        DecimalErrorKind::Syntax
    );
}

#[test]
fn negative_zero_does_not_exist() {
    for text in ["-0", "-0.00", "-0e5", "-0.0e-1"] {
        let value = dec(text);
        assert!(value.is_zero());
        assert!(!value.is_sign_negative());
        assert!(!value.to_string().starts_with('-'), "{text}");
    }
    assert_eq!(dec("-0.00").to_string(), "0.00");
    assert!(!(-Decimal::ZERO).is_sign_negative());
    assert_eq!((-dec("0.00")).to_string(), "0.00");
}

#[test]
fn huge_exponents_are_fast() {
    let started = Instant::now();
    let long_digits = "9".repeat(1_000_000);
    let long_zeros = format!("1.{}", "0".repeat(1_000_000));
    let long_exponent = format!("1e{}", "9".repeat(1_000_000));
    let long_fraction_big_exponent = format!("0.{}1e1000000005", "0".repeat(100_000));
    let inputs = [
        "1e999999999".to_owned(),
        "1e-999999999".to_owned(),
        "0e-999999999".to_owned(),
        "0e999999999999999999999999999999999999999999".to_owned(),
        "1e99999999999999999999999999999".to_owned(),
        long_digits,
        long_zeros,
        long_exponent,
        long_fraction_big_exponent,
    ];
    for text in &inputs {
        let result = text.parse::<Decimal>();
        // Only zero with a huge positive exponent is a value.
        let expect_ok = text.starts_with("0e9");
        assert_eq!(result.is_ok(), expect_ok, "{}", &text[..text.len().min(20)]);
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "parsing took {:?}",
        started.elapsed()
    );
}

#[test]
fn exponent_saturation_never_flips_the_value() {
    // A fraction of 100 000 zeros before the 1 and an exponent of 10^9 + 5 would be
    // 10^(10^9 + 5 - 100 001) after an unchecked cap at 10^9: out of range, not 0.1.
    let text = format!("0.{}1e1000000005", "0".repeat(100_000));
    assert_eq!(
        text.parse::<Decimal>().unwrap_err().kind(),
        DecimalErrorKind::OutOfRange
    );
    // The mirrored case: a negative exponent must not shrink to something in range.
    let text = format!("1{}e-99999999999999999999", "0".repeat(10));
    assert_eq!(
        text.parse::<Decimal>().unwrap_err().kind(),
        DecimalErrorKind::OutOfRange
    );
    // Exactly cancelling large numbers parse: 0.<20 zeros>5 e 21 = 5.
    assert_eq!(dec(&format!("0.{}5e21", "0".repeat(20))).to_string(), "5");
}

// ---------------------------------------------------------------- formatting

#[test]
fn text_round_trips_with_scale() {
    for text in [
        "0",
        "0.00",
        "1",
        "-1",
        "19.90",
        "-19.90",
        "0.0150",
        "-0.0001",
        "100",
        "1.000",
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
        "0.00000000000000000000000000000000000001",
        "-0.99999999999999999999999999999999999999",
        "12345678901234567890123456789012345678",
    ] {
        let value = dec(text);
        assert_eq!(value.to_string(), text);
        assert_eq!(&*value.to_text(), text);
        assert_eq!(format!("{value:?}"), text);
        let again = dec(&value.to_string());
        assert!(again.is_identical(value));
    }
}

#[test]
fn exponent_text_is_written_in_plain_notation() {
    assert_eq!(dec("1.5e2").to_string(), "150");
    assert_eq!(dec("1.50e-2").to_string(), "0.0150");
    assert_eq!(dec("1e-38").to_string(), format!("0.{}1", "0".repeat(37)));
}

#[test]
fn text_buffer_is_at_most_41_bytes() {
    let longest = dec(&format!("-0.{}", "9".repeat(38)));
    assert_eq!(longest.to_text().len(), 41);
    let text = longest.to_text();
    assert_eq!(text.as_str(), format!("-0.{}", "9".repeat(38)));
    assert_eq!(format!("{text}"), text.as_str());
    assert_eq!(format!("{text:>45}"), format!("    {}", text.as_str()));
    assert_eq!(format!("{text:?}"), format!("{:?}", text.as_str()));
    let copy = text;
    assert_eq!(copy, text);
    assert_eq!(AsRef::<str>::as_ref(&text), text.as_str());
}

#[test]
fn display_flags() {
    let value = dec("-1.5");
    assert_eq!(format!("{value}"), "-1.5");
    assert_eq!(format!("{value:>8}"), "    -1.5");
    assert_eq!(format!("{value:<8}|"), "-1.5    |");
    assert_eq!(format!("{value:^8}|"), "  -1.5  |");
    assert_eq!(format!("{value:*^9}|"), "**-1.5***|");
    assert_eq!(format!("{value:08}"), "-00001.5");
    assert_eq!(format!("{value:+}"), "-1.5");
    assert_eq!(format!("{value:+08}"), "-00001.5");
    assert_eq!(format!("{:+}", dec("2.00")), "+2.00");
    assert_eq!(format!("{:+}", Decimal::ZERO), "+0");
    assert_eq!(format!("{:+08}", dec("2.5")), "+00002.5");
    assert_eq!(format!("{:x>6}", dec("12")), "xxxx12");
    // Narrower than the text: no truncation.
    assert_eq!(format!("{:2}", dec("123.45")), "123.45");
}

#[test]
fn display_precision_pads_or_rounds_half_even() {
    assert_eq!(format!("{:.4}", dec("1.5")), "1.5000");
    assert_eq!(format!("{:.2}", dec("5")), "5.00");
    assert_eq!(format!("{:.0}", dec("5")), "5");
    assert_eq!(format!("{:.2}", dec("1.25")), "1.25");
    assert_eq!(format!("{:.3}", dec("1.25")), "1.250");
    assert_eq!(format!("{:.1}", dec("1.25")), "1.2");
    assert_eq!(format!("{:.1}", dec("1.35")), "1.4");
    assert_eq!(format!("{:.1}", dec("-1.25")), "-1.2");
    assert_eq!(format!("{:.1}", dec("-1.35")), "-1.4");
    assert_eq!(format!("{:.0}", dec("2.5")), "2");
    assert_eq!(format!("{:.0}", dec("3.5")), "4");
    assert_eq!(format!("{:.0}", dec("-2.5")), "-2");
    assert_eq!(format!("{:.2}", dec("0.995")), "1.00");
    assert_eq!(format!("{:.2}", dec("-0.004")), "0.00", "no negative zero");
    assert_eq!(format!("{:.2}", dec("0.00")), "0.00");
    assert_eq!(
        format!("{:.40}", dec("0.5")),
        format!("0.5{}", "0".repeat(39))
    );
    assert_eq!(
        format!("{:.0}", dec("99999999999999999999999999999999999999")),
        "9".repeat(38)
    );
    // Together with width and flags.
    assert_eq!(format!("{:>10.2}", dec("-1.5")), "     -1.50");
    assert_eq!(format!("{:010.3}", dec("-1.5")), "-00001.500");
    assert_eq!(format!("{:+.1}", dec("1.25")), "+1.2");
    assert_eq!(format!("{:<8.1}|", dec("1.25")), "1.2     |");
    assert_eq!(format!("{:^9.2}|", dec("5")), "  5.00   |");
    assert_eq!(format!("{:08.2}", dec("5")), "00005.00");
}

// ---------------------------------------------------------------- accessors

#[test]
fn accessors_and_sign_predicates() {
    let value = dec("-0.0150");
    assert_eq!(value.mantissa(), -150);
    assert_eq!(value.scale(), 4);
    assert_eq!(value.digits(), 3);
    assert!(value.is_sign_negative() && value.is_negative());
    assert!(!value.is_sign_positive() && !value.is_positive());
    assert_eq!(value.signum(), -1);
    assert_eq!(value.abs().to_string(), "0.0150");

    let zero = dec("0.00");
    assert!(zero.is_zero());
    assert!(zero.is_sign_positive(), "true for zero, like f64");
    assert!(!zero.is_sign_negative());
    assert!(!zero.is_positive() && !zero.is_negative());
    assert_eq!(zero.signum(), 0);
    assert_eq!(zero.digits(), 1);
    assert_eq!(zero.abs().to_string(), "0.00");

    let positive = dec("2");
    assert!(positive.is_sign_positive() && positive.is_positive());
    assert!(!positive.is_sign_negative() && !positive.is_negative());
    assert_eq!(positive.signum(), 1);

    assert_eq!(Decimal::MIN.abs(), Decimal::MAX);
    assert_eq!(dec("12345.6789").digits(), 9);
    assert_eq!(dec("0.0000000000000000000000000000000000001").digits(), 1);
    assert_eq!(dec("10").digits(), 2);
    assert_eq!(dec("9").digits(), 1);
}

#[test]
fn is_integer() {
    assert!(dec("2").is_integer());
    assert!(dec("2.00").is_integer());
    assert!(dec("0.000").is_integer());
    assert!(dec("-100.0").is_integer());
    assert!(!dec("2.01").is_integer());
    assert!(!dec("0.5").is_integer());
    assert!(!dec("-0.0000000000000000000000000000000000001").is_integer());
}

#[test]
fn constructors() {
    assert_eq!(show(Decimal::new(1990, 2)), "19.90");
    assert_eq!(
        show(Decimal::new(-1, 38)),
        format!("-0.{}1", "0".repeat(37))
    );
    assert_eq!(show(Decimal::new(0, 5)), "0.00000");
    assert_eq!(Decimal::new(1, 39), None);
    assert_eq!(Decimal::new(10_i128.pow(38), 0), None);
    assert_eq!(Decimal::new(-(10_i128.pow(38)), 0), None);
    assert_eq!(Decimal::new(i128::MIN, 0), None);
    assert_eq!(Decimal::new(i128::MAX, 0), None);
    assert!(Decimal::new(10_i128.pow(38) - 1, 38).is_some());
    assert_eq!(show(Decimal::from_minor_units(1999, 2)), "19.99");
    assert_eq!(
        show(Decimal::from_minor_units(i64::MIN, 0)),
        "-9223372036854775808"
    );
    assert_eq!(
        show(Decimal::from_minor_units(i64::MAX, 2)),
        "92233720368547758.07"
    );
    assert_eq!(Decimal::from_minor_units(1, 39), None);
    assert_eq!(FIVE, Some(dec("5")));
}

#[test]
fn constants_are_usable_in_const_context() {
    const PRICE: Decimal = match Decimal::new(1990, 2) {
        Some(price) => price,
        None => panic!("in range"),
    };
    const NEGATIVE: bool = PRICE.is_sign_negative();
    const SAME: bool = PRICE.is_identical(PRICE);
    const _: () = assert!(!NEGATIVE && SAME);
    assert_eq!(PRICE.abs().scale(), 2);
}

// ---------------------------------------------------------------- Eq, Ord, Hash

fn hash_of(value: Decimal) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&value, &mut hasher);
    hasher.finish()
}

#[test]
fn equality_is_by_value() {
    assert_eq!(dec("1.50"), dec("1.5"));
    assert_eq!(dec("0"), dec("0.00"));
    assert_eq!(dec("-0"), dec("0.0"));
    assert_eq!(dec("100"), dec("100.000"));
    assert_ne!(dec("1.5"), dec("1.51"));
    assert_ne!(dec("1.5"), dec("-1.5"));
    assert_eq!(hash_of(dec("1.50")), hash_of(dec("1.5")));
    assert_eq!(hash_of(dec("0")), hash_of(dec("0.00")));
    assert_eq!(hash_of(dec("-0.000")), hash_of(dec("0")));
    assert_eq!(hash_of(dec("100")), hash_of(dec("100.00")));
    assert_ne!(hash_of(dec("100")), hash_of(dec("10")));
    assert_ne!(hash_of(dec("1.5")), hash_of(dec("-1.5")));
    let mut set = HashSet::new();
    for text in ["1.5", "1.50", "1.500", "2", "2.0", "0", "0.00", "-0"] {
        set.insert(dec(text));
    }
    assert_eq!(set.len(), 3);
    let mut map = HashMap::new();
    map.insert(dec("15e-1"), 1);
    map.insert(dec("1.50"), 2);
    assert_eq!(map.len(), 1);
    assert_eq!(map[&dec("1.5")], 2);
}

#[test]
fn identical_compares_the_scale_too() {
    assert!(dec("1.50").is_identical(dec("1.50")));
    assert!(!dec("1.50").is_identical(dec("1.5")));
    assert!(!dec("0.00").is_identical(dec("0")));
    assert!(dec("-0.00").is_identical(dec("0.00")));
    assert!(dec("1.50").normalize().is_identical(dec("1.5")));
}

#[test]
fn ordering_is_numeric_across_scales() {
    let ordered = [
        "-99999999999999999999999999999999999999",
        "-9999999999999999999999999999999999999.9",
        "-100",
        "-1.5",
        "-1.4999999999999999999999999999999999999",
        "-0.0000000000000000000000000000000000001",
        "0",
        "0.0000000000000000000000000000000000001",
        "0.5",
        "1.5",
        "1.500000000000000000000000000000000001",
        "2",
        "100",
        "9999999999999999999999999999999999999.9",
        "99999999999999999999999999999999999999",
    ];
    for (i, a) in ordered.iter().enumerate() {
        for (j, b) in ordered.iter().enumerate() {
            let (a, b) = (dec(a), dec(b));
            assert_eq!(a.cmp(&b), i.cmp(&j), "{a} vs {b}");
            assert_eq!(a.partial_cmp(&b), Some(i.cmp(&j)));
            assert_eq!(a == b, i == j);
            assert_eq!(a < b, i < j);
        }
    }
    assert_eq!(dec("1.5").cmp(&dec("1.50")), std::cmp::Ordering::Equal);
}

// ---------------------------------------------------------------- normalize

#[test]
fn normalize_strips_fraction_zeros() {
    assert_eq!(dec("1.500").normalize().to_string(), "1.5");
    assert_eq!(dec("2.0").normalize().to_string(), "2");
    assert_eq!(dec("0.00").normalize().to_string(), "0");
    assert_eq!(dec("100").normalize().to_string(), "100");
    assert_eq!(dec("-100.000").normalize().to_string(), "-100");
    assert_eq!(dec("0.0100").normalize().to_string(), "0.01");
    assert_eq!(
        dec("1.0000000000000000000000000000000000000")
            .normalize()
            .to_string(),
        "1"
    );
    for text in ["1.500", "0.00", "-7.0", "123.456"] {
        assert_eq!(dec(text).normalize(), dec(text));
    }
}

// ---------------------------------------------------------------- conversions

#[test]
fn from_integers() {
    assert_eq!(Decimal::from(7_i8).to_string(), "7");
    assert_eq!(Decimal::from(-300_i16).to_string(), "-300");
    assert_eq!(Decimal::from(i32::MIN).to_string(), "-2147483648");
    assert_eq!(Decimal::from(i64::MIN).to_string(), "-9223372036854775808");
    assert_eq!(Decimal::from(u64::MAX).to_string(), "18446744073709551615");
    assert_eq!(
        Decimal::from(usize::MAX).to_string(),
        usize::MAX.to_string()
    );
    assert_eq!(
        Decimal::from(isize::MIN).to_string(),
        isize::MIN.to_string()
    );
    assert_eq!(Decimal::from(255_u8).to_string(), "255");
    assert_eq!(Decimal::from(65_535_u16).to_string(), "65535");
    assert_eq!(Decimal::from(u32::MAX).to_string(), "4294967295");
    assert_eq!(Decimal::from(0_i64).scale(), 0);
}

#[test]
fn try_from_wide_integers() {
    let max = 10_i128.pow(38) - 1;
    assert_eq!(Decimal::try_from(max).unwrap(), Decimal::MAX);
    assert_eq!(Decimal::try_from(-max).unwrap(), Decimal::MIN);
    assert_eq!(
        Decimal::try_from(max + 1).unwrap_err().kind(),
        DecimalErrorKind::OutOfRange
    );
    assert!(Decimal::try_from(i128::MIN).is_err());
    let max_unsigned = u128::try_from(max).unwrap();
    assert_eq!(Decimal::try_from(max_unsigned).unwrap(), Decimal::MAX);
    assert!(Decimal::try_from(max_unsigned + 1).is_err());
    assert!(Decimal::try_from(u128::MAX).is_err());
    assert!(Decimal::try_from(i128::MAX as u128 + 1).is_err());
    assert_eq!(Decimal::try_from(0_u128).unwrap(), Decimal::ZERO);
}

#[test]
fn try_into_integers_is_exact_only() {
    assert_eq!(i64::try_from(dec("42")), Ok(42));
    assert_eq!(i64::try_from(dec("42.00")), Ok(42));
    assert_eq!(i64::try_from(dec("-42.000")), Ok(-42));
    assert_eq!(i64::try_from(dec("0.00")), Ok(0));
    assert!(i64::try_from(dec("42.5")).is_err());
    assert!(i64::try_from(dec("0.0000000000000000000000000000000000001")).is_err());
    assert_eq!(i64::try_from(dec("9223372036854775807")), Ok(i64::MAX));
    assert_eq!(i64::try_from(dec("-9223372036854775808")), Ok(i64::MIN));
    assert!(i64::try_from(dec("9223372036854775808")).is_err());
    assert_eq!(u64::try_from(dec("18446744073709551615")), Ok(u64::MAX));
    assert!(u64::try_from(dec("18446744073709551616")).is_err());
    assert!(u64::try_from(dec("-1")).is_err());
    assert_eq!(u64::try_from(dec("-0.0")), Ok(0));
    assert_eq!(i128::try_from(Decimal::MAX), Ok(10_i128.pow(38) - 1));
    assert_eq!(i128::try_from(Decimal::MIN), Ok(-(10_i128.pow(38) - 1)));
    assert_eq!(u128::try_from(Decimal::MAX), Ok(10_u128.pow(38) - 1));
    assert!(u128::try_from(Decimal::MIN).is_err());
    assert_eq!(
        i64::try_from(dec("1.5")).unwrap_err().kind(),
        DecimalErrorKind::OutOfRange
    );
    // Every integer survives the round trip.
    for value in [0_i64, 1, -1, i64::MAX, i64::MIN, 1_000_000_007] {
        assert_eq!(i64::try_from(Decimal::from(value)), Ok(value));
    }
}

#[test]
fn f64_conversions() {
    assert_eq!(show(Decimal::from_f64_lossy(100.0)), "100");
    assert_eq!(show(Decimal::from_f64_lossy(19.9)), "19.9");
    assert_eq!(show(Decimal::from_f64_lossy(0.5)), "0.5");
    assert_eq!(show(Decimal::from_f64_lossy(-0.0)), "0");
    assert_eq!(show(Decimal::from_f64_lossy(0.0)), "0");
    assert_eq!(
        show(Decimal::from_f64_lossy(1e21)),
        "1000000000000000000000"
    );
    assert_eq!(show(Decimal::from_f64_lossy(1.5e-7)), "0.00000015");
    assert_eq!(
        show(Decimal::from_f64_lossy(0.1 + 0.2)),
        "0.30000000000000004"
    );
    assert_eq!(show(Decimal::from_f64_lossy(-2.5)), "-2.5");
    assert_eq!(show(Decimal::from_f64_lossy(f64::NAN)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(f64::INFINITY)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(f64::NEG_INFINITY)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(1e39)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(1e-39)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(f64::MAX)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(f64::MIN_POSITIVE)), "None");
    assert_eq!(show(Decimal::from_f64_lossy(5e-324)), "None");
    for value in [
        0.1,
        0.3,
        123.456,
        1e-10,
        1e30,
        5e-5,
        1.0 / 3.0,
        2.0_f64.powi(60),
    ] {
        let decimal = Decimal::from_f64_lossy(value).unwrap();
        assert_eq!(decimal, decimal.normalize());
        assert_eq!(decimal.to_f64_lossy(), value, "{value}");
    }
    assert_eq!(dec("0.1").to_f64_lossy(), 0.1);
    assert_eq!(dec("-0.1").to_f64_lossy(), -0.1);
    assert_eq!(dec("0").to_f64_lossy(), 0.0);
    assert_eq!(dec("19.90").to_f64_lossy(), 19.9);
    assert_eq!(dec("1.5").to_f64_lossy(), 1.5);
    assert_eq!(Decimal::MAX.to_f64_lossy(), 1e38);
    assert_eq!(Decimal::MIN.to_f64_lossy(), -1e38);
    assert_eq!(
        dec("0.00000000000000000000000000000000000001").to_f64_lossy(),
        1e-38
    );
    for text in [
        "123456789012345678901234567890123456.78",
        "0.12345678901234567890123456789012345678",
        "9007199254740993",
        "9007199254740993.00000000000000000001",
        "-4503599627370497.5",
    ] {
        assert_eq!(
            dec(text).to_f64_lossy(),
            text.parse::<f64>().unwrap(),
            "{text}"
        );
    }
}

// ---------------------------------------------------------------- errors

#[test]
fn errors_are_small_static_values() {
    let error = "x".parse::<Decimal>().unwrap_err();
    assert_eq!(error.kind(), DecimalErrorKind::Syntax);
    assert_eq!(error, DecimalError::new(DecimalErrorKind::Syntax));
    assert_eq!(error, DecimalError::from(DecimalErrorKind::Syntax));
    assert_eq!(error.to_string(), error.message());
    assert!(error.message().contains("invalid"));
    assert!(DecimalError::new(DecimalErrorKind::OutOfRange)
        .message()
        .contains("range"));
    assert!(DecimalError::new(DecimalErrorKind::InexactFloat)
        .message()
        .contains("float"));
    assert_eq!(std::mem::size_of::<DecimalError>(), 1);
    #[cfg(feature = "std")]
    {
        let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(error);
        assert_eq!(boxed.to_string(), error.to_string());
    }
    assert!(format!("{error:?}").contains("Syntax"));
}

// ---------------------------------------------------------------- Neg, Default

#[test]
fn negation() {
    assert_eq!((-dec("1.50")).to_string(), "-1.50");
    assert_eq!((-dec("-1.50")).to_string(), "1.50");
    assert_eq!(-Decimal::MAX, Decimal::MIN);
    assert_eq!((-Decimal::ZERO).to_string(), "0");
}

// ---------------------------------------------------------------- arithmetic

#[test]
fn add_and_sub_are_exact_at_the_larger_scale() {
    assert_eq!(show(dec("19.99").checked_add(dec("0.1"))), "20.09");
    assert_eq!(show(dec("1.5").checked_add(dec("2.25"))), "3.75");
    assert_eq!(show(dec("1.50").checked_add(dec("-1.5"))), "0.00");
    assert_eq!(show(dec("0").checked_add(dec("0.00"))), "0.00");
    assert_eq!(show(dec("100").checked_sub(dec("0.01"))), "99.99");
    assert_eq!(show(dec("-5").checked_sub(dec("-5"))), "0");
    assert_eq!(show(dec("0.1").checked_add(dec("0.2"))), "0.3");
    assert_eq!(show(dec("1").checked_sub(dec("3"))), "-2");
    assert_eq!(show(Decimal::MAX.checked_add(Decimal::ONE)), "None");
    assert_eq!(show(Decimal::MIN.checked_sub(Decimal::ONE)), "None");
    assert_eq!(show(Decimal::MAX.checked_add(Decimal::MIN)), "0");
    assert_eq!(show(Decimal::MAX.checked_add(dec("0.1"))), "None");
    assert_eq!(show(Decimal::MAX.checked_add(Decimal::MAX)), "None");
    assert_eq!(show(Decimal::MAX.checked_sub(Decimal::MAX)), "0");
    // The alignment overflows 127 bits but the exact sum fits.
    assert_eq!(
        show(
            dec("18000000000000000000000000000000000000")
                .checked_add(dec("-9999999999999999999999999999999999999.9"))
        ),
        "8000000000000000000000000000000000000.1"
    );
    assert_eq!(
        show(
            dec("-18000000000000000000000000000000000000")
                .checked_add(dec("9999999999999999999999999999999999999.9"))
        ),
        "-8000000000000000000000000000000000000.1"
    );
    assert_eq!(
        show(
            dec("9999999999999999999999999999999999999.9")
                .checked_add(dec("-18000000000000000000000000000000000000"))
        ),
        "-8000000000000000000000000000000000000.1"
    );
    // The alignment overflows and so does the exact sum.
    assert_eq!(
        show(
            dec("90000000000000000000000000000000000000")
                .checked_add(dec("9999999999999999999999999999999999999.9"))
        ),
        "None"
    );
    // 38-digit operands at different scales whose exact sum needs 39 digits.
    assert_eq!(show(Decimal::MAX.checked_add(dec("0.5"))), "None");
    // Negative of the smallest scale step.
    assert_eq!(
        show(
            dec("0.00000000000000000000000000000000000001")
                .checked_sub(dec("0.00000000000000000000000000000000000002"))
        ),
        "-0.00000000000000000000000000000000000001"
    );
}

#[test]
fn mul_is_exact_or_none() {
    assert_eq!(show(dec("2.50").checked_mul(dec("0.05"))), "0.1250");
    assert_eq!(show(dec("-2").checked_mul(dec("3"))), "-6");
    assert_eq!(show(dec("-2").checked_mul(dec("-3"))), "6");
    assert_eq!(show(dec("0.00").checked_mul(dec("5.5"))), "0.000");
    assert_eq!(show(Decimal::MAX.checked_mul(Decimal::ONE)), "9".repeat(38));
    assert_eq!(show(Decimal::MAX.checked_mul(dec("2"))), "None");
    assert_eq!(
        show(dec("10000000000000000000").checked_mul(dec("10000000000000000000"))),
        "None"
    );
    assert_eq!(
        show(dec("9999999999999999999").checked_mul(dec("9999999999999999999"))),
        "99999999999999999980000000000000000001"
    );
    // Scale 20 + 20 > 38.
    let tiny = dec("0.00000000000000000001");
    assert_eq!(show(tiny.checked_mul(tiny)), "None");
    // 19 + 19 = 38 is fine.
    let small = dec("0.0000000000000000001");
    assert_eq!(
        show(small.checked_mul(small)),
        format!("0.{}1", "0".repeat(37))
    );
    // Operands above 64 bits.
    assert_eq!(
        show(dec("123456789012345678901234567890").checked_mul(dec("1000000"))),
        "123456789012345678901234567890000000"
    );
    assert_eq!(
        show(dec("123456789012345678901234567890").checked_mul(dec("10000000000"))),
        "None"
    );
}

#[test]
fn rounded_product_vat() {
    let net = dec("2.50");
    let rate = dec("0.05");
    let round = |mode| show(net.checked_mul_round(rate, 2, mode));
    assert_eq!(round(RoundingMode::HalfEven), "0.12");
    assert_eq!(round(RoundingMode::HalfAwayFromZero), "0.13");
    assert_eq!(round(RoundingMode::HalfTowardZero), "0.12");
    assert_eq!(round(RoundingMode::AwayFromZero), "0.13");
    assert_eq!(round(RoundingMode::TowardZero), "0.12");
    assert_eq!(round(RoundingMode::Ceiling), "0.13");
    assert_eq!(round(RoundingMode::Floor), "0.12");
    assert_eq!(
        show(net.checked_mul_round(rate, 4, RoundingMode::HalfEven)),
        "0.1250"
    );
    assert_eq!(
        show(net.checked_mul_round(rate, 6, RoundingMode::HalfEven)),
        "0.125000"
    );
    assert_eq!(
        show(net.checked_mul_round(rate, 39, RoundingMode::HalfEven)),
        "None"
    );
    // A large padding that overflows.
    assert_eq!(
        show(Decimal::MAX.checked_mul_round(Decimal::ONE, 1, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(Decimal::MAX.checked_mul_round(dec("1.5"), 0, RoundingMode::HalfEven)),
        "None"
    );
    // The product is one digit short of the limit and rounds to one over it.
    assert_eq!(
        show(
            dec("99999999999999999999999999999999999999").checked_mul_round(
                dec("0.99999999999999999999999999999999999999"),
                0,
                RoundingMode::HalfEven
            )
        ),
        "99999999999999999999999999999999999998"
    );
    // Scales beyond 38 in the exact product are fine when the result scale is small.
    let tiny = dec("0.00000000000000000001");
    assert_eq!(
        show(tiny.checked_mul_round(tiny, 38, RoundingMode::HalfEven)),
        format!("0.{}", "0".repeat(38))
    );
    assert_eq!(
        show(tiny.checked_mul_round(tiny, 38, RoundingMode::AwayFromZero)),
        format!("0.{}1", "0".repeat(37))
    );
    assert_eq!(
        show(dec("-3").checked_mul_round(dec("0.5"), 0, RoundingMode::HalfEven)),
        "-2"
    );
    assert_eq!(
        show(dec("-3").checked_mul_round(dec("0.5"), 0, RoundingMode::HalfAwayFromZero)),
        "-2"
    );
    assert_eq!(
        show(dec("-3").checked_mul_round(dec("0.5"), 0, RoundingMode::HalfTowardZero)),
        "-1"
    );
}

#[test]
fn div_round_basics() {
    let three = dec("3");
    let hundred = dec("100.00");
    assert_eq!(
        show(hundred.checked_div_round(three, 2, RoundingMode::HalfEven)),
        "33.33"
    );
    assert_eq!(
        show(hundred.checked_div_round(three, 2, RoundingMode::AwayFromZero)),
        "33.34"
    );
    assert_eq!(
        show(hundred.checked_div_round(three, 0, RoundingMode::HalfEven)),
        "33"
    );
    assert_eq!(
        show(hundred.checked_div_round(three, 4, RoundingMode::HalfEven)),
        "33.3333"
    );
    assert_eq!(
        show(dec("2").checked_div_round(three, 4, RoundingMode::HalfEven)),
        "0.6667"
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("8"), 2, RoundingMode::HalfEven)),
        "0.12"
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("8"), 2, RoundingMode::HalfAwayFromZero)),
        "0.13"
    );
    assert_eq!(
        show(dec("-1").checked_div_round(dec("8"), 2, RoundingMode::HalfAwayFromZero)),
        "-0.13"
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("-8"), 2, RoundingMode::HalfAwayFromZero)),
        "-0.13"
    );
    assert_eq!(
        show(dec("-1").checked_div_round(dec("-8"), 2, RoundingMode::HalfAwayFromZero)),
        "0.13"
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("-3"), 0, RoundingMode::Ceiling)),
        "0"
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("-3"), 0, RoundingMode::Floor)),
        "-1"
    );
    assert_eq!(
        show(dec("0").checked_div_round(dec("7"), 3, RoundingMode::HalfEven)),
        "0.000"
    );
    assert_eq!(
        show(dec("0.00").checked_div_round(dec("-7"), 0, RoundingMode::Floor)),
        "0"
    );
    // Zero divisor, bad scale.
    assert_eq!(
        show(hundred.checked_div_round(Decimal::ZERO, 2, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(hundred.checked_div_round(dec("0.00"), 2, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(hundred.checked_div_round(three, 39, RoundingMode::HalfEven)),
        "None"
    );
    // Overflow of the result.
    assert_eq!(
        show(Decimal::MAX.checked_div_round(dec("0.1"), 0, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(Decimal::MAX.checked_div_round(Decimal::ONE, 0, RoundingMode::HalfEven)),
        "9".repeat(38)
    );
    assert_eq!(
        show(Decimal::MAX.checked_div_round(Decimal::ONE, 1, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(Decimal::MIN.checked_div_round(dec("-1"), 0, RoundingMode::Floor)),
        "9".repeat(38)
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("3"), 38, RoundingMode::HalfEven)),
        format!("0.{}", "3".repeat(38))
    );
    assert_eq!(
        show(dec("2").checked_div_round(dec("3"), 38, RoundingMode::HalfEven)),
        format!("0.{}7", "6".repeat(37))
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec("3"), 38, RoundingMode::Ceiling)),
        format!("0.{}4", "3".repeat(37))
    );
    // Rounding carries to a new digit that is still in range, and one that is not.
    assert_eq!(
        show(
            dec("99999999999999999999999999999999999999").checked_div_round(
                dec("10"),
                0,
                RoundingMode::HalfEven
            )
        ),
        "10000000000000000000000000000000000000"
    );
    assert_eq!(
        show(dec("0.999").checked_div_round(Decimal::ONE, 2, RoundingMode::HalfEven)),
        "1.00"
    );
    // A divisor with a larger scale than the dividend plus the result scale.
    let third_of_tiny = format!("0.{}3", "0".repeat(36));
    assert_eq!(
        show(dec("1").checked_div_round(dec(&third_of_tiny), 0, RoundingMode::HalfEven)),
        "3".repeat(37)
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec(&third_of_tiny), 1, RoundingMode::HalfEven)),
        format!("{}.3", "3".repeat(37))
    );
    assert_eq!(
        show(dec("1").checked_div_round(dec(&third_of_tiny), 2, RoundingMode::HalfEven)),
        "None"
    );
    // A dividend with a large scale against a divisor with a small one.
    let seven_tiny = dec(&format!("0.{}7", "0".repeat(37)));
    assert_eq!(
        show(seven_tiny.checked_div_round(dec("7"), 38, RoundingMode::HalfEven)),
        format!("0.{}1", "0".repeat(37))
    );
    assert_eq!(
        show(seven_tiny.checked_div_round(dec("7"), 37, RoundingMode::HalfEven)),
        format!("0.{}", "0".repeat(37))
    );
    assert_eq!(
        show(seven_tiny.checked_div_round(dec("7"), 37, RoundingMode::AwayFromZero)),
        format!("0.{}1", "0".repeat(36))
    );
}

#[test]
fn sum_is_exact_and_order_free() {
    let items = ["19.99", "0.01", "100.00"].map(dec);
    assert_eq!(show(Decimal::checked_sum(items)), "120.00");
    assert_eq!(show(Decimal::checked_sum(std::iter::empty())), "0");
    assert_eq!(show(Decimal::checked_sum([dec("0.5")])), "0.5");
    assert_eq!(
        show(Decimal::checked_sum([dec("1"), dec("2.50"), dec("-0.125")])),
        "3.375"
    );
    assert_eq!(show(Decimal::checked_sum(["1.5", "-1.5"].map(dec))), "0.0");
    let one = Decimal::ONE;
    assert_eq!(
        show(Decimal::checked_sum([Decimal::MAX, one, -one])),
        "9".repeat(38)
    );
    assert_eq!(
        show(Decimal::checked_sum([Decimal::MAX, -one, one])),
        "9".repeat(38)
    );
    assert_eq!(
        show(Decimal::checked_sum([one, Decimal::MAX, -one])),
        "9".repeat(38)
    );
    assert_eq!(
        show(Decimal::checked_sum([-one, one, Decimal::MAX])),
        "9".repeat(38)
    );
    assert_eq!(show(Decimal::checked_sum([Decimal::MAX, one])), "None");
    assert_eq!(show(Decimal::checked_sum([Decimal::MIN, -one])), "None");
    // Many large items that cancel overflow every partial 256-bit sum.
    let fifty_tiny = format!("0.{}50", "0".repeat(36));
    let mut many = Vec::new();
    for _ in 0..50 {
        many.push(Decimal::MAX);
        many.push(dec("0.00000000000000000000000000000000000001"));
    }
    for _ in 0..50 {
        many.push(Decimal::MIN);
    }
    assert_eq!(
        show(Decimal::checked_sum(many.iter().copied())),
        fifty_tiny.as_str()
    );
    many.reverse();
    assert_eq!(
        show(Decimal::checked_sum(many.iter().copied())),
        fifty_tiny.as_str()
    );
    // Items at the largest scale keep their digits.
    assert_eq!(
        show(Decimal::checked_sum([
            dec("0.5"),
            dec("0.00000000000000000000000000000000000001")
        ])),
        format!("0.5{}1", "0".repeat(36))
    );
    assert_eq!(
        show(Decimal::checked_sum([
            dec("10"),
            dec("0.00000000000000000000000000000000000001")
        ])),
        "None"
    );
}

// ---------------------------------------------------------------- rounding

#[test]
fn round_dp_rescale_and_exact() {
    let price = dec("19.995");
    assert_eq!(
        price.round_dp(2, RoundingMode::HalfEven).to_string(),
        "20.00"
    );
    assert_eq!(
        price.round_dp(2, RoundingMode::TowardZero).to_string(),
        "19.99"
    );
    assert_eq!(
        price.round_dp(5, RoundingMode::HalfEven).to_string(),
        "19.995",
        "never pads"
    );
    assert_eq!(price.round_dp(3, RoundingMode::HalfEven), price);
    assert!(price
        .round_dp(3, RoundingMode::HalfEven)
        .is_identical(price));
    assert_eq!(price.round_dp(0, RoundingMode::HalfEven).to_string(), "20");
    assert_eq!(
        dec("-0.004")
            .round_dp(2, RoundingMode::HalfEven)
            .to_string(),
        "0.00"
    );
    assert_eq!(
        dec("-0.004").round_dp(2, RoundingMode::Floor).to_string(),
        "-0.01"
    );
    assert_eq!(
        dec("0.004").round_dp(2, RoundingMode::Ceiling).to_string(),
        "0.01"
    );
    assert_eq!(
        dec("99999999999999999999999999999999999999").round_dp(0, RoundingMode::Floor),
        Decimal::MAX
    );
    assert_eq!(
        dec(&format!("{}.99", "9".repeat(36)))
            .round_dp(1, RoundingMode::HalfEven)
            .to_string(),
        format!("1{}.0", "0".repeat(36))
    );

    // rescale pads or rounds.
    assert_eq!(
        show(dec("19.9").rescale(2, RoundingMode::HalfEven)),
        "19.90"
    );
    assert_eq!(show(dec("19.9").rescale(0, RoundingMode::HalfEven)), "20");
    assert_eq!(show(dec("19.9").rescale(1, RoundingMode::Floor)), "19.9");
    assert_eq!(
        show(Decimal::MAX.rescale(1, RoundingMode::HalfEven)),
        "None"
    );
    assert_eq!(
        show(dec("1").rescale(37, RoundingMode::HalfEven)),
        format!("1.{}", "0".repeat(37))
    );
    assert_eq!(show(dec("1").rescale(38, RoundingMode::HalfEven)), "None");
    assert_eq!(show(dec("10").rescale(37, RoundingMode::HalfEven)), "None");
    assert_eq!(show(dec("1").rescale(39, RoundingMode::HalfEven)), "None");
    assert_eq!(show(dec("0").rescale(5, RoundingMode::HalfEven)), "0.00000");
    assert_eq!(
        show(dec("-1.5").rescale(0, RoundingMode::HalfAwayFromZero)),
        "-2"
    );

    // rescale_exact is Java's UNNECESSARY.
    assert_eq!(show(dec("19.900").rescale_exact(2)), "19.90");
    assert_eq!(show(dec("19.900").rescale_exact(1)), "19.9");
    assert_eq!(show(dec("19.900").rescale_exact(0)), "None");
    assert_eq!(show(dec("20.000").rescale_exact(0)), "20");
    assert_eq!(show(dec("19.9").rescale_exact(4)), "19.9000");
    assert_eq!(show(Decimal::MAX.rescale_exact(1)), "None");
    assert_eq!(show(dec("1").rescale_exact(39)), "None");
    assert_eq!(show(dec("-5.50").rescale_exact(1)), "-5.5");
    assert_eq!(show(dec("0.00").rescale_exact(0)), "0");

    // to_minor_units, for payment APIs.
    assert_eq!(
        dec("19.999").to_minor_units(2, RoundingMode::HalfEven),
        Some(2000)
    );
    assert_eq!(
        dec("19.999").to_minor_units(2, RoundingMode::TowardZero),
        Some(1999)
    );
    assert_eq!(
        dec("19.99").to_minor_units(2, RoundingMode::HalfEven),
        Some(1999)
    );
    assert_eq!(
        dec("19.9").to_minor_units(2, RoundingMode::HalfEven),
        Some(1990)
    );
    assert_eq!(
        dec("-19.99").to_minor_units(2, RoundingMode::HalfEven),
        Some(-1999)
    );
    assert_eq!(dec("1").to_minor_units(0, RoundingMode::HalfEven), Some(1));
    assert_eq!(
        dec("92233720368547758.07").to_minor_units(2, RoundingMode::HalfEven),
        Some(i64::MAX)
    );
    assert_eq!(
        dec("92233720368547758.08").to_minor_units(2, RoundingMode::HalfEven),
        None
    );
    assert_eq!(
        dec("-92233720368547758.08").to_minor_units(2, RoundingMode::HalfEven),
        Some(i64::MIN)
    );
    assert_eq!(dec("1").to_minor_units(39, RoundingMode::HalfEven), None);
    assert_eq!(
        Decimal::from_minor_units(1999, 2)
            .unwrap()
            .to_minor_units(2, RoundingMode::HalfEven),
        Some(1999)
    );
}

/// Java's `RoundingMode` documentation table, plus the half cases around zero.
/// Columns: input, then `UP`, `DOWN`, `CEILING`, `FLOOR`, `HALF_UP`, `HALF_DOWN`, `HALF_EVEN`.
const JAVA_TABLE: &[(&str, [i64; 7])] = &[
    ("5.5", [6, 5, 6, 5, 6, 5, 6]),
    ("2.5", [3, 2, 3, 2, 3, 2, 2]),
    ("1.6", [2, 1, 2, 1, 2, 2, 2]),
    ("1.1", [2, 1, 2, 1, 1, 1, 1]),
    ("1.0", [1, 1, 1, 1, 1, 1, 1]),
    ("-1.0", [-1, -1, -1, -1, -1, -1, -1]),
    ("-1.1", [-2, -1, -1, -2, -1, -1, -1]),
    ("-1.6", [-2, -1, -1, -2, -2, -2, -2]),
    ("-2.5", [-3, -2, -2, -3, -3, -2, -2]),
    ("-5.5", [-6, -5, -5, -6, -6, -5, -6]),
    ("1.5", [2, 1, 2, 1, 2, 1, 2]),
    ("0.5", [1, 0, 1, 0, 1, 0, 0]),
    ("-0.5", [-1, 0, 0, -1, -1, 0, 0]),
    ("-1.5", [-2, -1, -1, -2, -2, -1, -2]),
    ("0.4", [1, 0, 1, 0, 0, 0, 0]),
    ("-0.4", [-1, 0, 0, -1, 0, 0, 0]),
    ("0.6", [1, 0, 1, 0, 1, 1, 1]),
    ("-0.6", [-1, 0, 0, -1, -1, -1, -1]),
    ("0.0", [0, 0, 0, 0, 0, 0, 0]),
    ("3.5", [4, 3, 4, 3, 4, 3, 4]),
    ("-3.5", [-4, -3, -3, -4, -4, -3, -4]),
];

/// The table's mode order: `UP`, `DOWN`, `CEILING`, `FLOOR`, `HALF_UP`, `HALF_DOWN`, `HALF_EVEN`.
const JAVA_MODES: [RoundingMode; 7] = [
    RoundingMode::AwayFromZero,
    RoundingMode::TowardZero,
    RoundingMode::Ceiling,
    RoundingMode::Floor,
    RoundingMode::HalfAwayFromZero,
    RoundingMode::HalfTowardZero,
    RoundingMode::HalfEven,
];

#[test]
fn java_rounding_table_through_every_code_path() {
    for &(text, expected) in JAVA_TABLE {
        let value = dec(text);
        for (mode, want) in JAVA_MODES.into_iter().zip(expected) {
            let ctx = format!("{text} {mode:?}");
            let want_text = want.to_string();
            // round_dp and rescale (scale 1 down to 0).
            assert_eq!(
                value.round_dp(0, mode).to_string(),
                want_text,
                "round_dp {ctx}"
            );
            assert_eq!(show(value.rescale(0, mode)), want_text, "rescale {ctx}");
            assert_eq!(
                value.to_minor_units(0, mode),
                Some(want),
                "minor units {ctx}"
            );
            // Display with precision rounds half to even only.
            if mode == RoundingMode::HalfEven {
                assert_eq!(format!("{value:.0}"), want_text, "Display {ctx}");
            }
            // mul_round: x * 1 and x * -1 * -1, rounded to scale 0.
            assert_eq!(
                show(value.checked_mul_round(Decimal::ONE, 0, mode)),
                want_text,
                "mul_round {ctx}"
            );
            assert_eq!(
                show((-value).checked_mul_round(dec("-1"), 0, mode)),
                want_text,
                "mul_round negated {ctx}"
            );
            // div_round, dividend scale above result scale + divisor scale (wide branch).
            assert_eq!(
                show(value.checked_div_round(Decimal::ONE, 0, mode)),
                want_text,
                "div wide {ctx}"
            );
            // div_round, remainder branch: value * 10 over 10 at scale 0 (an integer over 10).
            let tenfold = value
                .checked_mul(dec("10"))
                .unwrap()
                .rescale(0, RoundingMode::TowardZero)
                .unwrap();
            assert_eq!(
                show(tenfold.checked_div_round(dec("10"), 0, mode)),
                want_text,
                "div narrow {ctx}"
            );
            // Negative divisor.
            assert_eq!(
                show((-value).checked_div_round(dec("-1"), 0, mode)),
                want_text,
                "div neg {ctx}"
            );

            // The same value scaled up, so the dropped digits are not at position one.
            let wide = value.rescale(6, RoundingMode::TowardZero).unwrap();
            assert_eq!(
                show(wide.rescale(0, mode)),
                want_text,
                "rescale from scale 6 {ctx}"
            );
            assert_eq!(
                show(wide.checked_div_round(Decimal::ONE, 0, mode)),
                want_text,
                "div from scale 6 {ctx}"
            );
        }
    }
}

#[test]
fn java_table_with_a_divisor_that_is_not_one() {
    // value / 2 for 2*value in the table, and value / -4 for 4*value.
    for &(text, expected) in JAVA_TABLE {
        let value = dec(text);
        for (mode, want) in JAVA_MODES.into_iter().zip(expected) {
            let doubled = value.checked_mul(dec("2")).unwrap();
            assert_eq!(
                show(doubled.checked_div_round(dec("2"), 0, mode)),
                want.to_string(),
                "{text} / 2 {mode:?}"
            );
            let quadrupled = value.checked_mul(dec("-4")).unwrap();
            assert_eq!(
                show(quadrupled.checked_div_round(dec("-4"), 0, mode)),
                want.to_string(),
                "{text} / -4 {mode:?}"
            );
            // A divisor with a scale: x / 0.5 * 0.5 shape.
            let half_scaled = value.checked_mul(dec("0.5")).unwrap();
            assert_eq!(
                show(half_scaled.checked_div_round(dec("0.5"), 0, mode)),
                want.to_string(),
                "{text} / 0.5 {mode:?}"
            );
        }
    }
}

#[test]
fn ties_at_every_scale() {
    // A value with k fraction digits whose last digit is 5, rounded to scale k - 1:
    // the tie sits at the last dropped digit, whatever k is. `n` is the kept
    // part, even or odd, so HALF_EVEN has both neighbours to choose from.
    for k in 1..=38_u32 {
        let even = 2 * 10_i128.pow((k - 1).min(36));
        for n in [even, even + 1] {
            let odd = n % 2 == 1;
            for negative in [false, true] {
                let sign = if negative { -1 } else { 1 };
                let make =
                    |mantissa: i128, scale: u32| Decimal::new(sign * mantissa, scale).unwrap();
                let tie = make(10 * n + 5, k);
                let floor = make(n, k - 1);
                let ceil = make(n + 1, k - 1);
                // `toward` is the neighbour closer to zero, `away` the other one.
                let (toward, away) = (floor, ceil);
                let expected = [
                    (RoundingMode::HalfEven, if odd { away } else { toward }),
                    (RoundingMode::HalfAwayFromZero, away),
                    (RoundingMode::HalfTowardZero, toward),
                    (RoundingMode::AwayFromZero, away),
                    (RoundingMode::TowardZero, toward),
                    (RoundingMode::Ceiling, if negative { toward } else { away }),
                    (RoundingMode::Floor, if negative { away } else { toward }),
                ];
                let context = format!("k={k} n={n} negative={negative}");
                for (mode, want) in expected {
                    assert_eq!(
                        tie.round_dp(k - 1, mode),
                        want,
                        "round_dp {mode:?} {context}"
                    );
                    assert_eq!(
                        tie.checked_mul_round(Decimal::ONE, k - 1, mode),
                        Some(want),
                        "mul_round {mode:?} {context}"
                    );
                    assert_eq!(
                        tie.checked_div_round(Decimal::ONE, k - 1, mode),
                        Some(want),
                        "div_round {mode:?} {context}"
                    );
                    assert_eq!(
                        tie.rescale(k - 1, mode),
                        Some(want),
                        "rescale {mode:?} {context}"
                    );
                }
                // One unit below and above the tie: every half mode agrees.
                let below = make(10 * n + 4, k);
                let above = make(10 * n + 6, k);
                for mode in [
                    RoundingMode::HalfEven,
                    RoundingMode::HalfAwayFromZero,
                    RoundingMode::HalfTowardZero,
                ] {
                    assert_eq!(
                        below.round_dp(k - 1, mode),
                        toward,
                        "below {mode:?} {context}"
                    );
                    assert_eq!(
                        above.round_dp(k - 1, mode),
                        away,
                        "above {mode:?} {context}"
                    );
                    assert_eq!(
                        below.checked_div_round(Decimal::ONE, k - 1, mode),
                        Some(toward)
                    );
                    assert_eq!(
                        above.checked_div_round(Decimal::ONE, k - 1, mode),
                        Some(away)
                    );
                }
            }
        }
    }
}

#[test]
fn ties_in_the_division_remainder_branch() {
    // An integer m = 10n + 5 over 10: the remainder is exactly half the divisor.
    for digits in 1..=37_u32 {
        let even = 2 * 10_i128.pow(digits - 1);
        for n in [even, even + 1] {
            let odd = n % 2 == 1;
            for negative in [false, true] {
                let sign = if negative { -1 } else { 1 };
                let dividend = Decimal::new(sign * (10 * n + 5), 0).unwrap();
                let (toward, away) = (
                    Decimal::new(sign * n, 0).unwrap(),
                    Decimal::new(sign * (n + 1), 0).unwrap(),
                );
                let ten = dec("10");
                assert_eq!(
                    dividend.checked_div_round(ten, 0, RoundingMode::HalfEven),
                    Some(if odd { away } else { toward })
                );
                assert_eq!(
                    dividend.checked_div_round(ten, 0, RoundingMode::HalfAwayFromZero),
                    Some(away)
                );
                assert_eq!(
                    dividend.checked_div_round(ten, 0, RoundingMode::HalfTowardZero),
                    Some(toward)
                );
                assert_eq!(
                    dividend.checked_div_round(-ten, 0, RoundingMode::HalfAwayFromZero),
                    Some(-away)
                );
            }
        }
    }
}

#[test]
fn rounding_at_the_38_digit_boundary() {
    let nines = |count: usize| "9".repeat(count);
    let power = |zeros: usize| format!("1{}", "0".repeat(zeros));
    // 37 nines and a trailing .5: HALF_EVEN goes to the even neighbour 10^37 (38 digits).
    let tie = dec(&format!("{}.5", nines(37)));
    assert_eq!(
        tie.round_dp(0, RoundingMode::HalfEven).to_string(),
        power(37)
    );
    assert_eq!(
        tie.round_dp(0, RoundingMode::HalfTowardZero).to_string(),
        nines(37)
    );
    assert_eq!(
        tie.round_dp(0, RoundingMode::HalfAwayFromZero).to_string(),
        power(37)
    );
    let negative = -tie;
    assert_eq!(
        negative.round_dp(0, RoundingMode::HalfEven).to_string(),
        format!("-{}", power(37))
    );
    assert_eq!(
        negative.round_dp(0, RoundingMode::Ceiling).to_string(),
        format!("-{}", nines(37))
    );
    // Rounding up that carries into the 38th digit.
    let big = dec(&format!("{}.95", nines(36)));
    assert_eq!(
        show(big.checked_mul_round(Decimal::ONE, 1, RoundingMode::HalfAwayFromZero)),
        format!("{}.0", power(36))
    );
    assert_eq!(
        show(big.checked_div_round(Decimal::ONE, 1, RoundingMode::HalfAwayFromZero)),
        format!("{}.0", power(36))
    );
    // Results that land exactly on 10^38 do not fit, in every mode.
    let near_one = dec("0.99999999999999999999999999999999999999");
    for mode in ALL_MODES {
        assert_eq!(
            Decimal::MAX.checked_div_round(near_one, 0, mode),
            None,
            "{mode:?}"
        );
        assert_eq!(Decimal::MAX.checked_mul_round(Decimal::ONE, 1, mode), None);
        assert_eq!(Decimal::MAX.checked_div_round(Decimal::ONE, 1, mode), None);
        assert_eq!(
            Decimal::MAX.checked_mul_round(Decimal::ONE, 0, mode),
            Some(Decimal::MAX)
        );
    }
    // 99..9 * 0.99..9 = 10^38 - 2 + 10^-38 at scale 0.
    assert_eq!(
        show(Decimal::MAX.checked_mul_round(near_one, 0, RoundingMode::HalfEven)),
        format!("{}8", nines(37))
    );
}
#[test]
fn every_mode_is_deterministic_on_zero_and_exact_values() {
    for mode in ALL_MODES {
        for text in ["0", "0.00", "5", "-5.00", "2.50", "-0.5"] {
            let value = dec(text);
            // Exact at the target scale: no mode changes the digits.
            assert_eq!(value.round_dp(value.scale(), mode), value);
            assert_eq!(show(value.rescale(value.scale(), mode)), value.to_string());
        }
        assert_eq!(dec("2.50").round_dp(1, mode).to_string(), "2.5", "{mode:?}");
        assert_eq!(
            dec("-2.50").round_dp(1, mode).to_string(),
            "-2.5",
            "{mode:?}"
        );
        assert_eq!(dec("5.000").round_dp(0, mode).to_string(), "5", "{mode:?}");
    }
}

/// The example of the README's "Exact decimals for money", kept in step with it.
#[test]
fn readme_example() -> Result<(), DecimalError> {
    struct Payment {
        id: &'static str,
        currency: &'static str,
        amount: Decimal,
        fee: Option<Decimal>,
    }

    let payment = Payment {
        id: "p-1",
        currency: "EUR",
        amount: "1999.90".parse()?,
        fee: Some("0.50".parse()?),
    };
    assert_eq!((payment.id, payment.currency), ("p-1", "EUR"));
    assert_eq!(payment.amount.to_string(), "1999.90");
    assert_eq!(payment.amount, "1999.9".parse()?);
    assert!(!payment.amount.is_identical("1999.9".parse()?));
    let charged = payment.amount.checked_add(payment.fee.unwrap_or_default());
    assert_eq!(charged.unwrap().to_string(), "2000.40");

    let items = ["19.99", "0.01", "100.00"].map(|s| s.parse::<Decimal>().unwrap());
    let total = Decimal::checked_sum(items).expect("overflow");
    assert_eq!(total.to_string(), "120.00");
    assert_eq!(
        total.to_minor_units(2, RoundingMode::HalfEven),
        Some(12_000)
    );

    let net: Decimal = "2.50".parse()?;
    let rate: Decimal = "0.05".parse()?;
    assert_eq!(net.checked_mul(rate).unwrap().to_string(), "0.1250");
    let vat = net
        .checked_mul_round(rate, 2, RoundingMode::HalfEven)
        .unwrap();
    assert_eq!(vat.to_string(), "0.12");
    let vat_up = net
        .checked_mul_round(rate, 2, RoundingMode::HalfAwayFromZero)
        .unwrap();
    assert_eq!(vat_up.to_string(), "0.13");
    assert_eq!(net.checked_add(vat).unwrap().to_string(), "2.62");

    let share = total.checked_div_round("3".parse()?, 2, RoundingMode::HalfEven);
    assert_eq!(share.unwrap().to_string(), "40.00");
    Ok(())
}

/// The README's table of rounding modes: 2.5, -2.5, 1.6 and 1.1 to a whole number.
#[test]
fn readme_rounding_table() {
    let rows: [(RoundingMode, [&str; 4]); 7] = [
        (RoundingMode::HalfEven, ["2", "-2", "2", "1"]),
        (RoundingMode::HalfAwayFromZero, ["3", "-3", "2", "1"]),
        (RoundingMode::HalfTowardZero, ["2", "-2", "2", "1"]),
        (RoundingMode::AwayFromZero, ["3", "-3", "2", "2"]),
        (RoundingMode::TowardZero, ["2", "-2", "1", "1"]),
        (RoundingMode::Ceiling, ["3", "-2", "2", "2"]),
        (RoundingMode::Floor, ["2", "-3", "1", "1"]),
    ];
    for (mode, expected) in rows {
        for (input, want) in ["2.5", "-2.5", "1.6", "1.1"].into_iter().zip(expected) {
            assert_eq!(
                dec(input).round_dp(0, mode).to_string(),
                want,
                "{input} {mode:?}"
            );
        }
    }
}
