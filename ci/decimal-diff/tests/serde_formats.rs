//! `Decimal` through serde formats other than JSON text: TOML, CBOR and
//! `serde_json` (without its `arbitrary_precision`), written and read by each.
//!
//! The contract is the same as everywhere: what a format writes is a string,
//! which every format reads back exactly; a number that arrives as a float
//! is an error, never a different amount. (A format that carries a fractional
//! number only as a binary float, as TOML does, cannot hand over the digits
//! that were written.)

use blazingly_json::Decimal;
use serde::{Deserialize, Serialize};

fn dec(text: &str) -> Decimal {
    text.parse()
        .unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

#[derive(Debug, Serialize, Deserialize)]
struct Pay {
    amount: Decimal,
}

#[derive(Debug, Serialize, Deserialize)]
struct PayNumber {
    #[serde(with = "blazingly_json::decimal::serde::number")]
    amount: Decimal,
}

#[derive(Debug, Serialize, Deserialize)]
struct PayLenient {
    #[serde(with = "blazingly_json::decimal::serde::lenient")]
    amount: Decimal,
}

const HARD: &[&str] = &[
    "0",
    "19.90",
    "-0.01",
    "1.000000000000000001",
    "0.12345678901234567",
    "99999999999999999999999999999999999999",
    "0.00000000000000000000000000000000000001",
    "123456789012345678.123456789012345678",
];

#[test]
fn toml_writes_a_string_and_reads_it_back_exactly() {
    for written in HARD {
        let pay = Pay {
            amount: dec(written),
        };
        let text = toml::to_string(&pay).unwrap();
        assert_eq!(text.trim(), format!(r#"amount = "{written}""#));
        let back: Pay = toml::from_str(&text).unwrap();
        assert!(back.amount.is_identical(pay.amount), "{written}");
        // The number module writes a string in TOML too.
        let number = PayNumber { amount: pay.amount };
        assert_eq!(toml::to_string(&number).unwrap(), text);
        let back: PayNumber = toml::from_str(&text).unwrap();
        assert!(back.amount.is_identical(pay.amount), "{written}");
    }
}

#[test]
fn toml_floats_are_an_error_never_another_amount() {
    // A TOML float is an f64: `1.000000000000000001` is the double 1.0.
    for text in [
        "amount = 1.000000000000000001",
        "amount = 19.90",
        "amount = 19.900000000000001",
        "amount = 0.1",
        "amount = 1e5",
    ] {
        let got = toml::from_str::<Pay>(text);
        assert!(got.is_err(), "{text}: {got:?}");
        assert!(
            got.unwrap_err().to_string().contains("binary float"),
            "{text}"
        );
    }
    // An integer is exact.
    let got: Pay = toml::from_str("amount = 1999").unwrap();
    assert!(got.amount.is_identical(dec("1999")));
    // The lenient module accepts a float of at most 15 digits, as documented.
    let got: PayLenient = toml::from_str("amount = 19.90").unwrap();
    assert_eq!(got.amount.to_string(), "19.9");
    assert!(toml::from_str::<PayLenient>("amount = 19.900000000000001").is_err());
}

#[test]
fn cbor_round_trips_a_string_exactly() {
    for written in HARD {
        let pay = Pay {
            amount: dec(written),
        };
        let mut bytes = Vec::new();
        ciborium::into_writer(&pay, &mut bytes).unwrap();
        let back: Pay = ciborium::from_reader(&bytes[..]).unwrap();
        assert!(back.amount.is_identical(pay.amount), "{written}");
        // The number module writes the same string in CBOR.
        let mut again = Vec::new();
        ciborium::into_writer(&PayNumber { amount: pay.amount }, &mut again).unwrap();
        assert_eq!(again, bytes, "{written}");
    }
}

#[test]
fn cbor_floats_and_integers_from_other_producers() {
    #[derive(Serialize)]
    struct Float {
        amount: f64,
    }
    #[derive(Serialize)]
    struct Int {
        amount: i64,
    }
    let mut bytes = Vec::new();
    ciborium::into_writer(&Float { amount: 19.9 }, &mut bytes).unwrap();
    // CBOR is not human-readable: a decimal is asked for as a string, so a
    // float or an integer from another producer is an error.
    assert!(ciborium::from_reader::<Pay, _>(&bytes[..]).is_err());
    let mut bytes = Vec::new();
    ciborium::into_writer(&Int { amount: 7 }, &mut bytes).unwrap();
    assert!(ciborium::from_reader::<Pay, _>(&bytes[..]).is_err());
}

#[test]
fn serde_json_writes_a_string_and_refuses_a_float() {
    for written in HARD {
        let pay = Pay {
            amount: dec(written),
        };
        let text = serde_json::to_string(&pay).unwrap();
        assert_eq!(text, format!(r#"{{"amount":"{written}"}}"#));
        let back: Pay = serde_json::from_str(&text).unwrap();
        assert!(back.amount.is_identical(pay.amount), "{written}");
    }
    // serde_json without its `arbitrary_precision` parses a fractional number
    // to an f64 (not correctly rounded: it turns 19.900000000000001 into 19.9),
    // which a `Decimal` refuses.
    for text in [
        r#"{"amount":19.90}"#,
        r#"{"amount":19.900000000000001}"#,
        r#"{"amount":1e2}"#,
    ] {
        let got = serde_json::from_str::<Pay>(text);
        assert!(
            got.unwrap_err().to_string().contains("binary float"),
            "{text}"
        );
    }
    let got: Pay = serde_json::from_str(r#"{"amount":1999}"#).unwrap();
    assert!(got.amount.is_identical(dec("1999")));
}

#[test]
fn what_blazingly_json_writes_every_format_reads() {
    for written in HARD {
        let pay = Pay {
            amount: dec(written),
        };
        let text = blazingly_json::to_string(&pay).unwrap();
        let from_serde_json: Pay = serde_json::from_str(&text).unwrap();
        assert!(from_serde_json.amount.is_identical(pay.amount), "{written}");
        // The same text, as a TOML value.
        let toml_text = format!("amount = \"{written}\"");
        let from_toml: Pay = toml::from_str(&toml_text).unwrap();
        assert!(from_toml.amount.is_identical(pay.amount), "{written}");
    }
}
