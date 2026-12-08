//! Big integers: 128-bit helpers, and integers outside `i64`/`u64` kept
//! exactly in `Value`, `Number` and `Document` in every build.
//! `tests/arbitrary_precision.rs` covers the `arbitrary_precision` feature.
// Exact float results and rounding casts are intended: the values are exactly
// representable, or the cast is the oracle for rounding.
#![allow(clippy::float_cmp, clippy::cast_precision_loss)]

use blazingly_json::{from_str, from_value, to_string, to_value, ErrorCategory, Number, Value};
use serde::de::IntoDeserializer;
use serde::Deserialize;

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

#[test]
fn from_i128_and_from_u128_accept_every_value() {
    for value in [
        i128::MIN,
        i128::from(i64::MIN) - 1,
        i128::from(u64::MAX) + 1,
        i128::MAX,
    ] {
        let number = Number::from_i128(value).unwrap();
        assert_eq!(number, Number::from(value));
        assert_eq!(number.as_i128(), Some(value));
        assert_eq!(number.as_u128(), u128::try_from(value).ok());
        assert_eq!(number.as_i64(), None);
        assert_eq!(number.as_u64(), None);
        assert!(!number.is_f64() && !number.is_i64() && !number.is_u64());
        assert_eq!(number.to_string(), value.to_string());
        assert_eq!(number.as_str(), value.to_string());
        assert_eq!(to_string(&number).unwrap(), value.to_string());
        assert_eq!(Value::from(value).as_i128(), Some(value));
        assert_eq!(Value::from(value), Value::Number(number));
    }
    for value in [u128::from(u64::MAX) + 1, u128::MAX] {
        let number = Number::from_u128(value).unwrap();
        assert_eq!(number, Number::from(value));
        assert_eq!(number.as_u128(), Some(value));
        assert_eq!(number.as_i128(), i128::try_from(value).ok());
        assert_eq!(number.to_string(), value.to_string());
        assert_eq!(to_string(&number).unwrap(), value.to_string());
        assert_eq!(Value::from(value).as_u128(), Some(value));
    }
    assert_eq!(
        Number::from_u128(u128::MAX).unwrap().as_f64(),
        Some(u128::MAX as f64)
    );
    // The same integer has one representation, however it is built.
    assert_eq!(
        Number::from_i128(i128::from(u64::MAX) + 1).unwrap(),
        Number::from_u128(u128::from(u64::MAX) + 1).unwrap()
    );
}

#[test]
fn a_number_is_small() {
    // A wide integer sits behind a thin pointer, so a plain number stays two words
    // (with rbitrary_precision a float is kept as text, in a fat pointer).
    #[cfg(not(feature = "arbitrary_precision"))]
    assert_eq!(std::mem::size_of::<Number>(), 16);
    assert!(std::mem::size_of::<Number>() <= 24);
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

/// Since 0.2.1 an integer outside `i64`/`u64` is not an error: it is kept
/// exactly, wherever it appears.
#[test]
fn oversized_integers_are_kept_exactly() {
    for text in [U64_MAX_PLUS_ONE, I64_MIN_MINUS_ONE, "100000000000000000000"] {
        for value in [
            from_str::<Value>(text).unwrap(),
            Value::Number(text.parse::<Number>().unwrap()),
            Value::Number(from_str::<Number>(text).unwrap()),
        ] {
            assert_eq!(value.as_number().unwrap().as_str(), text);
            assert_eq!(to_string(&value).unwrap(), text);
        }
    }
    let nested: Value = from_str(&format!("[1,{U64_MAX_PLUS_ONE}]")).unwrap();
    assert_eq!(nested[1].as_u128(), Some(1 << 64));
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

#[test]
fn value_visitors_accept_wider_128_bit_integers() {
    let value = Value::deserialize(u128::MAX.into_deserializer())
        .map_err(|e: serde::de::value::Error| e)
        .unwrap();
    assert_eq!(value.as_u128(), Some(u128::MAX));
    let value = Value::deserialize(i128::MIN.into_deserializer())
        .map_err(|e: serde::de::value::Error| e)
        .unwrap();
    assert_eq!(value.as_i128(), Some(i128::MIN));
    let number = Number::deserialize(u128::MAX.into_deserializer())
        .map_err(|e: serde::de::value::Error| e)
        .unwrap();
    assert_eq!(number.as_u128(), Some(u128::MAX));
    let number = Number::deserialize(i128::MIN.into_deserializer())
        .map_err(|e: serde::de::value::Error| e)
        .unwrap();
    assert_eq!(number.as_i128(), Some(i128::MIN));
}

#[test]
fn to_value_and_from_value_with_128_bit_integers() {
    assert_eq!(to_value(5_i128).unwrap(), Value::from(5_u8));
    assert_eq!(
        to_value(u128::from(u64::MAX)).unwrap(),
        Value::from(u64::MAX)
    );
    assert_eq!(to_value(u128::MAX).unwrap().as_u128(), Some(u128::MAX));
    assert_eq!(to_value(i128::MIN).unwrap().as_i128(), Some(i128::MIN));
    assert_eq!(
        to_string(&to_value(u128::MAX).unwrap()).unwrap(),
        u128::MAX.to_string()
    );
    assert_eq!(blazingly_json::json!(u128::MAX).as_u128(), Some(u128::MAX));
    let array = blazingly_json::json!([i128::MIN, 1]);
    assert_eq!(array[0].as_i128(), Some(i128::MIN));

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

const TOKEN: &str = "$serde_json::private::Number";
const TWO_POW_200: &str = "1606938044258990275541962092341162602522202993782792835301376";

/// The private number struct with any text, as a foreign type could write it.
struct Forged(&'static str);

impl serde::Serialize for Forged {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut forged = serializer.serialize_struct(TOKEN, 1)?;
        forged.serialize_field(TOKEN, self.0)?;
        forged.end()
    }
}

#[test]
fn a_number_wider_than_128_bits_is_kept_exactly() {
    let number: Number = Number::deserialize(serde::de::value::MapDeserializer::<
        _,
        serde::de::value::Error,
    >::new([(TOKEN, TWO_POW_200)].into_iter()))
    .unwrap();
    assert_eq!(number.as_u128(), None);
    assert_eq!(number.as_i128(), None);
    assert_eq!(number.as_u64(), None);
    assert_eq!(number.as_str(), TWO_POW_200);
    assert_eq!(number.to_string(), TWO_POW_200);
    assert!(!number.is_f64() && !number.is_i64() && !number.is_u64());
    // Correctly rounded on request: 2^200.
    assert_eq!(number.as_f64(), Some(2.0_f64.powi(200)));
    assert_eq!(to_string(&number).unwrap(), TWO_POW_200);
    assert_eq!(
        to_string(&Value::Number(number.clone())).unwrap(),
        TWO_POW_200
    );
    // Equal to itself and to a copy, never to a float.
    assert_eq!(number, number.clone());
    assert_ne!(number, Number::from_f64(2.0_f64.powi(200)).unwrap());
    let back = to_value(&number).unwrap();
    assert_eq!(back, Value::Number(number));

    let negative = format!("-{TWO_POW_200}");
    let number: Number = Number::deserialize(serde::de::value::MapDeserializer::<
        _,
        serde::de::value::Error,
    >::new([(TOKEN, negative.as_str())].into_iter()))
    .unwrap();
    assert_eq!(number.as_str(), negative);
    assert_eq!(number.as_f64(), Some(-(2.0_f64.powi(200))));
    assert_eq!(to_string(&number).unwrap(), negative);
}

#[test]
fn an_integer_beyond_f64_has_no_f64() {
    let digits = "1".repeat(400);
    let number: Number = Number::deserialize(serde::de::value::MapDeserializer::<
        _,
        serde::de::value::Error,
    >::new([(TOKEN, digits.as_str())].into_iter()))
    .unwrap();
    assert_eq!(number.as_f64(), None);
    assert_eq!(number.as_str(), digits);
    assert_eq!(to_string(&number).unwrap(), digits);
    assert_eq!(
        from_value::<f64>(Value::Number(number))
            .unwrap_err()
            .category(),
        ErrorCategory::Data
    );
}

#[test]
fn from_value_reads_128_bit_and_wider_integers() {
    let wide = Value::from(u128::MAX);
    assert_eq!(from_value::<u128>(wide.clone()).unwrap(), u128::MAX);
    assert!(from_value::<i128>(wide.clone()).is_err());
    assert!(from_value::<u64>(wide.clone()).is_err());
    assert_eq!(from_value::<Value>(wide.clone()).unwrap(), wide);
    assert_eq!(
        from_value::<f64>(wide.clone()).unwrap(),
        u128::MAX as f64,
        "rounded on request"
    );
    let min = Value::from(i128::MIN);
    assert_eq!(from_value::<i128>(min.clone()).unwrap(), i128::MIN);
    assert!(from_value::<u128>(min.clone()).is_err());
    assert_eq!(
        from_value::<Number>(min.clone()).unwrap(),
        *min.as_number().unwrap()
    );
    assert_eq!(
        from_value::<f32>(Value::from(1_u128 << 100)).unwrap(),
        2.0_f32.powi(100)
    );
    // u128::MAX rounds past f32::MAX, which is an error, not infinity.
    assert_eq!(
        from_value::<f32>(Value::from(u128::MAX))
            .unwrap_err()
            .category(),
        ErrorCategory::Data
    );

    let huge: Number = to_value(Forged(TWO_POW_200))
        .unwrap()
        .as_number()
        .unwrap()
        .clone();
    assert_eq!(huge.as_str(), TWO_POW_200);
    let value = Value::Number(huge);
    assert!(from_value::<u128>(value.clone()).is_err());
    assert_eq!(from_value::<Value>(value.clone()).unwrap(), value);
    assert_eq!(from_value::<f64>(value).unwrap(), 2.0_f64.powi(200));
}

#[test]
fn the_number_struct_is_a_number_in_every_build() {
    assert_eq!(to_string(&Forged("1E2")).unwrap(), "1E2");
    assert_eq!(to_string(&Forged(TWO_POW_200)).unwrap(), TWO_POW_200);
    assert_eq!(to_string(&Forged("-0")).unwrap(), "-0");
    // Integers in range are normalised, a float is a float without the
    // feature and text with it.
    assert_eq!(to_value(Forged("9")).unwrap(), Value::from(9_u8));
    let float = to_value(Forged("1E2")).unwrap();
    #[cfg(not(feature = "arbitrary_precision"))]
    assert_eq!(float, Value::from(100.0));
    #[cfg(feature = "arbitrary_precision")]
    assert_eq!(to_string(&float).unwrap(), "1E2");
    assert_eq!(
        to_string(&to_value(Forged(TWO_POW_200)).unwrap()).unwrap(),
        TWO_POW_200
    );
    for forged in ["1,2", "\"x\"", "", "1 ", "abc", "01", "1."] {
        assert!(to_string(&Forged(forged)).is_err(), "{forged:?}");
        assert!(to_value(Forged(forged)).is_err(), "{forged:?}");
    }
}

#[test]
fn the_token_map_is_read_as_a_number() {
    // With the feature the token is strict: any number text. Without it, only
    // an integer outside i64/u64 is the token (`123` is an ordinary object;
    // see `an_object_with_the_token_key_is_still_an_object`).
    #[cfg(feature = "arbitrary_precision")]
    {
        let value: Value = from_str(&format!(r#"{{"{TOKEN}":"123"}}"#)).unwrap();
        assert_eq!(value, Value::from(123_u8));
        assert!(value.as_number().unwrap().is_u64());
    }
    let value: Value = from_str(&format!(r#"{{"{TOKEN}":"{TWO_POW_200}"}}"#)).unwrap();
    assert_eq!(value.as_number().unwrap().as_str(), TWO_POW_200);
    let number: Number = from_str(&format!(r#"{{"{TOKEN}":"-{TWO_POW_200}"}}"#)).unwrap();
    assert_eq!(number.as_str(), format!("-{TWO_POW_200}"));
    let number: Number = from_str(&format!(r#"{{"{TOKEN}":"{}"}}"#, u128::MAX)).unwrap();
    assert_eq!(number.as_u128(), Some(u128::MAX));
}

/// Without the feature, an object that only looks like the token map stays
/// the object it was in 0.2.0, and `Number` still rejects it.
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn an_object_with_the_token_key_is_still_an_object() {
    for input in [
        format!(r#"{{"{TOKEN}":"abc"}}"#),
        format!(r#"{{"{TOKEN}":1}}"#),
        format!(r#"{{"{TOKEN}":"1","x":2}}"#),
        format!(r#"{{"{TOKEN}":"1e999"}}"#),
        format!(r#"{{"{TOKEN}":""}}"#),
        // A valid number that is not an integer outside i64/u64.
        format!(r#"{{"{TOKEN}":"123"}}"#),
        format!(r#"{{"{TOKEN}":"-9223372036854775808"}}"#),
        format!(r#"{{"{TOKEN}":"1.5"}}"#),
        format!(r#"{{"{TOKEN}":"-0"}}"#),
    ] {
        let value: Value = from_str(&input).unwrap();
        assert!(value.is_object(), "{input}");
        assert_eq!(to_string(&value).unwrap(), input);
        assert!(from_str::<Number>(&input).is_err(), "{input}");
    }
    assert!(from_str::<Number>(r#"{"x":"1"}"#).is_err());
    // The ordinary key order is kept.
    let value: Value = from_str(&format!(r#"{{"{TOKEN}":"1","a":2}}"#)).unwrap();
    assert_eq!(value["a"], 2);
    assert_eq!(value[TOKEN], "1");
}

/// With the feature the token map is strict, as in 0.2.0.
#[cfg(feature = "arbitrary_precision")]
#[test]
fn an_object_with_the_token_key_is_an_error() {
    for input in [
        format!(r#"{{"{TOKEN}":"abc"}}"#),
        format!(r#"{{"{TOKEN}":1}}"#),
        format!(r#"{{"{TOKEN}":"1","x":2}}"#),
    ] {
        assert!(from_str::<Value>(&input).is_err(), "{input}");
        assert!(from_str::<Number>(&input).is_err(), "{input}");
    }
}

/// `serde_json` (without its own `arbitrary_precision`) writes a 128-bit
/// integer natively, and this crate's `Number` hands it one. (With this
/// crate's feature a text number is always the token, as in 0.2.0.)
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn foreign_serializers_get_native_128_bit_integers() {
    let u128_max = Number::from_u128(u128::MAX).unwrap();
    assert_eq!(
        serde_json::to_string(&u128_max).unwrap(),
        u128::MAX.to_string()
    );
    let i128_min = Number::from_i128(i128::MIN).unwrap();
    assert_eq!(
        serde_json::to_string(&i128_min).unwrap(),
        i128::MIN.to_string()
    );
    let past = Number::from(u128::from(u64::MAX) + 1);
    assert_eq!(
        serde_json::to_string(&past).unwrap(),
        "18446744073709551616"
    );
}

/// An integer wider than 128 bits goes to a foreign serializer as the token
/// struct. `serde_json` without its feature writes it as an object, and this
/// crate reads that object back as the same number.
#[test]
fn foreign_serializers_get_the_token_beyond_128_bits() {
    let huge = to_value(Forged(TWO_POW_200)).unwrap();
    let text = serde_json::to_string(&huge).unwrap();
    assert_eq!(text, format!(r#"{{"{TOKEN}":"{TWO_POW_200}"}}"#));
    assert_eq!(from_str::<Value>(&text).unwrap(), huge);
    assert_eq!(
        from_str::<Number>(&text).unwrap(),
        *huge.as_number().unwrap()
    );
}
