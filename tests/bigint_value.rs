//! Integers outside `i64`/`u64` in a `Value`: read from the parser's number
//! token without building an object around it, and kept as the integer itself
//! up to 120 bits (no allocation) and as its digits beyond. Every spelling,
//! every digit count and every way to build one must give the same exact
//! number. `tests/bigint.rs` and `tests/bigint_parse.rs` cover the rest.
// Exact float results are intended: the std parser is the oracle for rounding.
// Local types sit next to the one test that uses them.
#![allow(clippy::float_cmp, clippy::items_after_statements)]

use blazingly_json::{from_str, from_value, to_string, to_value, Decimal, Document, Number, Value};

/// A canonical integer of `length` digits: the first digit is never zero and the
/// rest come from `seed`, so every digit count is tried with varied digits.
fn digits(length: usize, seed: u64) -> String {
    let mut state = seed | 1;
    let mut text = String::new();
    for index in 0..length {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let digit = u8::try_from((state >> 33) % 10).unwrap();
        let digit = if index == 0 { 1 + digit % 9 } else { digit };
        text.push(char::from(b'0' + digit));
    }
    text
}

/// Everything a `Number` says about the integer `text`, against what `std`
/// says, however the number was built.
fn check_number(number: &Number, text: &str) {
    assert_eq!(number.to_string(), text);
    assert_eq!(number.as_str(), text);
    assert_eq!(format!("{number}"), text);
    assert_eq!(to_string(number).unwrap(), text);
    assert_eq!(number.as_i128(), text.parse::<i128>().ok(), "{text}");
    assert_eq!(number.as_u128(), text.parse::<u128>().ok(), "{text}");
    assert_eq!(number.as_i64(), text.parse::<i64>().ok(), "{text}");
    assert_eq!(number.as_u64(), text.parse::<u64>().ok(), "{text}");
    assert_eq!(number.is_i64(), text.parse::<i64>().is_ok(), "{text}");
    assert_eq!(number.is_u64(), text.parse::<u64>().is_ok(), "{text}");
    assert!(!number.is_f64(), "{text}");
    let expected = text.parse::<f64>().ok().filter(|value| value.is_finite());
    assert_eq!(number.as_f64(), expected, "{text}");
    assert_eq!(number.as_decimal(), text.parse::<Decimal>().ok(), "{text}");
    assert_eq!(number.as_decimal_lossy(), number.as_decimal(), "{text}");
    assert_eq!(number.clone(), *number);
    if !number.is_i64() && !number.is_u64() {
        assert_eq!(format!("{number:?}"), format!("Number(Text({text:?}))"));
    }
}

/// The same integer from every route into a `Value`.
fn check_integer(text: &str) {
    let json = format!("[{text}]");
    let value: Value = from_str(&json).unwrap();
    let Value::Array(items) = &value else {
        panic!("not an array: {value:?}")
    };
    let Value::Number(number) = &items[0] else {
        panic!("not a number: {text}")
    };
    check_number(number, text);
    assert_eq!(to_string(&value).unwrap(), json);

    // The text parser, `Number::from_str`, a `Document`, and a `Value` read
    // back from a `Value` agree.
    assert_eq!(&text.parse::<Number>().unwrap(), number, "{text}");
    let document = Document::parse(&json).unwrap();
    assert_eq!(document.to_value(), value, "{text}");
    assert_eq!(from_value::<Value>(value.clone()).unwrap(), value, "{text}");
    assert_eq!(to_value(&value).unwrap(), value, "{text}");
    assert_eq!(from_value::<Number>(items[0].clone()).unwrap(), *number);
    // The bytes and the reader route.
    assert_eq!(
        blazingly_json::from_slice::<Value>(json.as_bytes()).unwrap(),
        value
    );
    #[cfg(feature = "std")]
    assert_eq!(
        blazingly_json::from_reader::<_, Value>(json.as_bytes()).unwrap(),
        value
    );

    // `serde_json` writes the same digits for a 128-bit integer (with
    // `arbitrary_precision` this crate writes the token struct instead).
    #[cfg(not(feature = "arbitrary_precision"))]
    if text.parse::<i128>().is_ok() || text.parse::<u128>().is_ok() {
        assert_eq!(serde_json::to_string(&value).unwrap(), json);
    }

    // An integer from a primitive is the same number as the parsed one.
    if let Ok(wide) = text.parse::<i128>() {
        assert_eq!(&Number::from(wide), number, "{text}");
        assert_eq!(Number::from_i128(wide).as_ref(), Some(number));
        assert_eq!(Value::from(wide), items[0]);
    }
    if let Ok(wide) = text.parse::<u128>() {
        assert_eq!(&Number::from(wide), number, "{text}");
        assert_eq!(Number::from_u128(wide).as_ref(), Some(number));
    }

    // Typed targets read it exactly.
    if let Ok(wide) = text.parse::<i128>() {
        assert_eq!(from_value::<i128>(items[0].clone()).unwrap(), wide);
        assert_eq!(from_str::<i128>(text).unwrap(), wide);
    }
    if let Ok(wide) = text.parse::<u128>() {
        assert_eq!(from_value::<u128>(items[0].clone()).unwrap(), wide);
        assert_eq!(from_str::<u128>(text).unwrap(), wide);
    }
}

#[test]
fn every_digit_count_is_read_and_written_exactly() {
    for length in 1..=60 {
        for seed in 0..6 {
            let magnitude = digits(length, seed);
            check_integer(&magnitude);
            check_integer(&format!("-{magnitude}"));
        }
        // The extremes of a digit count.
        check_integer(&"9".repeat(length));
        check_integer(&format!("-{}", "9".repeat(length)));
        check_integer(&format!("1{}", "0".repeat(length - 1)));
        check_integer(&format!("-1{}", "0".repeat(length - 1)));
    }
}

#[test]
fn the_edges_of_each_representation_are_exact() {
    let two_120 = 1_u128 << 120;
    let mut edges: Vec<String> = Vec::new();
    for value in [
        i128::from(i64::MIN),
        i128::from(i64::MIN) - 1,
        i128::from(i64::MIN) + 1,
        i128::from(i64::MAX),
        i128::from(i64::MAX) + 1,
        i128::from(u64::MAX) - 1,
        i128::from(u64::MAX),
        i128::from(u64::MAX) + 1,
        i128::from(u64::MAX) + 2,
        i128::MIN,
        i128::MIN + 1,
        i128::MAX,
        i128::MAX - 1,
    ] {
        edges.push(value.to_string());
    }
    for value in [u128::MAX, u128::MAX - 1, u128::from(u64::MAX) + 1] {
        edges.push(value.to_string());
    }
    // Around 2^120 (where the integer stops fitting the number) and 10^36 (the
    // largest digit count that always does), on both sides of zero.
    for around in [
        two_120 - 1,
        two_120,
        two_120 + 1,
        10_u128.pow(36) - 1,
        10_u128.pow(36),
        10_u128.pow(36) + 1,
        10_u128.pow(37) - 1,
        10_u128.pow(37),
        10_u128.pow(38) - 1,
        10_u128.pow(38),
    ] {
        edges.push(around.to_string());
        edges.push(format!("-{around}"));
    }
    // 19 and 20 digits that do and do not fit 64 bits.
    for text in [
        "9223372036854775807",
        "9223372036854775808",
        "-9223372036854775808",
        "-9223372036854775809",
        "18446744073709551615",
        "18446744073709551616",
        "-18446744073709551615",
        "-18446744073709551616",
        "10000000000000000000",
        "-10000000000000000000",
        "99999999999999999999",
        "-99999999999999999999",
    ] {
        edges.push(text.to_string());
    }
    for text in &edges {
        check_integer(text);
    }
}

#[test]
fn the_representation_is_canonical_so_equality_is_by_value() {
    let from_text: Number = "340282366920938463463374607431768211455".parse().unwrap();
    assert_eq!(from_text, Number::from(u128::MAX));
    let wide: Number = "123456789012345678901234567890".parse().unwrap();
    assert_eq!(
        wide,
        Number::from(123_456_789_012_345_678_901_234_567_890_u128)
    );
    assert_ne!(
        wide,
        Number::from(123_456_789_012_345_678_901_234_567_891_u128)
    );
    assert_ne!(
        wide,
        Number::from(-123_456_789_012_345_678_901_234_567_890_i128)
    );
    let negative: Number = "-123456789012345678901234567890".parse().unwrap();
    assert_eq!(
        negative,
        Number::from(-123_456_789_012_345_678_901_234_567_890_i128)
    );
    assert_ne!(negative, wide);
    // A wide integer is not the float it rounds to.
    assert_ne!(wide, Number::from_f64(1.234_567_890_123_456_8e29).unwrap());
    assert_ne!(wide, Number::from(u64::MAX));
}

#[test]
fn a_wide_number_stays_two_words() {
    assert_eq!(std::mem::size_of::<Value>(), 32);
    #[cfg(not(feature = "arbitrary_precision"))]
    assert_eq!(std::mem::size_of::<Number>(), 16);
}

#[test]
fn a_wide_integer_in_a_typed_reader_and_in_flattened_data() {
    use std::collections::BTreeMap;

    #[derive(Debug, serde::Deserialize)]
    struct Flat {
        id: u32,
        #[serde(flatten)]
        rest: BTreeMap<String, Value>,
    }
    let text = r#"{"id":1,"big":123456789012345678901234567890,"neg":-1234567890123456789012345678901234567890}"#;
    let flat: Flat = from_str(text).unwrap();
    assert_eq!(flat.id, 1);
    check_number(
        flat.rest["big"].as_number().unwrap(),
        "123456789012345678901234567890",
    );
    check_number(
        flat.rest["neg"].as_number().unwrap(),
        "-1234567890123456789012345678901234567890",
    );

    #[derive(Debug, serde::Deserialize)]
    #[serde(untagged)]
    enum Either {
        Value(Value),
    }
    let Either::Value(value) = from_str("123456789012345678901234567890").unwrap();
    check_number(value.as_number().unwrap(), "123456789012345678901234567890");
    let Either::Value(value) =
        from_str("[-123456789012345678901234567890,1.5,{\"a\":12345678901234567890123}]").unwrap();
    assert_eq!(
        to_string(&value).unwrap(),
        "[-123456789012345678901234567890,1.5,{\"a\":12345678901234567890123}]"
    );

    #[derive(Debug, serde::Deserialize)]
    #[serde(tag = "kind")]
    enum Tagged {
        Big { n: Value },
    }
    let Tagged::Big { n } =
        from_str(r#"{"kind":"Big","n":123456789012345678901234567890}"#).unwrap();
    check_number(n.as_number().unwrap(), "123456789012345678901234567890");
}

// With `arbitrary_precision` the token is strict, and `tests/arbitrary_precision.rs`
// covers it.
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn an_object_that_looks_like_the_token_is_read_as_it_always_was() {
    const KEY: &str = "$serde_json::private::Number";
    let wide = "123456789012345678901234567890";
    // Parsed objects are compared with a `Document`'s, which applies the same
    // rule: they must never disagree.
    let agree = |json: &str| -> Value {
        let value: Value = from_str(json).unwrap();
        assert_eq!(Document::parse(json).unwrap().to_value(), value, "{json}");
        assert_eq!(
            to_string(&from_str::<Value>(&to_string(&value).unwrap()).unwrap()).unwrap(),
            to_string(&value).unwrap(),
            "{json}"
        );
        value
    };

    // The one-member object that holds the digits of a wide integer is the
    // number (without `arbitrary_precision`, the only one that is).
    for text in [
        wide,
        "-123456789012345678901234567890",
        "1234567890123456789012345678901234567890",
    ] {
        let value = agree(&format!(r#"{{"{KEY}":"{text}"}}"#));
        check_number(value.as_number().expect("the token is a number"), text);
    }

    // Anything else stays an object.
    for json in [
        // in range, not the digits of a wide integer
        format!(r#"{{"{KEY}":"123"}}"#),
        format!(r#"{{"{KEY}":"18446744073709551615"}}"#),
        format!(r#"{{"{KEY}":"-9223372036854775808"}}"#),
        // not an integer, not canonical, not text
        format!(r#"{{"{KEY}":"1e30"}}"#),
        format!(r#"{{"{KEY}":"{wide}.5"}}"#),
        format!(r#"{{"{KEY}":"0123456789012345678901"}}"#),
        format!(r#"{{"{KEY}":"+{wide}"}}"#),
        format!(r#"{{"{KEY}":" {wide}"}}"#),
        format!(r#"{{"{KEY}":"{wide}x"}}"#),
        format!(r#"{{"{KEY}":"-0"}}"#),
        format!(r#"{{"{KEY}":"-"}}"#),
        format!(r#"{{"{KEY}":""}}"#),
        format!(r#"{{"{KEY}":5}}"#),
        format!(r#"{{"{KEY}":null}}"#),
        format!(r#"{{"{KEY}":true}}"#),
        format!(r#"{{"{KEY}":[1]}}"#),
        format!(r#"{{"{KEY}":{{"a":"{wide}"}}}}"#),
        // more than the token
        format!(r#"{{"{KEY}":"{wide}","a":1}}"#),
        format!(r#"{{"a":1,"{KEY}":"{wide}"}}"#),
        // the key in another spelling
        format!(r#"{{"$serde_json::private::number":"{wide}"}}"#),
        format!(r#"{{"$serde_json::private::Number ":"{wide}"}}"#),
    ] {
        let value = agree(&json);
        let Value::Object(object) = &value else {
            panic!("{json} should be an object, found {value:?}");
        };
        assert_ne!(object.len(), 0, "{json}");
    }

    // JSON escapes are decoded before the text is looked at.
    let escaped = |text: &str| format!(r#"{{"{KEY}":"{text}"}}"#);
    let value = agree(&escaped(&format!("{wide}\\u0030")));
    check_number(value.as_number().unwrap(), &format!("{wide}0"));
    let value = agree(&escaped(&format!("\\u002d{wide}")));
    check_number(value.as_number().unwrap(), &format!("-{wide}"));
    let value = agree(&escaped(&format!("{wide}\\u002e5")));
    assert!(matches!(value, Value::Object(_)));
    let value = agree(&format!(
        "{{\"\\u0024serde_json::private::Number\":\"{wide}\"}}"
    ));
    check_number(value.as_number().unwrap(), wide);

    // The digits as the value of a number object are the number inside it.
    {
        let value = agree(&format!(r#"{{"{KEY}":{wide}}}"#));
        let Value::Object(object) = &value else {
            panic!("an object is expected");
        };
        check_number(object[KEY].as_number().unwrap(), wide);
        let value = agree(&format!(r#"{{"{KEY}":{{"{KEY}":"{wide}"}}}}"#));
        let Value::Object(object) = &value else {
            panic!("an object is expected");
        };
        check_number(object[KEY].as_number().unwrap(), wide);
        // A repeated key keeps the last value, as any object does, and is the
        // number when that makes it the token alone.
        let value = agree(&format!(r#"{{"{KEY}":"1","{KEY}":"{wide}"}}"#));
        check_number(value.as_number().expect("the last digits"), wide);
        let value = agree(&format!(r#"{{"{KEY}":"{wide}","{KEY}":"1"}}"#));
        assert!(matches!(&value, Value::Object(object) if object.len() == 1));
        let value = agree(&format!(
            r#"{{"{KEY}":"{wide}","{KEY}":"1234567890123456789012","a":1}}"#
        ));
        let Value::Object(object) = &value else {
            panic!("an object is expected");
        };
        assert_eq!(object.len(), 2);
        assert_eq!(object[KEY].as_str(), Some("1234567890123456789012"));
    }
}

// The digits of a wide integer that turn out to belong to a larger object are
// kept as the string they were, whatever their length: short ones come back
// from the parser's stack copy, the longest from the number's own text.
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn the_text_of_a_token_that_is_not_alone_comes_back_as_it_was() {
    const KEY: &str = "$serde_json::private::Number";
    for length in 19..=50 {
        for text in [
            digits(length, 7),
            format!("-{}", digits(length, 8)),
            format!("1{}", "0".repeat(length - 1)),
            "9".repeat(length),
        ] {
            for json in [
                format!(r#"{{"{KEY}":"{text}","a":1}}"#),
                format!(r#"{{"{KEY}":"{text}","{KEY}":"2"}}"#),
            ] {
                let value: Value = from_str(&json).unwrap();
                let Value::Object(object) = &value else {
                    panic!("{json} should be an object");
                };
                let expected = if json.contains(r#""2""#) { "2" } else { &text };
                assert_eq!(object[KEY].as_str(), Some(expected), "{json}");
                assert_eq!(Document::parse(&json).unwrap().to_value(), value, "{json}");
            }
        }
    }
}

#[test]
fn a_wide_integer_has_no_hidden_precision_loss_through_text_or_value() {
    // Written and read again, a whole array of them is the same bytes.
    let items: Vec<String> = (19..=50)
        .flat_map(|length| {
            [
                digits(length, u64::try_from(length).unwrap()),
                format!("-{}", digits(length, 99)),
            ]
        })
        .collect();
    let json = format!("[{}]", items.join(","));
    let value: Value = from_str(&json).unwrap();
    assert_eq!(to_string(&value).unwrap(), json);
    assert_eq!(to_string(&value.clone()).unwrap(), json);
    let Value::Array(numbers) = &value else {
        panic!("an array is expected");
    };
    assert_eq!(numbers.len(), items.len());
    for (number, text) in numbers.iter().zip(&items) {
        // 19 and 20 digits are not always wide: whatever it is, it is exact.
        assert_eq!(number.as_number().unwrap().to_string(), *text);
    }
    assert_eq!(Document::parse(&json).unwrap().to_value(), value);
}

#[test]
fn a_number_at_the_edge_of_the_short_integer_scan_is_read_as_what_it_is() {
    // The parser's quick path reads at most 18 digits; the 19th decides it.
    for digits in 15..=22 {
        let integer = "7".repeat(digits);
        for text in [
            integer.clone(),
            format!("-{integer}"),
            format!("{integer}.5"),
            format!("-{integer}.25"),
            format!("{integer}e2"),
            format!("{integer}E-3"),
        ] {
            for json in [
                text.clone(),
                format!("[{text}]"),
                format!("[{text},{text}]"),
                format!("[1,{text},2]"),
                format!(" [ {text} , 3 ] "),
            ] {
                let value: Value = from_str(&json).unwrap();
                assert_eq!(Document::parse(&json).unwrap().to_value(), value, "{json}");
                let first = match &value {
                    Value::Array(items) => items
                        .iter()
                        .find(|item| item.as_number().is_some_and(|n| n.to_string() != "1"))
                        .cloned()
                        .unwrap_or(Value::Null),
                    other => other.clone(),
                };
                let number = first.as_number().expect("a number");
                if text.contains(['.', 'e', 'E']) {
                    assert_eq!(number.as_f64(), text.parse::<f64>().ok(), "{json}");
                } else {
                    check_number(number, &text);
                }
            }
        }
    }
    // Input that ends inside the scan is an error, not a wrong number.
    for digits in [1, 17, 18, 19, 20, 21] {
        let text = format!("[{}", "9".repeat(digits));
        assert!(from_str::<Value>(&text).is_err(), "{text}");
    }
    // A leading zero is still not a number, however long.
    assert!(from_str::<Value>("[0123456789012345678901234]").is_err());
    assert!(from_str::<Value>("[-0123456789012345678901234]").is_err());
}
