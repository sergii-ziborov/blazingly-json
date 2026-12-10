//! `Decimal` between blazingly-json (with `arbitrary_precision`) and serde_json
//! (with its `arbitrary_precision`, which is global to this build).
//!
//! Both hand a number that is not an in-range integer to a visitor as the
//! private token map, so a `Decimal` read through either crate keeps its digits
//! and scale, in every position: a typed field, a flattened struct, a tagged or
//! untagged enum, a `Value`. And a `Decimal` that either crate writes is read
//! back exactly by the other.
// Clippy would have the test shapes shortened; they are meant to read like the
// documentation.
#![allow(clippy::too_many_lines)]

use bj::Decimal;
use blazingly_json as bj;
use serde::{Deserialize, Serialize};

fn dec(text: &str) -> Decimal {
    text.parse()
        .unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

#[derive(Debug, Serialize, Deserialize)]
struct Typed {
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
struct Inner {
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
struct Flat {
    #[allow(dead_code)]
    id: u32,
    #[serde(flatten)]
    inner: Inner,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Tagged {
    Payment { amount: Decimal },
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Untagged {
    Payment { amount: Decimal },
}

#[derive(Debug, Serialize, Deserialize)]
struct Bare {
    #[serde(with = "blazingly_json::decimal::serde::number")]
    amount: Decimal,
}

/// Number tokens an amount may be written as. Each is read to the same digits
/// and scale by both crates (their spellings of `-0` and an exponent differ in
/// text, not in value or scale).
const AMOUNTS: &[&str] = &[
    "0",
    "7",
    "-7",
    "19.90",
    "0.10",
    "100",
    "-0.5",
    "12345.67",
    "1.000000000000000001",
    "0.100000000000000001",
    "19.900000000000001",
    "100.000000000000001",
    "0.1000000000000000000001",
    "123456789012345678901234567890",
    "-99999999999999999999999999999999999999",
    "99999999999999999999999999999999999999",
    "0.00000000000000000000000000000000000001",
    "123456789012345678.123456789012345678",
    "1.50e-2",
    "1E2",
    "2.5E+10",
];

fn expected(written: &str) -> Decimal {
    dec(written)
}

#[test]
fn both_crates_read_the_same_exact_decimal() {
    for written in AMOUNTS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let want = expected(written);

        let ours: Typed = bj::from_str(&input).unwrap();
        let theirs: Typed = serde_json::from_str(&input).unwrap();
        assert!(ours.amount.is_identical(want), "bj {written}");
        assert!(theirs.amount.is_identical(want), "serde_json {written}");

        // As strings, too (plain notation only).
        if !written.contains(['e', 'E']) {
            let input = format!(r#"{{"amount":"{written}"}}"#);
            let ours: Typed = bj::from_str(&input).unwrap();
            let theirs: Typed = serde_json::from_str(&input).unwrap();
            assert!(ours.amount.is_identical(want), "bj string {written}");
            assert!(
                theirs.amount.is_identical(want),
                "serde_json string {written}"
            );
        }
    }
}

#[test]
fn buffered_paths_are_exact_in_both_crates() {
    for written in AMOUNTS {
        let want = expected(written);

        let flat = format!(r#"{{"id":1,"amount":{written}}}"#);
        let ours: Flat = bj::from_str(&flat).unwrap();
        let theirs: Flat = serde_json::from_str(&flat).unwrap();
        assert!(ours.inner.amount.is_identical(want), "bj flatten {written}");
        assert!(
            theirs.inner.amount.is_identical(want),
            "serde_json flatten {written}"
        );

        let tagged = format!(r#"{{"type":"Payment","amount":{written}}}"#);
        let Tagged::Payment { amount } = bj::from_str(&tagged).unwrap();
        assert!(amount.is_identical(want), "bj tagged {written}");
        let Tagged::Payment { amount } = serde_json::from_str(&tagged).unwrap();
        assert!(amount.is_identical(want), "serde_json tagged {written}");

        let untagged = format!(r#"{{"amount":{written}}}"#);
        let Untagged::Payment { amount } = bj::from_str(&untagged).unwrap();
        assert!(amount.is_identical(want), "bj untagged {written}");
        let Untagged::Payment { amount } = serde_json::from_str(&untagged).unwrap();
        assert!(amount.is_identical(want), "serde_json untagged {written}");
    }
}

#[test]
fn values_carry_the_exact_number_in_both_crates() {
    for written in AMOUNTS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let want = expected(written);

        // blazingly-json `Value`: text kept, read exactly.
        let value: bj::Value = bj::from_str(&input).unwrap();
        assert!(
            value["amount"].as_decimal().unwrap().is_identical(want),
            "bj Value {written}"
        );
        let typed: Typed = bj::from_value(value).unwrap();
        assert!(typed.amount.is_identical(want), "bj from_value {written}");

        // serde_json `Value`. It visits an `f64` instead of the token when the
        // text is exactly how that `f64` prints (`-0.5`, `12345.67`), which a
        // `Decimal` refuses: an error then, never another amount.
        let value: serde_json::Value = serde_json::from_str(&input).unwrap();
        let float_spelled = written.contains('.')
            && written
                .parse::<f64>()
                .is_ok_and(|float| float.to_string() == *written);
        for (label, got) in [
            ("from_value", serde_json::from_value::<Typed>(value.clone())),
            // ... and a `&Value`, the serde value path of the other crate.
            ("&Value", Typed::deserialize(&value)),
        ] {
            match got {
                Ok(typed) => assert!(
                    typed.amount.is_identical(want) && !float_spelled,
                    "serde_json {label} {written}"
                ),
                Err(error) => {
                    assert!(float_spelled, "serde_json {label} {written}: {error}");
                    assert!(error.to_string().contains("binary float"), "{error}");
                }
            }
        }

        // A serde_json `Value` handed to blazingly-json's `Value` and back.
        let text = serde_json::to_string(&value).unwrap();
        let again: bj::Value = bj::from_str(&text).unwrap();
        let typed: Typed = bj::from_value(again).unwrap();
        assert!(typed.amount.is_identical(want), "round {written}");
    }
}

#[test]
fn what_one_crate_writes_the_other_reads_exactly() {
    for written in AMOUNTS {
        let want = expected(written);
        let typed = Typed { amount: want };

        // The default writes a string, in both.
        let ours = bj::to_string(&typed).unwrap();
        let theirs = serde_json::to_string(&typed).unwrap();
        assert_eq!(ours, theirs, "{written}");
        assert_eq!(ours, format!(r#"{{"amount":"{want}"}}"#));
        let back: Typed = serde_json::from_str(&ours).unwrap();
        assert!(back.amount.is_identical(want), "{written}");
        let back: Typed = bj::from_str(&theirs).unwrap();
        assert!(back.amount.is_identical(want), "{written}");

        // The number module: a bare number here, a string in serde_json.
        let bare = Bare { amount: want };
        let ours = bj::to_string(&bare).unwrap();
        assert_eq!(ours, format!(r#"{{"amount":{want}}}"#), "{written}");
        let back: Typed = serde_json::from_str(&ours).unwrap();
        assert!(
            back.amount.is_identical(want),
            "serde_json reads our number {written}"
        );
        let theirs = serde_json::to_string(&bare).unwrap();
        assert_eq!(theirs, format!(r#"{{"amount":"{want}"}}"#), "{written}");
        let back: Bare = bj::from_str(&theirs).unwrap();
        assert!(back.amount.is_identical(want), "{written}");

        // `to_value` in both: blazingly-json keeps the number text with the
        // feature; serde_json's `Value` holds the string.
        let value = bj::to_value(want).unwrap();
        assert!(value.is_number(), "{written}");
        assert_eq!(value.to_string(), want.to_string());
        let value = serde_json::to_value(want).unwrap();
        assert_eq!(value, serde_json::Value::String(want.to_string()));
    }
}

#[test]
fn bad_amounts_are_errors_in_both_crates() {
    for bad in [
        r#"{"amount":null}"#,
        r#"{"amount":true}"#,
        r#"{"amount":[1]}"#,
        r#"{"amount":"1e5"}"#,
        r#"{"amount":""}"#,
        r#"{"amount":999999999999999999999999999999999999999}"#,
        r#"{"amount":0.000000000000000000000000000000000000001}"#,
        r#"{"amount":1e400}"#,
    ] {
        assert!(bj::from_str::<Typed>(bad).is_err(), "bj {bad}");
        assert!(
            serde_json::from_str::<Typed>(bad).is_err(),
            "serde_json {bad}"
        );
    }
}
