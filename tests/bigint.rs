//! 128-bit integer helpers, and the out-of-range policy for `Value` and
//! `Number` in the default build. `tests/arbitrary_precision.rs` covers the
//! same inputs with the `arbitrary_precision` feature.

use blazingly_json::{from_str, from_value, to_string, to_value, ErrorCategory, Number, Value};
use serde::de::IntoDeserializer;
use serde::Deserialize;

#[cfg(not(feature = "arbitrary_precision"))]
const U64_MAX_PLUS_ONE: &str = "18446744073709551616";
const I64_MIN_MINUS_ONE: &str = "-9223372036854775809";

#[test]
fn value_and_number_are_still_small() {
    assert_eq!(std::mem::size_of::<Value>(), 32);
}

#[test]
fn as_u128_reads_nonnegative_integers_only() {
    let value: Value = from_str("18446744073709551615").unwrap();
    assert_eq!(value.as_u128(), Some(u128::from(u64::MAX)));
    assert_eq!(
        value.as_number().unwrap().as_u128(),
        Some(u128::from(u64::MAX))
    );
    assert_eq!(from_str::<Value>("0").unwrap().as_u128(), Some(0));
    assert_eq!(from_str::<Value>("-1").unwrap().as_u128(), None);
    assert_eq!(from_str::<Value>("1.5").unwrap().as_u128(), None);
    assert_eq!(from_str::<Value>("-0").unwrap().as_u128(), None);
    assert_eq!(Value::from("1").as_u128(), None);
}

#[test]
fn from_i128_and_from_u128_at_the_64_bit_boundaries() {
    for value in [i128::from(i64::MIN), -1, 0, i128::from(u64::MAX)] {
        let number = Number::from_i128(value).unwrap();
        assert_eq!(number.as_i128(), Some(value));
        assert_eq!(number.to_string(), value.to_string());
    }
    assert!(Number::from_i128(i128::from(u64::MAX)).unwrap().is_u64());
    assert_eq!(
        Number::from_i128(i128::from(i64::MIN)).unwrap().as_i64(),
        Some(i64::MIN)
    );
    assert_eq!(
        Number::from_i128(5).unwrap(),
        Number::from(5_u8),
        "in-range integers have one representation"
    );
    assert_eq!(Number::from_i128(-5).unwrap(), Number::from(-5_i8));
    assert_eq!(
        Number::from_u128(u128::from(u64::MAX)).unwrap().as_u64(),
        Some(u64::MAX)
    );
}

#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn from_i128_and_from_u128_reject_wider_values() {
    assert_eq!(Number::from_i128(i128::from(i64::MIN) - 1), None);
    assert_eq!(Number::from_i128(i128::from(u64::MAX) + 1), None);
    assert_eq!(Number::from_u128(u128::from(u64::MAX) + 1), None);
}

#[test]
fn number_from_str_accepts_exactly_one_json_number() {
    let number: Number = "12".parse().unwrap();
    assert_eq!(number, Number::from(12_u8));
    assert_eq!("-5".parse::<Number>().unwrap().as_i64(), Some(-5));
    assert_eq!(
        "18446744073709551615".parse::<Number>().unwrap().as_u64(),
        Some(u64::MAX)
    );
    let zero: Number = "-0".parse().unwrap();
    assert!(zero.is_f64());
    assert_eq!(zero.as_f64().map(f64::to_bits), Some((-0.0_f64).to_bits()));
    assert!("1e2".parse::<Number>().unwrap().is_f64());
    assert_eq!("2.5E-1".parse::<Number>().unwrap().as_f64(), Some(0.25));

    for (text, category) in [
        ("01", ErrorCategory::Syntax),
        ("1.", ErrorCategory::Eof),
        ("NaN", ErrorCategory::Syntax),
        ("", ErrorCategory::Eof),
        (" 1", ErrorCategory::Syntax),
        ("1 ", ErrorCategory::Syntax),
        ("1,", ErrorCategory::Syntax),
        ("+1", ErrorCategory::Syntax),
        ("\"1\"", ErrorCategory::Syntax),
        ("-", ErrorCategory::Eof),
        #[cfg(not(feature = "arbitrary_precision"))]
        ("1e400", ErrorCategory::Data),
    ] {
        let error = text.parse::<Number>().unwrap_err();
        assert_eq!(error.category(), category, "{text:?}: {error}");
    }
}

#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn oversized_integers_are_a_located_data_error() {
    for text in [U64_MAX_PLUS_ONE, I64_MIN_MINUS_ONE, "100000000000000000000"] {
        for error in [
            from_str::<Value>(text).unwrap_err(),
            from_str::<Number>(text).unwrap_err(),
            text.parse::<Number>().unwrap_err(),
        ] {
            assert_eq!(error.category(), ErrorCategory::Data, "{text}");
            assert_eq!(
                error.to_string(),
                format!("integer is out of range at line 1 column {}", text.len())
            );
            assert_eq!(error.byte_offset(), Some(text.len()));
        }
    }
    let nested = from_str::<Value>(&format!("[1,{U64_MAX_PLUS_ONE}]")).unwrap_err();
    assert_eq!(nested.category(), ErrorCategory::Data);
    assert_eq!(nested.byte_offset(), Some(3 + U64_MAX_PLUS_ONE.len()));
}

#[test]
fn typed_128_bit_integers_are_unchanged() {
    let max = u128::MAX.to_string();
    assert_eq!(from_str::<u128>(&max).unwrap(), u128::MAX);
    assert_eq!(from_str::<i128>(&i128::MIN.to_string()).unwrap(), i128::MIN);
    assert_eq!(
        from_str::<i128>(I64_MIN_MINUS_ONE).unwrap(),
        i128::from(i64::MIN) - 1
    );
    assert_eq!(to_string(&u128::MAX).unwrap(), max);
    assert_eq!(to_string(&i128::MIN).unwrap(), i128::MIN.to_string());
    assert_eq!(
        from_str::<u128>(&format!("{max}0")).unwrap_err().category(),
        ErrorCategory::Data
    );
}

#[test]
fn value_visitors_take_128_bit_integers_in_the_64_bit_range() {
    let value =
        Value::deserialize(5_i128.into_deserializer()).map_err(|e: serde::de::value::Error| e);
    assert_eq!(value.unwrap(), Value::from(5_u8));
    let value =
        Value::deserialize((-5_i128).into_deserializer()).map_err(|e: serde::de::value::Error| e);
    assert_eq!(value.unwrap(), Value::from(-5_i8));
    let value = Value::deserialize(u128::from(u64::MAX).into_deserializer())
        .map_err(|e: serde::de::value::Error| e);
    assert_eq!(value.unwrap(), Value::from(u64::MAX));
    let number = Number::deserialize(i128::from(i64::MIN).into_deserializer())
        .map_err(|e: serde::de::value::Error| e);
    assert_eq!(number.unwrap().as_i64(), Some(i64::MIN));
}

#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn value_visitors_reject_wider_128_bit_integers() {
    let big = i128::from(u64::MAX) + 1;
    let error: serde::de::value::Error = Value::deserialize(big.into_deserializer()).unwrap_err();
    assert!(
        error.to_string().contains("integer is out of range"),
        "{error}"
    );
    let error: serde::de::value::Error =
        Number::deserialize(u128::MAX.into_deserializer()).unwrap_err();
    assert!(
        error.to_string().contains("integer is out of range"),
        "{error}"
    );
}

#[test]
fn to_value_and_from_value_with_128_bit_integers() {
    assert_eq!(to_value(5_i128).unwrap(), Value::from(5_u8));
    assert_eq!(
        to_value(u128::from(u64::MAX)).unwrap(),
        Value::from(u64::MAX)
    );
    #[cfg(not(feature = "arbitrary_precision"))]
    {
        assert!(to_value(u128::MAX).is_err());
        assert!(to_value(i128::MIN).is_err());
    }

    assert_eq!(
        from_value::<u128>(Value::from(u64::MAX)).unwrap(),
        u128::from(u64::MAX)
    );
    assert!(from_value::<u128>(Value::from(-1_i8)).is_err());
    assert!(from_value::<u128>(Value::from(1.5)).is_err());
    assert_eq!(from_value::<i128>(Value::from(-1_i8)).unwrap(), -1);
}

#[test]
fn number_is_clone() {
    let number: Number = "1.5".parse().unwrap();
    let copy = number.clone();
    assert_eq!(number, copy);
}
