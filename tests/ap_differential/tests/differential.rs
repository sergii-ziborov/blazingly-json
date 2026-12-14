//! blazingly-json with `arbitrary_precision` against serde_json with
//! `arbitrary_precision`.
//!
//! Both keep a number that is not an in-range integer as its text and hand it
//! to visitors through the private token `$serde_json::private::Number`, so
//! values pass between the two crates in both directions. Two spellings
//! differ, on purpose: blazingly-json keeps every number token verbatim,
//! where serde_json's parser turns `-0` into `0` and writes an exponent as
//! `e` with an explicit sign (`1E2` -> `1e+2`). `serde_json_spelling` maps
//! one to the other; everything else must match exactly.

use blazingly_json as bj;
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};

const FORTY_DIGITS: &str = "1234567890123456789012345678901234567890";

/// Number tokens: in-range and wide integers, `-0`, exponent spellings,
/// trailing zeros, values that overflow or underflow `f64`.
fn numbers() -> Vec<String> {
    let mut numbers: Vec<String> = [
        "0",
        "-0",
        "7",
        "-7",
        "0.10",
        "1.0",
        "1.00",
        "1E2",
        "1e2",
        "1e+2",
        "1E-2",
        "-0.0",
        "-0.0e-0",
        "0e0",
        "2.5E+10",
        "1.5e9999",
        "-1.5e9999",
        "123e-10000000",
        "1e-400",
        "3.14159265358979323846264338327950288",
        "9007199254740993",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775808",
        "-9223372036854775809",
        "340282366920938463463374607431768211455",
        "340282366920938463463374607431768211456",
        "-170141183460469231731687303715884105728",
        "-170141183460469231731687303715884105729",
    ]
    .iter()
    .map(|text| (*text).to_owned())
    .collect();
    numbers.push(FORTY_DIGITS.to_owned());
    numbers.push(format!("-{FORTY_DIGITS}"));
    numbers.push(format!("{FORTY_DIGITS}.{FORTY_DIGITS}e-{FORTY_DIGITS}"));
    numbers
}

/// How serde_json's parser spells a number token that blazingly-json keeps
/// verbatim.
fn serde_json_spelling(text: &str) -> String {
    if text == "-0" {
        return "0".to_owned();
    }
    match text.find(['e', 'E']) {
        None => text.to_owned(),
        Some(at) => {
            let exponent = &text[at + 1..];
            let sign = if exponent.starts_with(['+', '-']) {
                ""
            } else {
                "+"
            };
            format!("{}e{sign}{exponent}", &text[..at])
        }
    }
}

/// A compact document with every number in arrays and object members, the
/// members sorted by key (as both crates' maps keep them).
fn render(numbers: &[String]) -> String {
    let mut members = numbers
        .iter()
        .enumerate()
        .map(|(index, number)| (format!("n{index}"), number))
        .collect::<Vec<_>>();
    members.sort();
    let members = members
        .iter()
        .map(|(key, number)| format!("\"{key}\":{number}"))
        .collect::<Vec<_>>()
        .join(",");
    format!(
        "{{\"list\":[{}],\"members\":{{{members}}},\"nested\":[[{}]]}}",
        numbers.join(","),
        numbers.join(",")
    )
}

fn document() -> String {
    render(&numbers())
}

/// The document as serde_json's parser writes it back.
fn document_in_serde_json_spelling() -> String {
    let numbers = numbers()
        .iter()
        .map(|number| serde_json_spelling(number))
        .collect::<Vec<_>>();
    render(&numbers)
}

#[test]
fn every_number_matches_serde_json() {
    for text in numbers() {
        let ours: bj::Number = bj::from_str(&text).unwrap();
        let theirs: serde_json::Number = serde_json::from_str(&text).unwrap();

        assert_eq!(ours.to_string(), text, "ours keeps {text} verbatim");
        assert_eq!(ours.as_str(), text.as_str());
        assert_eq!(
            serde_json_spelling(&text),
            theirs.to_string(),
            "spelling of {text}"
        );
        assert_eq!(bj::to_string(&ours).unwrap(), text);
        assert_eq!(serde_json::to_string(&theirs).unwrap(), theirs.to_string());

        if text == "-0" {
            // serde_json reads `-0` as the integer 0; here it stays a float,
            // as without the feature.
            assert_eq!(ours.as_f64().map(f64::to_bits), Some((-0.0_f64).to_bits()));
            assert!(ours.is_f64() && !theirs.is_f64());
            assert_eq!(theirs.as_u64(), Some(0));
            continue;
        }
        assert_eq!(
            ours.as_f64().map(f64::to_bits),
            theirs.as_f64().map(f64::to_bits),
            "as_f64 of {text}"
        );
        assert_eq!(ours.as_i64(), theirs.as_i64(), "as_i64 of {text}");
        assert_eq!(ours.as_u64(), theirs.as_u64(), "as_u64 of {text}");
        assert_eq!(ours.as_i128(), theirs.as_i128(), "as_i128 of {text}");
        assert_eq!(ours.as_u128(), theirs.as_u128(), "as_u128 of {text}");
        assert_eq!(ours.is_i64(), theirs.is_i64(), "is_i64 of {text}");
        assert_eq!(ours.is_u64(), theirs.is_u64(), "is_u64 of {text}");
        assert_eq!(ours.is_f64(), theirs.is_f64(), "is_f64 of {text}");

        let parsed: bj::Number = text.parse().unwrap();
        assert_eq!(parsed, ours);
        let their_parsed: serde_json::Number = text.parse().unwrap();
        assert_eq!(their_parsed, theirs);
    }
}

#[test]
fn values_pass_between_the_crates_in_both_directions() {
    let input = document();
    let expected_ours = bj::to_string(&bj::from_str::<bj::Value>(&input).unwrap()).unwrap();
    assert_eq!(expected_ours, input, "the document is compact and sorted");
    let expected_theirs = document_in_serde_json_spelling();
    let theirs: serde_json::Value = serde_json::from_str(&input).unwrap();
    assert_eq!(serde_json::to_string(&theirs).unwrap(), expected_theirs);

    // serde_json's Value from our text deserializer: serde_json re-parses the
    // text it is handed, so it has its own spelling, and the same numbers.
    let mut deserializer = bj::Deserializer::from_str(&input);
    let their_value = serde_json::Value::deserialize(&mut deserializer).unwrap();
    deserializer.end().unwrap();
    assert_eq!(their_value, theirs);
    assert_eq!(
        serde_json::to_string(&their_value).unwrap(),
        expected_theirs
    );
    assert_eq!(bj::to_string(&their_value).unwrap(), expected_theirs);

    // Our Value from serde_json's text deserializer keeps the text it is
    // handed: serde_json's spelling.
    let mut deserializer = serde_json::Deserializer::from_str(&input);
    let our_value = bj::Value::deserialize(&mut deserializer).unwrap();
    deserializer.end().unwrap();
    assert_eq!(bj::to_string(&our_value).unwrap(), expected_theirs);
    assert_eq!(serde_json::to_string(&our_value).unwrap(), expected_theirs);

    // Value to Value, through each crate's value serializer and deserializer.
    let ours: bj::Value = bj::from_str(&input).unwrap();
    let converted: serde_json::Value = bj::from_value(ours.clone()).unwrap();
    assert_eq!(converted, theirs);
    let converted: serde_json::Value = serde_json::to_value(&ours).unwrap();
    assert_eq!(converted, theirs);
    let back: bj::Value = serde_json::from_value(converted).unwrap();
    assert_eq!(back, our_value);
    let back: bj::Value = bj::to_value(&theirs).unwrap();
    assert_eq!(back, our_value);
    let back: bj::Value = bj::to_value(&ours).unwrap();
    assert_eq!(back, ours, "our value serializer keeps our spelling");
    let back: bj::Value = bj::from_value(ours.clone()).unwrap();
    assert_eq!(back, ours, "our value deserializer keeps our spelling");

    // Numbers on their own.
    for text in numbers() {
        let ours: bj::Number = bj::from_str(&text).unwrap();
        let theirs: serde_json::Number = serde_json::from_str(&text).unwrap();
        let ours_as_theirs: serde_json::Number = bj::from_value(bj::Value::Number(ours.clone()))
            .unwrap_or_else(|error| panic!("{text}: {error}"));
        assert_eq!(ours_as_theirs, theirs);
        let theirs_as_ours: bj::Number =
            serde_json::from_value(serde_json::Value::Number(theirs.clone()))
                .unwrap_or_else(|error| panic!("{text}: {error}"));
        assert_eq!(theirs_as_ours.to_string(), theirs.to_string());
        assert_eq!(bj::to_string(&theirs).unwrap(), theirs.to_string());
        assert_eq!(serde_json::to_string(&ours).unwrap(), text);
    }
}

#[test]
fn documents_serialize_numbers_verbatim_through_both_serializers() {
    let input = document();
    let document = bj::Document::parse(&input).unwrap();
    assert_eq!(bj::to_string(&document).unwrap(), input);
    assert_eq!(serde_json::to_string(&document).unwrap(), input);
    assert_eq!(
        document.to_value(),
        bj::from_str::<bj::Value>(&input).unwrap()
    );
}

#[test]
fn integers_in_range_are_still_visited_natively() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Id {
        Number(u64),
        Text(String),
    }

    for text in ["5", "18446744073709551615"] {
        assert_eq!(
            bj::from_str::<Id>(text).unwrap(),
            serde_json::from_str::<Id>(text).unwrap()
        );
    }
    // Both crates hand a float to an untagged enum as the token map, which
    // an f64 variant does not accept: the documented cost of the feature.
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)]
    enum Float {
        Number(f64),
        Text(String),
    }
    assert!(bj::from_str::<Float>("5.5").is_err());
    assert!(serde_json::from_str::<Float>("5.5").is_err());
}

#[test]
fn values_visit_numbers_like_serde_json_values() {
    // From a Value (not from text), serde_json visits a wide integer as
    // u128/i128 and a float whose text is its f64's shortest spelling as f64.
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Any {
        Signed(i64),
        Wide(u128),
        Float(f64),
        Text(String),
    }
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(untagged)]
    enum Float {
        Number(f64),
        Text(String),
    }
    for text in [
        "1.5",
        "2.25",
        "1.0",
        "0.1",
        "-0.0",
        "1.00",
        "1e2",
        "1E400",
        "0",
        "100000000000000000000",
        "340282366920938463463374607431768211455",
        "-170141183460469231731687303715884105729",
    ] {
        let ours: bj::Value = bj::from_str(text).unwrap();
        let theirs: serde_json::Value = serde_json::from_str(text).unwrap();
        let ours_any = bj::from_value::<Any>(ours.clone()).map_err(|error| error.to_string());
        let theirs_any =
            serde_json::from_value::<Any>(theirs.clone()).map_err(|error| error.to_string());
        assert_eq!(ours_any, theirs_any, "{text}");
        let back: bj::Value = bj::from_value(ours.clone()).unwrap();
        assert_eq!(back, ours, "{text}");
        assert_eq!(bj::to_string(&back).unwrap(), text, "{text}");
    }
    // The documented exception: serde_json's parser reads -0 as the integer
    // 0; here it stays the text -0, a float, and reaches `deserialize_any`
    // as the token map, which no variant above accepts.
    let ours: bj::Value = bj::from_str("-0").unwrap();
    assert!(bj::from_value::<Any>(ours).is_err());
    let theirs: serde_json::Value = serde_json::from_str("-0").unwrap();
    assert_eq!(
        serde_json::from_value::<Any>(theirs).unwrap(),
        Any::Signed(0)
    );

    let ours: bj::Value = bj::from_str("[1.5, 2.25]").unwrap();
    let theirs: serde_json::Value = serde_json::from_str("[1.5, 2.25]").unwrap();
    assert_eq!(
        bj::from_value::<Vec<Float>>(ours).unwrap(),
        serde_json::from_value::<Vec<Float>>(theirs).unwrap()
    );
}
fn suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../json_test_suite/test_parsing")
}

fn same_value(ours: &bj::Value, theirs: &serde_json::Value) -> bool {
    match (ours, theirs) {
        (bj::Value::Null, serde_json::Value::Null) => true,
        (bj::Value::Bool(left), serde_json::Value::Bool(right)) => left == right,
        (bj::Value::String(left), serde_json::Value::String(right)) => left == right,
        (bj::Value::Number(left), serde_json::Value::Number(right)) => {
            serde_json_spelling(&left.as_str()) == right.as_str()
        }
        (bj::Value::Array(left), serde_json::Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_value(left, right))
        }
        (bj::Value::Object(left), serde_json::Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, left)| right.get(key).is_some_and(|right| same_value(left, right)))
        }
        _ => false,
    }
}

/// Every y_ and n_ fixture, and every i_number_ fixture: both accept or both
/// reject, and accepted documents hold the same values.
#[test]
fn json_test_suite_acceptance_matches_serde_json() {
    let mut checked = 0;
    for entry in fs::read_dir(suite_dir()).expect("JSONTestSuite fixtures") {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if !(name.starts_with("y_") || name.starts_with("n_") || name.starts_with("i_number_")) {
            continue;
        }
        let bytes = fs::read(&path).unwrap();
        let ours = bj::from_slice::<bj::Value>(&bytes);
        let theirs = serde_json::from_slice::<serde_json::Value>(&bytes);
        match (&ours, &theirs) {
            (Ok(ours), Ok(theirs)) => assert!(same_value(ours, theirs), "{name}"),
            (Err(_), Err(_)) => {}
            _ => panic!("{name}: ours {ours:?}, serde_json {theirs:?}"),
        }
        if name.starts_with("i_number_") {
            assert!(ours.is_ok(), "{name} is accepted with arbitrary_precision");
            let document = bj::Document::parse_slice(&bytes).unwrap();
            assert_eq!(document.to_value(), *ours.as_ref().unwrap(), "{name}");
        }
        checked += 1;
    }
    assert!(checked > 250, "only {checked} fixtures found");
}

/// Number equality agrees with `serde_json`'s with both features on, where a
/// number is its JSON text: over every pair of numbers parsed from text (in
/// the spellings both parsers keep) and built from floats (whose shortest
/// texts both float printers spell alike), the zeros included.
#[test]
fn number_equality_matches_serde_json() {
    let mut pairs: Vec<(bj::Number, serde_json::Number)> = Vec::new();
    for text in numbers() {
        if serde_json_spelling(&text) != text {
            continue;
        }
        let (Ok(ours), Ok(theirs)) = (
            text.parse::<bj::Number>(),
            serde_json::from_str::<serde_json::Number>(&text),
        ) else {
            continue;
        };
        pairs.push((ours, theirs));
    }
    for value in [
        0.0, -0.0, 0.1, 1.0, -1.0, 0.5, 2.5e10, 1e-7, 1e300, 123.456, -0.0625,
    ] {
        let ours = bj::Number::from_f64(value).unwrap();
        let theirs = serde_json::Number::from_f64(value).unwrap();
        if ours.to_string() != theirs.to_string() {
            continue;
        }
        // The float itself, and its printed text parsed back.
        pairs.push((ours.to_string().parse().unwrap(), theirs.to_string().parse().unwrap()));
        pairs.push((ours, theirs));
    }
    assert!(pairs.len() > 30, "{}", pairs.len());
    for (ours_a, theirs_a) in &pairs {
        for (ours_b, theirs_b) in &pairs {
            assert_eq!(
                ours_a == ours_b,
                theirs_a == theirs_b,
                "{ours_a:?} {ours_b:?} / {theirs_a} {theirs_b}"
            );
        }
    }
    assert_ne!(bj::Number::from_f64(0.0), bj::Number::from_f64(-0.0));
    assert_ne!(
        serde_json::Number::from_f64(0.0),
        serde_json::Number::from_f64(-0.0)
    );
}