//! The `arbitrary_precision` feature: number text kept verbatim, in-range
//! integers stored natively, the private token, `Document`, limits.
//! `tests/ap_differential` compares it with `serde_json`'s feature.
#![cfg(feature = "arbitrary_precision")]
// Exact float results are intended: the values are representable.
#![allow(clippy::float_cmp)]

use blazingly_json::{
    from_str, from_str_with, from_value, to_string, to_string_pretty, to_value, Document,
    ErrorCategory, Limits, Number, Value,
};
use proptest::prelude::*;
use serde::{Deserialize, Serialize};

const FORTY_DIGITS: &str = "1234567890123456789012345678901234567890";

fn corpus() -> Vec<String> {
    let mut corpus: Vec<String> = [
        "0",
        "-0",
        "0.10",
        "1.0",
        "1E2",
        "1e+2",
        "-0.0e-0",
        "1.5e9999",
        "-1.5e9999",
        "123e-10000000",
        "18446744073709551616",
        "-9223372036854775809",
        "2.5E-1",
    ]
    .iter()
    .map(|text| (*text).to_owned())
    .collect();
    corpus.push(FORTY_DIGITS.to_owned());
    corpus.push(format!("-{FORTY_DIGITS}"));
    corpus
}

#[test]
fn every_number_token_round_trips_byte_for_byte() {
    for text in corpus() {
        let value: Value = from_str(&text).unwrap();
        assert_eq!(to_string(&value).unwrap(), text);
        assert_eq!(value.to_string(), text);
        let number: Number = text.parse().unwrap();
        assert_eq!(number.as_str(), text.as_str());
        assert_eq!(Value::Number(number), value);

        let document = Document::parse(&text).unwrap();
        assert_eq!(to_string(&document).unwrap(), text);
        assert_eq!(document.to_value(), value);
        assert_eq!(document.root().as_number(), value.as_number().cloned());
    }

    let input =
        format!("{{\"a\":[0,-0,0.10,1E2,{FORTY_DIGITS}],\"b\":{{\"c\":-0.0e-0,\"d\":1.5e9999}}}}");
    let value: Value = from_str(&input).unwrap();
    assert_eq!(to_string(&value).unwrap(), input);
    let document = Document::parse(&input).unwrap();
    assert_eq!(to_string(&document).unwrap(), input);
    assert_eq!(document.to_value(), value);
    let pretty = to_string_pretty(&value).unwrap();
    assert!(pretty.contains("1E2") && pretty.contains(FORTY_DIGITS));
    assert_eq!(from_str::<Value>(&pretty).unwrap(), value);
}

#[test]
fn in_range_integers_are_native_whatever_their_source() {
    let parsed: Value = from_str("[5,-5,18446744073709551615,-9223372036854775808]").unwrap();
    let parsed = parsed.as_array().unwrap();
    assert!(parsed[0].as_number().unwrap().is_u64());
    assert_eq!(parsed[1].as_i64(), Some(-5));
    assert_eq!(parsed[2].as_u64(), Some(u64::MAX));
    assert_eq!(parsed[3].as_i64(), Some(i64::MIN));

    assert!(to_value(5_i128).unwrap().as_number().unwrap().is_u64());
    assert_eq!(Number::from_i128(-5).unwrap(), Number::from(-5_i8));
    assert_eq!("7".parse::<Number>().unwrap(), Number::from(7_u8));
    // The token map with an in-range integer, as a foreign serializer or
    // deserializer may produce it, is normalised too.
    let token: Value = from_str(r#"{"$serde_json::private::Number":"42"}"#).unwrap();
    assert_eq!(token, Value::from(42_u8));
    assert!(token.as_number().unwrap().is_u64());

    let document = Document::parse("[5,-5,1.5]").unwrap();
    let elements: Vec<_> = document.root().elements().collect();
    assert_eq!(elements[0].as_u64(), Some(5));
    assert_eq!(elements[0].number_text(), None);
    assert_eq!(elements[1].as_i64(), Some(-5));
    assert_eq!(elements[2].number_text(), Some("1.5"));
    assert_eq!(elements[2].as_f64(), Some(1.5));
}

#[test]
fn wide_integers_and_overflowing_floats_keep_their_value() {
    let big: Value = from_str("18446744073709551616").unwrap();
    assert_eq!(big.as_u64(), None);
    assert_eq!(big.as_i64(), None);
    assert_eq!(big.as_u128(), Some(1 << 64));
    assert_eq!(big.as_i128(), Some(1 << 64));
    assert_eq!(big.as_f64(), Some(18_446_744_073_709_551_616.0));
    assert!(!big.is_f64() && !big.is_i64() && !big.is_u64());

    let min: Number = i128::MIN.to_string().parse().unwrap();
    assert_eq!(min.as_i128(), Some(i128::MIN));
    assert_eq!(min.as_u128(), None);
    let wider: Number = format!("{}0", u128::MAX).parse().unwrap();
    assert_eq!((wider.as_i128(), wider.as_u128()), (None, None));

    let huge: Value = from_str("1.5e9999").unwrap();
    assert_eq!(huge.as_f64(), None);
    assert!(!huge.is_f64());
    assert!(huge.is_number());
    let tiny: Value = from_str("123e-10000000").unwrap();
    assert_eq!(tiny.as_f64(), Some(0.0));

    let document = Document::parse("[18446744073709551616,1.5e9999,-0]").unwrap();
    let elements: Vec<_> = document.root().elements().collect();
    assert!(elements.iter().all(blazingly_json::DocValue::is_number));
    assert_eq!(elements[0].as_u64(), None);
    assert_eq!(elements[0].as_f64(), Some(18_446_744_073_709_551_616.0));
    assert_eq!(elements[0].as_number().unwrap().as_u128(), Some(1 << 64));
    assert_eq!(elements[1].as_f64(), None);
    assert_eq!(
        elements[2].as_f64().map(f64::to_bits),
        Some((-0.0_f64).to_bits())
    );
    assert_eq!(elements[2].number_text(), Some("-0"));
}

#[test]
fn text_numbers_compare_as_text() {
    let one: Value = from_str("1.0").unwrap();
    assert_ne!(one, from_str::<Value>("1.00").unwrap());
    assert_eq!(one, from_str::<Value>("1.0").unwrap());
    // A float built from an f64 equals the text the f64 is written as.
    assert_eq!(from_str::<Value>("1.5").unwrap(), Value::from(1.5));
    assert_eq!(from_str::<Value>("1.5").unwrap(), 1.5);
    assert_ne!(from_str::<Value>("1.50").unwrap(), Value::from(1.5));
}

#[test]
fn from_i128_and_from_u128_accept_every_value() {
    for value in [i128::MIN, i128::from(i64::MIN) - 1, i128::MAX] {
        let number = Number::from_i128(value).unwrap();
        assert_eq!(number.as_i128(), Some(value));
        assert_eq!(number.to_string(), value.to_string());
        assert_eq!(to_string(&number).unwrap(), value.to_string());
    }
    let number = Number::from_u128(u128::MAX).unwrap();
    assert_eq!(number.as_u128(), Some(u128::MAX));

    assert_eq!(to_value(u128::MAX).unwrap().as_u128(), Some(u128::MAX));
    assert_eq!(to_value(i128::MIN).unwrap().as_i128(), Some(i128::MIN));
    assert_eq!(
        to_string(&to_value(u128::MAX).unwrap()).unwrap(),
        u128::MAX.to_string()
    );

    let value = Value::deserialize(
        serde::de::IntoDeserializer::<serde::de::value::Error>::into_deserializer(u128::MAX),
    )
    .unwrap();
    assert_eq!(value.as_u128(), Some(u128::MAX));
}

#[test]
fn value_deserializer_reads_text_numbers() {
    let big: Value = from_str(&u128::MAX.to_string()).unwrap();
    assert_eq!(from_value::<u128>(big.clone()).unwrap(), u128::MAX);
    assert!(from_value::<u64>(big.clone()).is_err());
    assert!(from_value::<i128>(big.clone()).is_err());
    assert_eq!(from_value::<Value>(big.clone()).unwrap(), big);
    assert_eq!(
        from_value::<Number>(big.clone()).unwrap(),
        *big.as_number().unwrap()
    );

    let float: Value = from_str("2.50").unwrap();
    assert_eq!(from_value::<f64>(float.clone()).unwrap(), 2.5);
    assert_eq!(from_value::<f32>(float.clone()).unwrap(), 2.5);
    assert_eq!(from_value::<Value>(float.clone()).unwrap(), float);

    let error = from_value::<f64>(from_str("1e400").unwrap()).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.to_string(), "number is out of range");
}

#[test]
fn typed_paths_are_unchanged() {
    #[derive(Debug, Deserialize, PartialEq, Serialize)]
    struct Point {
        x: f64,
        id: u64,
        big: u128,
    }

    let input = r#"{"x":1.50,"id":7,"big":340282366920938463463374607431768211455}"#;
    let point: Point = from_str(input).unwrap();
    assert_eq!(
        point,
        Point {
            x: 1.5,
            id: 7,
            big: u128::MAX
        }
    );
    assert_eq!(
        to_string(&point).unwrap(),
        r#"{"x":1.5,"id":7,"big":340282366920938463463374607431768211455}"#
    );
    assert_eq!(from_str::<f64>("1E2").unwrap(), 100.0);
    assert_eq!(
        from_str::<f64>("1e400").unwrap_err().category(),
        ErrorCategory::Data
    );
    assert_eq!(
        from_str::<u64>("18446744073709551616")
            .unwrap_err()
            .category(),
        ErrorCategory::Data
    );
}

/// The documented cost of the feature, as with `serde_json`: `deserialize_any`
/// hands a float to every visitor as the token map, so an untagged `f64`
/// variant no longer matches. In-range integers still arrive natively.
#[test]
fn untagged_enums_see_floats_as_the_token_map() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Id {
        Number(u64),
        Text(String),
    }

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Float {
        Number(f64),
        Text(String),
    }

    assert_eq!(from_str::<Id>("5").unwrap(), Id::Number(5));
    assert!(from_str::<Float>("5.5").is_err());
}

/// The private number struct with any text, as a foreign type could write it.
struct Forged(&'static str);
impl Serialize for Forged {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut forged = serializer.serialize_struct("$serde_json::private::Number", 1)?;
        forged.serialize_field("$serde_json::private::Number", self.0)?;
        forged.end()
    }
}

#[test]
fn the_token_map_is_checked() {
    let number: Value = from_str(r#"{"$serde_json::private::Number":"1.50"}"#).unwrap();
    assert_eq!(to_string(&number).unwrap(), "1.50");

    for input in [
        r#"{"$serde_json::private::Number":"abc"}"#,
        r#"{"$serde_json::private::Number":"1 "}"#,
        r#"{"$serde_json::private::Number":""}"#,
        r#"{"$serde_json::private::Number":1}"#,
        r#"{"$serde_json::private::Number":"1","x":2}"#,
    ] {
        assert!(from_str::<Value>(input).is_err(), "{input}");
        assert!(from_str::<Number>(input).is_err(), "{input}");
    }
    assert!(from_str::<Number>(r#"{"x":"1"}"#).is_err());

    // A serializer given the private struct with text that is not one JSON
    // number refuses it rather than writing it verbatim.
    assert_eq!(to_string(&Forged("1E2")).unwrap(), "1E2");
    assert_eq!(
        to_value(Forged("1E2")).unwrap(),
        from_str::<Value>("1E2").unwrap()
    );
    assert_eq!(to_value(Forged("9")).unwrap(), Value::from(9_u8));
    for forged in ["1,2", "\"x\"", "", "1 "] {
        assert!(to_string(&Forged(forged)).is_err(), "{forged:?}");
        assert!(to_value(Forged(forged)).is_err(), "{forged:?}");
    }
}

#[test]
fn number_limit_bounds_kept_text() {
    let limits = Limits::DEFAULT.max_number(10);
    for input in [FORTY_DIGITS, "1.00000000000", "1e1000000000"] {
        let error = from_str_with::<Value>(input, limits).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Limit, "{input}");
        let error = Document::parse_with(input, limits).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Limit, "{input}");
    }
    assert!(from_str_with::<Value>("1.5e9999", limits).is_ok());
}

#[test]
fn malformed_numbers_are_still_rejected() {
    for input in ["01", "1.", "1e", "-", "1.e2", "+1", ".5", "1e+"] {
        assert!(from_str::<Value>(input).is_err(), "{input}");
        assert!(Document::parse(input).is_err(), "{input}");
        assert!(input.parse::<Number>().is_err(), "{input}");
    }
}

fn number_token() -> impl Strategy<Value = String> {
    (
        any::<bool>(),
        "(0|[1-9][0-9]{0,399})",
        proptest::option::of("[0-9]{1,40}"),
        proptest::option::of(("[eE]", "[+-]?", "[0-9]{1,6}")),
    )
        .prop_map(|(negative, integer, fraction, exponent)| {
            let mut text = String::new();
            if negative {
                text.push('-');
            }
            text.push_str(&integer);
            if let Some(fraction) = fraction {
                text.push('.');
                text.push_str(&fraction);
            }
            if let Some((e, sign, digits)) = exponent {
                text.push_str(&e);
                text.push_str(&sign);
                text.push_str(&digits);
            }
            text
        })
}

proptest! {
    #[test]
    fn random_number_tokens_round_trip_exactly(text in number_token()) {
        let value: Value = from_str(&text).unwrap();
        let written = to_string(&value).unwrap();
        // Kept as text, or an in-range integer, whose one spelling is the
        // JSON one: either way the token comes back unchanged.
        prop_assert_eq!(&written, &text);
        let document = Document::parse(&text).unwrap();
        prop_assert_eq!(&to_string(&document).unwrap(), &written);
        prop_assert_eq!(document.to_value(), value);
        let in_array = format!("[{text},{text}]");
        prop_assert_eq!(
            to_string(&from_str::<Value>(&in_array).unwrap()).unwrap(),
            format!("[{written},{written}]")
        );

        let limit = text.len() - 1;
        let error = from_str_with::<Value>(&text, Limits::DEFAULT.max_number(limit)).unwrap_err();
        prop_assert_eq!(error.category(), ErrorCategory::Limit);
        prop_assert!(from_str_with::<Value>(&text, Limits::DEFAULT.max_number(text.len())).is_ok());
    }
}

#[test]
fn from_value_visits_shortest_floats_and_wide_integers_natively() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Any {
        Float(f64),
        Text(String),
    }
    let value: Value = from_str(&format!("[1.5, 2.25, 0.1, 1.50, 1e2, {FORTY_DIGITS}]")).unwrap();
    let visited = from_value::<Vec<Value>>(value.clone()).unwrap();
    assert_eq!(Value::Array(visited.clone()), value);
    assert_eq!(
        to_string(&visited).unwrap(),
        format!("[1.5,2.25,0.1,1.50,1e2,{FORTY_DIGITS}]")
    );
    let items = value.as_array().unwrap();
    assert_eq!(
        from_value::<Any>(items[0].clone()).unwrap(),
        Any::Float(1.5)
    );
    assert_eq!(
        from_value::<Any>(items[2].clone()).unwrap(),
        Any::Float(0.1)
    );
    // Not the shortest spelling: the token map, which no variant accepts.
    assert!(from_value::<Any>(items[3].clone()).is_err());
    assert!(from_value::<Any>(items[4].clone()).is_err());
    // A wide integer that fits u128 is visited as one.
    let wide: Value = from_str("340282366920938463463374607431768211455").unwrap();
    assert_eq!(from_value::<u128>(wide.clone()).unwrap(), u128::MAX);
    assert_eq!(
        from_value::<Number>(wide.clone()).unwrap(),
        *wide.as_number().unwrap()
    );
}

#[test]
fn from_value_f32_rounds_the_text_once_and_rejects_overflow() {
    // As from text: no infinity for a value outside the f32 range.
    let wide: Value = from_str("340282366920938463463374607431768211455").unwrap();
    assert!(from_str::<f32>("340282366920938463463374607431768211455").is_err());
    assert_eq!(
        from_value::<f32>(wide).unwrap_err().category(),
        ErrorCategory::Data
    );
    // Rounded straight from the decimal text, not through f64: this f32
    // halfway point plus a tail rounds up once, but down via f64.
    let text = "1.000000059604644775390625000000000001";
    let value: Value = from_str(text).unwrap();
    let want: f32 = text.parse().unwrap();
    assert_eq!(from_value::<f32>(value).unwrap().to_bits(), want.to_bits());
    assert_eq!(from_str::<f32>(text).unwrap().to_bits(), want.to_bits());
}
