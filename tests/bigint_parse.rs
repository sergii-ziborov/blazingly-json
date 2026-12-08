//! Parsing integers outside `i64`/`u64` (since 0.2.1): `from_str`,
//! `from_slice`, readers, streams, `Number::from_str`, `Document`, and the
//! serde paths that buffer a value (`untagged`, `tag`, `flatten`).
// Exact float results and rounding casts are intended: the values are exactly
// representable, or the cast is the oracle for rounding.
#![allow(clippy::float_cmp, clippy::cast_precision_loss)]

use blazingly_json::{
    from_slice, from_str, from_str_with, from_value, to_string, to_value, Deserializer, Document,
    ErrorCategory, Limits, Map, Number, Value,
};
use proptest::prelude::*;
use serde::{Deserialize, Serialize};

const TWO_POW_64: &str = "18446744073709551616";
const TWO_POW_200: &str = "1606938044258990275541962092341162602522202993782792835301376";

fn integer_inputs() -> Vec<String> {
    let mut inputs: Vec<String> = [
        // C1: fits i64/u64.
        "0",
        "5",
        "-5",
        "18446744073709551615",
        "9223372036854775807",
        "-9223372036854775808",
        // C2: fits i128/u128 but not 64 bits.
        TWO_POW_64,
        "-9223372036854775809",
        "100000000000000000000",
        "170141183460469231731687303715884105727",
        "-170141183460469231731687303715884105728",
        "340282366920938463463374607431768211455",
        // C3: wider than 128 bits.
        "340282366920938463463374607431768211456",
        "-170141183460469231731687303715884105729",
        TWO_POW_200,
    ]
    .iter()
    .map(|text| (*text).to_owned())
    .collect();
    inputs.push("1".repeat(1000));
    inputs.push(format!("-{}", "9".repeat(1000)));
    inputs
}

fn finite(value: f64) -> Option<f64> {
    value.is_finite().then_some(value)
}

/// What every parse of the integer `text` must give.
fn check_integer(text: &str, value: &Value) {
    let number = value.as_number().expect("a number");
    assert_eq!(to_string(value).unwrap(), text, "{text}");
    assert_eq!(value.to_string(), text);
    assert_eq!(number.to_string(), text);
    assert_eq!(number.as_str(), text);

    assert_eq!(value.as_u64(), text.parse::<u64>().ok(), "{text}");
    assert_eq!(value.as_i64(), text.parse::<i64>().ok(), "{text}");
    assert_eq!(value.as_u128(), text.parse::<u128>().ok(), "{text}");
    assert_eq!(value.as_i128(), text.parse::<i128>().ok(), "{text}");
    assert_eq!(
        value.as_f64(),
        finite(text.parse::<f64>().unwrap()),
        "{text}"
    );
    assert!(!value.is_f64(), "{text}");
    assert_eq!(value.is_u64(), text.parse::<u64>().is_ok(), "{text}");
    assert_eq!(value.is_i64(), text.parse::<i64>().is_ok(), "{text}");

    // The data model: an integer is read back as itself.
    assert_eq!(
        &from_value::<Value>(value.clone()).unwrap(),
        value,
        "{text}"
    );
    assert_eq!(
        &Value::Number(from_value::<Number>(value.clone()).unwrap()),
        value
    );
    assert_eq!(
        from_value::<u128>(value.clone()).ok(),
        text.parse::<u128>().ok(),
        "{text}"
    );
    assert_eq!(
        from_value::<i128>(value.clone()).ok(),
        text.parse::<i128>().ok(),
        "{text}"
    );
    assert_eq!(
        from_value::<f64>(value.clone()).ok(),
        finite(text.parse::<f64>().unwrap()),
        "{text}"
    );
    assert_eq!(
        from_value::<f32>(value.clone()).ok(),
        finite(f64::from(text.parse::<f32>().unwrap())).map(|_| text.parse::<f32>().unwrap()),
        "{text}"
    );
    assert_eq!(
        to_string(&to_value(value).unwrap()).unwrap(),
        text,
        "to_value"
    );

    // The typed parsers agree with the Value.
    assert_eq!(from_str::<u128>(text).ok(), text.parse::<u128>().ok());
    assert_eq!(from_str::<i128>(text).ok(), text.parse::<i128>().ok());
    assert_eq!(from_str::<u64>(text).ok(), text.parse::<u64>().ok());
    assert_eq!(from_str::<i64>(text).ok(), text.parse::<i64>().ok());
    assert_eq!(
        from_str::<f64>(text).ok(),
        finite(text.parse::<f64>().unwrap())
    );
}

fn check_document(text: &str, value: &Value) {
    let document = Document::parse(text).unwrap();
    let root = document.root();
    assert_eq!(&document.to_value(), value, "{text}");
    assert_eq!(root.as_number(), value.as_number().cloned(), "{text}");
    assert_eq!(to_string(&document).unwrap(), text);
    assert_eq!(to_string(&root).unwrap(), text);
    assert_eq!(format!("{root:?}"), text);
    assert_eq!(root.as_u64(), value.as_u64());
    assert_eq!(root.as_i64(), value.as_i64());
    assert_eq!(root.as_u128(), value.as_u128(), "{text}");
    assert_eq!(root.as_i128(), value.as_i128(), "{text}");
    assert_eq!(root.as_f64(), value.as_f64(), "{text}");
    assert!(root.is_number());
    let fits_64 = text.parse::<u64>().is_ok() || text.parse::<i64>().is_ok();
    assert_eq!(root.number_text(), (!fits_64).then_some(text), "{text}");
}

#[test]
fn every_integer_class_parses_exactly_on_every_path() {
    for text in integer_inputs() {
        let value: Value = from_str(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        check_integer(&text, &value);
        check_document(&text, &value);

        assert_eq!(from_slice::<Value>(text.as_bytes()).unwrap(), value);
        assert_eq!(
            Value::Number(text.parse::<Number>().unwrap()),
            value,
            "{text}"
        );
        #[cfg(feature = "std")]
        assert_eq!(
            blazingly_json::from_reader::<_, Value>(text.as_bytes()).unwrap(),
            value
        );
        let padded = format!(" \n{text}\t");
        assert_eq!(from_str::<Value>(&padded).unwrap(), value);

        let array = format!("[{text},{text}]");
        let array_value: Value = from_str(&array).unwrap();
        assert_eq!(array_value[0], value);
        assert_eq!(to_string(&array_value).unwrap(), array);
        let document = Document::parse(&array).unwrap();
        assert_eq!(document.to_value(), array_value);
        assert_eq!(to_string(&document).unwrap(), array);

        let object = format!(r#"{{"a":{text},"b":[{text}]}}"#);
        let object_value: Value = from_str(&object).unwrap();
        assert_eq!(object_value["a"], value);
        assert_eq!(to_string(&object_value).unwrap(), object);
        let pretty = blazingly_json::to_string_pretty(&object_value).unwrap();
        assert_eq!(from_str::<Value>(&pretty).unwrap(), object_value);
        assert_eq!(Document::parse(&object).unwrap().to_value(), object_value);
    }
}

#[test]
fn wide_integers_round_to_f64_correctly() {
    for (text, expected) in [
        (TWO_POW_64, 18_446_744_073_709_551_616.0),
        ("340282366920938463463374607431768211456", 2.0_f64.powi(128)),
        (
            "-340282366920938463463374607431768211456",
            -(2.0_f64.powi(128)),
        ),
        (TWO_POW_200, 2.0_f64.powi(200)),
        // 2^64 + 1 is not representable: the nearest even is 2^64.
        ("18446744073709551617", 18_446_744_073_709_551_616.0),
    ] {
        let value: Value = from_str(text).unwrap();
        assert_eq!(value.as_f64(), Some(expected), "{text}");
        assert_eq!(
            Document::parse(text).unwrap().root().as_f64(),
            Some(expected)
        );
    }
    // More than 309 digits is beyond f64.
    let digits = format!("1{}", "0".repeat(309));
    assert_eq!(from_str::<Value>(&digits).unwrap().as_f64(), None);
    let digits = format!("1{}", "0".repeat(308));
    assert_eq!(from_str::<Value>(&digits).unwrap().as_f64(), Some(1e308));
}

#[test]
fn small_integers_and_floats_keep_their_representation() {
    let value: Value =
        from_str("[5,-5,18446744073709551615,-9223372036854775808,-0,1e30,0.5]").unwrap();
    let items = value.as_array().unwrap();
    assert!(items[0].as_number().unwrap().is_u64());
    assert_eq!(items[1].as_i64(), Some(-5));
    assert_eq!(items[2].as_u64(), Some(u64::MAX));
    assert_eq!(items[3].as_i64(), Some(i64::MIN));
    for float in &items[4..] {
        assert!(float.is_f64());
        assert_eq!(float.as_u128(), None);
        assert_eq!(float.as_i128(), None);
    }
    assert_eq!(
        items[4].as_f64().map(f64::to_bits),
        Some((-0.0_f64).to_bits())
    );
    assert_eq!(items[5].as_f64(), Some(1e30));

    let document = Document::parse("[5,-5,1e30,-0]").unwrap();
    for element in document.root().elements() {
        assert!(element.is_number());
        assert_eq!(element.as_u128().is_some(), element.as_u64().is_some());
    }
    let elements: Vec<_> = document.root().elements().collect();
    assert_eq!(elements[0].as_u128(), Some(5));
    assert_eq!(elements[1].as_i128(), Some(-5));
    assert_eq!(elements[1].as_u128(), None);
    assert_eq!(elements[2].as_i128(), None);
    assert_eq!(elements[3].as_u128(), None);
}

#[test]
fn malformed_and_out_of_range_numbers_are_still_errors() {
    for text in ["01", "-01", "1.", "-", "1e", "+1", "0x10"] {
        assert!(from_str::<Value>(text).is_err(), "{text}");
        assert!(Document::parse(text).is_err(), "{text}");
        assert!(text.parse::<Number>().is_err(), "{text}");
    }
    // A float beyond f64 is an error, unless rbitrary_precision keeps its text.
    #[cfg(not(feature = "arbitrary_precision"))]
    for text in ["1e400", "-1e400"] {
        assert!(from_str::<Value>(text).is_err(), "{text}");
        assert!(Document::parse(text).is_err(), "{text}");
        assert!(text.parse::<Number>().is_err(), "{text}");
    }
    // A wide integer with a leading zero is still malformed.
    let leading_zero = format!("0{TWO_POW_200}");
    assert!(from_str::<Value>(&leading_zero).is_err());
    assert!(Document::parse(&leading_zero).is_err());
    assert!(leading_zero.parse::<Number>().is_err());
    // Typed 64-bit targets still report the overflow as before.
    for text in [TWO_POW_64, TWO_POW_200] {
        let error = from_str::<u64>(text).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data);
        assert_eq!(
            error.to_string().split(" at ").next().unwrap(),
            "integer is out of range"
        );
    }
    let error = from_str::<i128>(TWO_POW_200).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
}

#[test]
fn streams_and_readers_keep_wide_integers() {
    let input = format!("{TWO_POW_64} 2 [{TWO_POW_200}] -{TWO_POW_200}");
    let values: Vec<Value> = Deserializer::from_str(&input)
        .into_iter::<Value>()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(values.len(), 4);
    assert_eq!(values[0].as_u128(), Some(1 << 64));
    assert_eq!(values[1].as_u64(), Some(2));
    assert_eq!(values[2][0].as_number().unwrap().as_str(), TWO_POW_200);
    assert_eq!(
        values[3].as_number().unwrap().as_str(),
        format!("-{TWO_POW_200}")
    );
}

#[cfg(feature = "std")]
#[test]
fn readers_keep_wide_integers() {
    let lines = format!("{TWO_POW_64}\n[{TWO_POW_200}]\n");
    let values: Vec<Value> = blazingly_json::json_lines::<_, Value>(lines.as_bytes())
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(values[0].as_u128(), Some(1 << 64));
    assert_eq!(values[1][0].as_number().unwrap().as_str(), TWO_POW_200);
    let array = format!("[{TWO_POW_200}]");
    let value: Value = blazingly_json::from_reader(array.as_bytes()).unwrap();
    assert_eq!(value[0].as_number().unwrap().as_str(), TWO_POW_200);
}

/// Serde buffers a value for `untagged`, internally tagged and `flatten`
/// data, and its buffer has no 128-bit variant: the integer has to survive it
/// through the token map.
#[test]
fn buffered_serde_paths_keep_wide_integers() {
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum Untagged {
        Small(u64),
        Any(Value),
    }

    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum UntaggedNumber {
        Text(String),
        Number(Number),
    }

    #[derive(Debug, Deserialize)]
    #[serde(tag = "type")]
    enum Tagged {
        Data { payload: Value },
        Counter { count: Number },
    }

    #[derive(Debug, Deserialize)]
    struct Flattened {
        id: u8,
        #[serde(flatten)]
        rest: Map<String, Value>,
    }

    for text in [
        TWO_POW_64,
        "-9223372036854775809",
        TWO_POW_200,
        "340282366920938463463374607431768211455",
    ] {
        match from_str::<Untagged>(text).unwrap() {
            Untagged::Any(value) => assert_eq!(value.as_number().unwrap().as_str(), text),
            Untagged::Small(value) => panic!("{text} matched u64 {value}"),
        }
        match from_str::<UntaggedNumber>(text).unwrap() {
            UntaggedNumber::Number(number) => assert_eq!(number.as_str(), text),
            UntaggedNumber::Text(text) => panic!("matched text {text}"),
        }
        let tagged = format!(r#"{{"type":"Data","payload":{text}}}"#);
        match from_str::<Tagged>(&tagged).unwrap() {
            Tagged::Data { payload } => assert_eq!(payload.as_number().unwrap().as_str(), text),
            Tagged::Counter { .. } => panic!("wrong variant"),
        }
        let counter = format!(r#"{{"count":{text},"type":"Counter"}}"#);
        match from_str::<Tagged>(&counter).unwrap() {
            Tagged::Counter { count } => assert_eq!(count.as_str(), text),
            Tagged::Data { .. } => panic!("wrong variant"),
        }
        let flat = format!(r#"{{"id":1,"big":{text},"list":[{text}]}}"#);
        let flat: Flattened = from_str(&flat).unwrap();
        assert_eq!(flat.id, 1);
        assert_eq!(flat.rest["big"].as_number().unwrap().as_str(), text);
        assert_eq!(flat.rest["list"][0].as_number().unwrap().as_str(), text);
    }
}

#[test]
fn a_typed_number_field_holds_any_json_integer() {
    #[derive(Debug, PartialEq, Deserialize, Serialize)]
    struct Message {
        id: Number,
        ids: Vec<Number>,
        opt: Option<Number>,
        small: u8,
    }

    let text = format!(
        r#"{{"id":{TWO_POW_200},"ids":[1,-{TWO_POW_200},{TWO_POW_64}],"opt":{TWO_POW_200},"small":3}}"#
    );
    let message: Message = from_str(&text).unwrap();
    assert_eq!(message.id.as_str(), TWO_POW_200);
    assert_eq!(message.ids[1].as_str(), format!("-{TWO_POW_200}"));
    assert_eq!(message.ids[2].as_u128(), Some(1 << 64));
    assert_eq!(to_string(&message).unwrap(), text);

    let value = to_value(&message).unwrap();
    assert_eq!(to_string(&value).unwrap(), text);
    assert_eq!(from_value::<Message>(value).unwrap(), message);

    let document = Document::parse(&text).unwrap();
    assert_eq!(to_string(&document).unwrap(), text);
    assert_eq!(from_value::<Message>(document.to_value()).unwrap(), message);

    // Through serde_json's number struct, as a foreign serializer writes it.
    let foreign = serde_json::to_string(&message).unwrap();
    assert_eq!(from_str::<Message>(&foreign).unwrap(), message);
}

#[test]
fn a_huge_integer_is_bounded_by_the_number_limit() {
    let digits = "7".repeat(10_000);
    // The default limits accept it, in Value and Document.
    let value: Value = from_str(&digits).unwrap();
    assert_eq!(value.as_number().unwrap().as_str(), digits);
    assert_eq!(value.as_u128(), None);
    assert_eq!(value.as_f64(), None);
    let document = Document::parse(&digits).unwrap();
    assert_eq!(document.root().number_text(), Some(digits.as_str()));
    assert_eq!(document.root().as_i128(), None);
    assert_eq!(document.node_count(), 1);

    for text in [digits.clone(), format!("-{digits}")] {
        let limits = Limits::DEFAULT.max_number(100);
        let value_error = from_str_with::<Value>(&text, limits).unwrap_err();
        assert_eq!(value_error.category(), ErrorCategory::Limit);
        let document_error = Document::parse_with(&text, limits).unwrap_err();
        assert_eq!(document_error.category(), ErrorCategory::Limit);
        assert_eq!(value_error.byte_offset(), document_error.byte_offset());

        let exact = Limits::DEFAULT.max_number(text.len());
        assert!(from_str_with::<Value>(&text, exact).is_ok());
        assert!(Document::parse_with(&text, exact).is_ok());
        let under = Limits::DEFAULT.max_number(text.len() - 1);
        assert!(from_str_with::<Value>(&text, under).is_err());
        assert!(Document::parse_with(&text, under).is_err());
    }
    // Inside an array too.
    let array = format!("[1,{digits}]");
    let limits = Limits::DEFAULT.max_number(100);
    assert_eq!(
        from_str_with::<Value>(&array, limits)
            .unwrap_err()
            .category(),
        ErrorCategory::Limit
    );
}

/// The accessors reject a text too long for 128 bits by its length, so a
/// 1 MB integer costs nothing to ask about or to write.
#[test]
fn a_one_megabyte_integer_is_cheap_to_use() {
    let digits = "9".repeat(1_000_000);
    let value: Value = from_str(&digits).unwrap();
    assert_eq!(value.as_u128(), None);
    assert_eq!(value.as_i128(), None);
    assert_eq!(value.as_u64(), None);
    assert_eq!(to_string(&value).unwrap().len(), digits.len());
    let serialized = serde_json::to_string(&value).unwrap();
    assert!(serialized.starts_with(r#"{"$serde_json::private::Number":"#));
    assert!(serialized.contains(&digits));
    let document = Document::parse(&digits).unwrap();
    assert_eq!(document.root().as_u128(), None);
    assert_eq!(to_string(&document).unwrap().len(), digits.len());
}

fn integer_token() -> impl Strategy<Value = String> {
    "-?[1-9][0-9]{0,399}"
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn integer_tokens_parse_exactly(text in integer_token()) {
        let value: Value = from_str(&text).unwrap();
        prop_assert_eq!(to_string(&value).unwrap(), text.clone());
        prop_assert_eq!(value.as_u128(), text.parse::<u128>().ok());
        prop_assert_eq!(value.as_i128(), text.parse::<i128>().ok());
        prop_assert_eq!(value.as_u64(), text.parse::<u64>().ok());
        prop_assert_eq!(value.as_i64(), text.parse::<i64>().ok());
        prop_assert_eq!(
            value.as_f64(),
            text.parse::<f64>().ok().filter(|v| v.is_finite())
        );

        let document = Document::parse(&text).unwrap();
        prop_assert_eq!(to_string(&document).unwrap(), text.clone());
        prop_assert_eq!(document.to_value(), value.clone());
        prop_assert_eq!(document.root().as_u128(), value.as_u128());
        prop_assert_eq!(document.root().as_i128(), value.as_i128());
        prop_assert_eq!(document.root().as_f64(), value.as_f64());
        prop_assert_eq!(
            Value::Number(text.parse::<Number>().unwrap()),
            value.clone()
        );
        prop_assert_eq!(from_value::<Value>(value.clone()).unwrap(), value);
    }

    #[test]
    fn typed_integer_targets_agree_with_serde_json(text in integer_token()) {
        macro_rules! agree {
            ($type:ty) => {
                let ours = from_str::<$type>(&text);
                let theirs = serde_json::from_str::<$type>(&text);
                prop_assert_eq!(ours.is_ok(), theirs.is_ok(), "{} as {}", text, stringify!($type));
                if let (Ok(ours), Ok(theirs)) = (ours, theirs) {
                    prop_assert_eq!(ours, theirs);
                }
            };
        }
        agree!(u64);
        agree!(i64);
        agree!(u128);
        agree!(i128);
        // serde_json's f64 is only exact up to 19 significant digits.
        if text.trim_start_matches('-').len() <= 19 {
            agree!(f64);
        }
    }

    #[test]
    fn the_number_limit_is_checked_on_every_integer(text in integer_token()) {
        let limits = Limits::DEFAULT.max_number(text.len() - 1);
        prop_assert_eq!(
            from_str_with::<Value>(&text, limits).unwrap_err().category(),
            ErrorCategory::Limit
        );
        prop_assert_eq!(
            Document::parse_with(&text, limits).unwrap_err().category(),
            ErrorCategory::Limit
        );
    }
}
