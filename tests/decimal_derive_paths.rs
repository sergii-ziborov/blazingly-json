//! `#[derive(JsonObject)]` with a field typed by a qualified path ending in
//! `Decimal`. Only the written path is visible to the derive, so a path that is
//! not through `blazingly_json` can name this crate's `Decimal` through a
//! re-export (`types::Decimal`, `crate::Decimal`, `self::Decimal`) or a user's
//! own `JsonObject` type (`money::Decimal`): the type checker decides, through
//! the hidden `DecimalOrObject` trait, and neither needs an attribute.
#![cfg(feature = "derive")]

use blazingly_json::{ErrorCategory, JsonObject};

// The crate's `Decimal` at the crate root of this test, for `crate::Decimal`.
pub use blazingly_json::Decimal;

mod types {
    // The crate's `Decimal` through a re-export in another module.
    pub use blazingly_json::Decimal;
}

mod money {
    use blazingly_json::JsonObject;
    use serde::{Deserialize, Serialize};

    // The user's own type of the same name, an object.
    #[derive(Debug, PartialEq, JsonObject, Serialize, Deserialize)]
    pub struct Decimal {
        pub units: i64,
        pub scale: u64,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Borrowed<'a> {
        pub text: &'a str,
    }

    pub mod inner {
        // `super::Decimal` is the user's own type here.
        pub use super::Decimal;
    }
}

fn dec(text: &str) -> Decimal {
    text.parse().unwrap()
}

#[derive(Debug, PartialEq, JsonObject)]
struct ThroughModule {
    id: u64,
    amount: types::Decimal,
    fee: Option<types::Decimal>,
    many: Vec<types::Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct ThroughCrate {
    amount: crate::Decimal,
    fee: Option<crate::Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct ThroughSelf {
    amount: self::Decimal,
    fee: Option<self::Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Fully {
    amount: ::blazingly_json::Decimal,
    other: blazingly_json::Decimal,
}

// The user's type through every kind of path: still a nested object.
#[derive(Debug, PartialEq, JsonObject)]
struct Own<'a> {
    a: money::Decimal,
    b: Option<money::Decimal>,
    c: crate::money::Decimal,
    d: self::money::Decimal,
    e: money::inner::Decimal,
    f: money::Borrowed<'a>,
    g: Vec<money::Decimal>,
}

fn money(units: i64, scale: u64) -> money::Decimal {
    money::Decimal { units, scale }
}

#[test]
fn a_reexported_crate_decimal_is_read_strictly_and_written_as_a_string() {
    let text = r#"{"id":7,"amount":19.90,"fee":0.50,"many":[1.0,2,3.250]}"#;
    let value = ThroughModule::from_json_str(text).unwrap();
    assert_eq!(value.id, 7);
    assert!(value.amount.is_identical(dec("19.90")));
    assert!(value.fee.unwrap().is_identical(dec("0.50")));
    assert_eq!(value.many.len(), 3);
    assert!(value.many[2].is_identical(dec("3.250")));
    assert_eq!(
        value.encode_string().unwrap(),
        r#"{"id":7,"amount":"19.90","fee":"0.50","many":["1.0","2","3.250"]}"#
    );
    // Strict, as for the bare name: an object, a null and a float-only
    // spelling are errors, never a rounded value.
    for bad in [
        r#"{"id":1,"amount":null,"many":[]}"#,
        r#"{"id":1,"amount":{"units":1,"scale":2},"many":[]}"#,
        r#"{"id":1,"amount":"1e5","many":[]}"#,
        r#"{"id":1,"amount":1e999999,"many":[]}"#,
    ] {
        let error = ThroughModule::from_json_str(bad).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data, "{bad}: {error}");
    }
    // It is a serde field, so the exact-layout recognizer steps aside.
    assert!(ThroughModule::recognize_str(text).is_none());
    // The slice reader agrees with the str reader.
    let from_slice = ThroughModule::from_json_slice(text.as_bytes()).unwrap();
    assert_eq!(from_slice, value);
}

#[test]
fn crate_and_self_paths_to_the_crate_decimal_work() {
    let text = r#"{"amount":1.10,"fee":null}"#;
    let by_crate = ThroughCrate::from_json_str(text).unwrap();
    assert!(by_crate.amount.is_identical(dec("1.10")));
    assert_eq!(by_crate.fee, None);
    assert_eq!(
        by_crate.encode_string().unwrap(),
        r#"{"amount":"1.10","fee":null}"#
    );
    let by_self = ThroughSelf::from_json_slice(br#"{"fee":2.50,"amount":3}"#).unwrap();
    assert!(by_self.amount.is_identical(dec("3")));
    assert!(by_self.fee.unwrap().is_identical(dec("2.50")));
    assert_eq!(
        by_self.encode_string().unwrap(),
        r#"{"amount":"3","fee":"2.50"}"#
    );
}

#[test]
fn a_path_through_blazingly_json_is_still_the_crate_decimal() {
    let value = Fully::from_json_str(r#"{"amount":1.5,"other":"2.50"}"#).unwrap();
    assert!(value.amount.is_identical(dec("1.5")));
    assert!(value.other.is_identical(dec("2.50")));
    assert_eq!(
        value.encode_string().unwrap(),
        r#"{"amount":"1.5","other":"2.50"}"#
    );
}

#[test]
fn a_users_own_decimal_through_a_qualified_path_keeps_the_0_2_0_behaviour() {
    let object = |units: i64, scale: u64| format!(r#"{{"units":{units},"scale":{scale}}}"#);
    let text = format!(
        r#"{{"a":{},"b":null,"c":{},"d":{},"e":{},"f":{{"text":"hi"}},"g":[{},{}]}}"#,
        object(1, 2),
        object(3, 4),
        object(5, 6),
        object(7, 8),
        object(9, 1),
        object(-2, 0),
    );
    let value = Own::from_json_str(&text).unwrap();
    assert_eq!(value.a, money(1, 2));
    assert_eq!(value.b, None);
    assert_eq!(value.c, money(3, 4));
    assert_eq!(value.d, money(5, 6));
    assert_eq!(value.e, money(7, 8));
    assert_eq!(value.f.text, "hi");
    assert_eq!(value.g, vec![money(9, 1), money(-2, 0)]);
    assert_eq!(value.encode_string().unwrap(), text);
    // A number is not an object.
    let error = Own::from_json_str(&text.replace(&object(1, 2), "19.90")).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data, "{error}");
}

#[derive(Debug, PartialEq, JsonObject)]
struct OnlyOptional {
    id: u64,
    fee: Option<Decimal>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Required {
    id: u64,
    fee: Decimal,
}

#[test]
fn the_fast_path_is_lost_only_when_a_decimal_value_is_present() {
    // Observed first, to settle what the README may claim.
    for (text, fast) in [
        (r#"{"id":1}"#, true),
        (r#"{"id":1,"fee":null}"#, true),
        (r#"{"id":1,"fee":1.50}"#, false),
    ] {
        assert_eq!(OnlyOptional::recognize_str(text).is_some(), fast, "{text}");
        assert_eq!(
            OnlyOptional::recognize_slice(text.as_bytes()).is_some(),
            fast,
            "{text}"
        );
        // Either way the general decoder reads it, strictly.
        assert!(OnlyOptional::from_json_str(text).is_ok(), "{text}");
    }
    let present = OnlyOptional::from_json_str(r#"{"id":1,"fee":1.50}"#).unwrap();
    assert!(present.fee.unwrap().is_identical(dec("1.50")));
    // A required Decimal always leaves it.
    assert!(Required::recognize_str(r#"{"id":1,"fee":1.50}"#).is_none());
    assert!(Required::from_json_str(r#"{"id":1,"fee":1.50}"#).is_ok());
}
