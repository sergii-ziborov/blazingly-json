//! Deserializing from a borrowed `&bj::Value` with `arbitrary_precision`,
//! against the owned `bj::from_value` and against `&serde_json::Value` with
//! serde_json's `arbitrary_precision`.
//!
//! A borrowed `Value` must visit every number exactly as the owned one does
//! (the same result, the same error message), and as serde_json's borrowed
//! `Value` does, apart from the spelling serde_json's parser gives `-0` (the
//! integer 0), which `differential.rs` documents.

use blazingly_json as bj;
use serde::{Deserialize, Serialize};

const NUMBERS: &[&str] = &[
    "0",
    "-0",
    "7",
    "-7",
    "0.10",
    "1.0",
    "1.00",
    "1.5",
    "-0.0",
    "1E2",
    "1e+2",
    "1E-2",
    "2.5E+10",
    "1.5e9999",
    "1e-400",
    "3.14159265358979323846264338327950288",
    "9007199254740993",
    "18446744073709551615",
    "18446744073709551616",
    "-9223372036854775809",
    "340282366920938463463374607431768211455",
    "340282366920938463463374607431768211456",
    "-170141183460469231731687303715884105729",
    "1234567890123456789012345678901234567890",
];

#[derive(Debug, Deserialize, PartialEq)]
#[serde(untagged)]
enum Any {
    Signed(i64),
    Wide(u128),
    Float(f64),
    Text(String),
}

#[derive(Debug, Deserialize, Serialize)]
struct Priced {
    amount: bj::Decimal,
}

#[test]
fn borrowed_values_visit_numbers_as_owned_values_and_serde_json_values() {
    for &text in NUMBERS {
        let ours: bj::Value = bj::from_str(text).unwrap();
        let theirs: serde_json::Value = serde_json::from_str(text).unwrap();

        assert_eq!(bj::Value::deserialize(&ours).unwrap(), ours, "{text}");
        assert_eq!(
            bj::to_string(&bj::Value::deserialize(&ours).unwrap()).unwrap(),
            text,
            "{text} keeps its spelling"
        );

        let by_ref = Any::deserialize(&ours).map_err(|error| error.to_string());
        let owned = bj::from_value::<Any>(ours.clone()).map_err(|error| error.to_string());
        assert_eq!(by_ref, owned, "{text}");
        if text != "-0" {
            let serde_json_any = Any::deserialize(&theirs).map_err(|error| error.to_string());
            assert_eq!(by_ref, serde_json_any, "{text}");
        }

        // Into serde_json's Value and Number, the same both ways and the
        // same number serde_json reads.
        let by_ref = serde_json::Value::deserialize(&ours).unwrap();
        let owned: serde_json::Value = bj::from_value(ours.clone()).unwrap();
        assert_eq!(by_ref, owned, "{text}");
        if text != "-0" {
            assert_eq!(by_ref, theirs, "{text}");
        }
        let bj::Value::Number(number) = &ours else {
            panic!("{text}")
        };
        let from_number = serde_json::Number::deserialize(number).unwrap();
        assert_eq!(serde_json::Value::Number(from_number), owned, "{text}");
        assert_eq!(&bj::Number::deserialize(&ours).unwrap(), number, "{text}");

        // A boxed raw value is the number's text, verbatim.
        let raw = Box::<bj::RawValue>::deserialize(&ours).unwrap();
        assert_eq!(raw.get(), text, "{text}");
        let raw: Box<bj::RawValue> = bj::from_value(ours.clone()).unwrap();
        assert_eq!(raw.get(), text, "{text}");

        // Each primitive, with the same result or message as the owned value.
        macro_rules! same {
            ($($type:ty),+) => {$(
                let by_ref = <$type>::deserialize(&ours).map_err(|e| e.to_string());
                let owned = bj::from_value::<$type>(ours.clone()).map_err(|e| e.to_string());
                assert_eq!(by_ref, owned, "{} {text}", stringify!($type));
            )+};
        }
        same!(u8, i64, u64, i128, u128, f32, f64, bj::Number);
    }
}

#[test]
fn decimals_from_a_borrowed_value_keep_digits_and_scale() {
    for &text in NUMBERS {
        let json = format!(r#"{{"amount":{text}}}"#);
        let ours: bj::Value = bj::from_str(&json).unwrap();
        let by_ref = Priced::deserialize(&ours).map(|p| p.amount.to_string());
        let owned = bj::from_value::<Priced>(ours.clone()).map(|p| p.amount.to_string());
        let text_read = bj::from_str::<Priced>(&json).map(|p| p.amount.to_string());
        let theirs: serde_json::Value = serde_json::from_str(&json).unwrap();
        let serde_json_read = Priced::deserialize(&theirs).map(|p| p.amount.to_string());
        match (&by_ref, &owned) {
            (Ok(left), Ok(right)) => assert_eq!(left, right, "{text}"),
            (Err(left), Err(right)) => assert_eq!(left.to_string(), right.to_string(), "{text}"),
            _ => panic!("{text}: {by_ref:?} against {owned:?}"),
        }
        assert_eq!(by_ref.is_ok(), text_read.is_ok(), "{text}");
        if let (Ok(left), Ok(right)) = (&by_ref, &text_read) {
            assert_eq!(left, right, "{text}: the scale as written");
        }
        if let (Ok(left), Ok(right)) = (&by_ref, &serde_json_read) {
            let left: bj::Decimal = left.parse().unwrap();
            let right: bj::Decimal = right.parse().unwrap();
            assert_eq!(left, right, "{text}");
        }
    }
    let ours: bj::Value = bj::from_str(r#"{"amount":19.90}"#).unwrap();
    assert_eq!(
        Priced::deserialize(&ours).unwrap().amount.to_string(),
        "19.90"
    );
}
