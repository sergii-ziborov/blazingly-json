//! The wording of the errors serde raises through a visitor (`invalid type`,
//! `invalid value`, `invalid length`, `missing field`, ...) is `serde_json`'s:
//! integers, strings and booleans as serde writes them, floats as zmij writes
//! them and the unit value as `null`. The default build only: the compact
//! messages (`--cfg blazingly_json_compact_errors`) are checked in
//! `compact_errors.rs`.
//!
//! The errors this crate raises itself for a value of the wrong type
//! (`expected a string`) are worded and located by the parser and are covered
//! in `errors.rs`; here every type goes through `deserialize_any`, so the
//! visitor's own default error is what is compared.

#![cfg(not(blazingly_json_compact_errors))]
#![allow(clippy::zero_sized_map_values)]
// Some of the helpers are only used by tests that `arbitrary_precision` turns off.
#![cfg_attr(feature = "arbitrary_precision", allow(dead_code, unused_imports))]

use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fmt;

/// A type that deserializes through `deserialize_any` and accepts one kind.
macro_rules! only {
    ($name:ident, $expecting:literal, { $($methods:tt)* }) => {
        #[derive(Debug)]
        struct $name;
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                struct V;
                impl serde::de::Visitor<'_> for V {
                    type Value = $name;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                        f.write_str($expecting)
                    }
                    $($methods)*
                }
                deserializer.deserialize_any(V)
            }
        }
    };
}

only!(OnlyStr, "a string", {
    fn visit_str<E: serde::de::Error>(self, _: &str) -> Result<OnlyStr, E> {
        Ok(OnlyStr)
    }
});
only!(OnlyBool, "a boolean", {
    fn visit_bool<E: serde::de::Error>(self, _: bool) -> Result<OnlyBool, E> {
        Ok(OnlyBool)
    }
});
only!(OnlyFloat, "a float", {
    fn visit_f64<E: serde::de::Error>(self, _: f64) -> Result<OnlyFloat, E> {
        Ok(OnlyFloat)
    }
});
only!(OnlyUnit, "nothing", {
    fn visit_unit<E: serde::de::Error>(self) -> Result<OnlyUnit, E> {
        Ok(OnlyUnit)
    }
});
only!(OnlySmall, "a small number", {
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<OnlySmall, E> {
        if value < 200 {
            Ok(OnlySmall)
        } else {
            Err(E::invalid_value(
                serde::de::Unexpected::Unsigned(value),
                &self,
            ))
        }
    }
    fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<OnlySmall, E> {
        Err(E::invalid_value(
            serde::de::Unexpected::Signed(value),
            &self,
        ))
    }
});
only!(OnlyStrict, "a lowercase word", {
    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<OnlyStrict, E> {
        if value.chars().all(|c| c.is_ascii_lowercase()) {
            Ok(OnlyStrict)
        } else {
            Err(E::invalid_value(serde::de::Unexpected::Str(value), &self))
        }
    }
});

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)]
struct Plain {
    a: u8,
    b: String,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
enum Kind {
    Alpha,
    Beta(u8),
    Gamma { x: u8 },
}

const INPUTS: &[&str] = &[
    "1.5",
    "-0.0",
    "0.25",
    "1.0",
    "1e15",
    "1e16",
    "1e-7",
    "1e300",
    "-2.5e-300",
    "5e-324",
    "123",
    "-5",
    "300",
    "18446744073709551615",
    "\"abc\"",
    "\"Q\\\"\\n\\u0001\u{e9}\\u200b\"",
    "true",
    "false",
    "null",
    "[]",
    "[1,2,3]",
    "{}",
    r#"{"a":1,"b":"x"}"#,
    r#"{"a":1}"#,
    r#"{"a":1,"b":"x","c":2}"#,
    r#"{"Gamma":{"y":1}}"#,
    r#""Delta""#,
    r#""Alpha""#,
];

/// Inputs that are an object or a string, for derived structs and enums.
const SHAPED: &[&str] = &[
    r#"{"a":1,"b":"x"}"#,
    r#"{"a":1}"#,
    r#"{"b":"x"}"#,
    r#"{"a":1,"b":"x","c":2}"#,
    r#"{"a":1,"a":2,"b":"x"}"#,
    r#"{"Gamma":{"y":1}}"#,
    r#"{"Gamma":{}}"#,
    r#""Delta""#,
    r#""Alpha""#,
    r#"{"Delta":1}"#,
];

fn compare<T: DeserializeOwned>(name: &str) {
    compare_on::<T>(name, INPUTS);
}

fn compare_on<T: DeserializeOwned>(name: &str, inputs: &[&str]) {
    for input in inputs {
        let ours = blazingly_json::from_str::<T>(input);
        let theirs = serde_json::from_str::<T>(input);
        match (ours, theirs) {
            (Ok(_), Ok(_)) => {}
            (Err(ours), Err(theirs)) => {
                assert_eq!(ours.to_string(), theirs.to_string(), "{name} from {input}");
            }
            (ours, theirs) => panic!(
                "{name} from {input}: ours ok={}, serde_json ok={}",
                ours.is_ok(),
                theirs.is_ok()
            ),
        }
    }
}

fn compare_value<T: DeserializeOwned>(name: &str) {
    compare_value_on::<T>(name, INPUTS);
}

fn compare_value_on<T: DeserializeOwned>(name: &str, inputs: &[&str]) {
    for input in inputs {
        let theirs = serde_json::from_value::<T>(serde_json::from_str(input).unwrap());
        let ours = blazingly_json::from_value::<T>(blazingly_json::from_str(input).unwrap());
        match (ours, theirs) {
            (Ok(_), Ok(_)) => {}
            (Err(ours), Err(theirs)) => {
                assert_eq!(ours.to_string(), theirs.to_string(), "{name} from {input}");
            }
            (ours, theirs) => panic!(
                "{name} from {input}: ours ok={}, serde_json ok={}",
                ours.is_ok(),
                theirs.is_ok()
            ),
        }
    }
}

// With `arbitrary_precision` a number reaches `deserialize_any` as a map (like
// serde_json's), so these number inputs would be a different error.
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn visitor_errors_match_serde_json_for_text_input() {
    compare::<OnlyStr>("OnlyStr");
    compare::<OnlyBool>("OnlyBool");
    compare::<OnlyFloat>("OnlyFloat");
    compare::<OnlyUnit>("OnlyUnit");
    compare::<OnlySmall>("OnlySmall");
    compare::<OnlyStrict>("OnlyStrict");
    // Schema errors raised by derived code: the input has the right shape.
    compare_on::<Plain>("Plain", &SHAPED[..5]);
    compare_on::<Kind>("Kind", &SHAPED[5..]);
    compare_on::<Vec<OnlySmall>>("Vec<OnlySmall>", &["[1,2,300]", "[1,-2]"]);
    compare_on::<BTreeMap<String, OnlySmall>>("BTreeMap", &[r#"{"k":300}"#, r#"{"k":-1}"#]);
}

#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn visitor_errors_match_serde_json_for_value_input() {
    compare_value::<OnlyStr>("OnlyStr");
    compare_value::<OnlyBool>("OnlyBool");
    compare_value::<OnlyFloat>("OnlyFloat");
    compare_value::<OnlyUnit>("OnlyUnit");
    compare_value::<OnlySmall>("OnlySmall");
    compare_value::<OnlyStrict>("OnlyStrict");
    compare_value_on::<Plain>("Plain", &SHAPED[..5]);
    compare_value_on::<Kind>("Kind", &SHAPED[5..]);
    compare_value_on::<Vec<OnlySmall>>("Vec<OnlySmall>", &["[1,2,300]", "[1,-2]"]);
}

#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn floats_are_written_the_way_serde_json_writes_them() {
    let message = |input: &str| {
        let text = blazingly_json::from_str::<OnlyStr>(input)
            .unwrap_err()
            .to_string();
        text.split(", expected").next().unwrap().to_owned()
    };
    assert_eq!(message("1e300"), "invalid type: floating point `1e+300`");
    assert_eq!(message("1e-7"), "invalid type: floating point `1e-7`");
    assert_eq!(message("5e-324"), "invalid type: floating point `5e-324`");
    assert_eq!(message("0.25"), "invalid type: floating point `0.25`");
    assert_eq!(message("-0.0"), "invalid type: floating point `-0.0`");
    assert_eq!(message("null"), "invalid type: null");
    assert_eq!(message("123"), "invalid type: integer `123`");
    assert_eq!(message("-5"), "invalid type: integer `-5`");
    assert_eq!(message("true"), "invalid type: boolean `true`");
    assert_eq!(message("[]"), "invalid type: sequence");
    assert_eq!(message("{}"), "invalid type: map");
}

#[test]
fn unexpected_kinds_have_serde_json_names() {
    use serde::de::{Error as _, Unexpected as U};
    let cases = [
        (U::Bytes(b"x"), "byte array"),
        (U::Option, "Option value"),
        (U::NewtypeStruct, "newtype struct"),
        (U::Seq, "sequence"),
        (U::Map, "map"),
        (U::Enum, "enum"),
        (U::UnitVariant, "unit variant"),
        (U::NewtypeVariant, "newtype variant"),
        (U::TupleVariant, "tuple variant"),
        (U::StructVariant, "struct variant"),
        (U::Other("something"), "something"),
        (U::Char('x'), "character `x`"),
        (U::Bool(true), "boolean `true`"),
        (U::Float(f64::NAN), "floating point `NaN`"),
        (U::Float(f64::INFINITY), "floating point `inf`"),
        (U::Float(f64::NEG_INFINITY), "floating point `-inf`"),
        (U::Unsigned(u64::MAX), "integer `18446744073709551615`"),
        (U::Signed(i64::MIN), "integer `-9223372036854775808`"),
        (U::Str("a\"b"), "string \"a\\\"b\""),
        (U::Unit, "null"),
    ];
    for (unexpected, name) in cases {
        let ours = blazingly_json::Error::invalid_type(unexpected, &"a thing");
        let value = blazingly_json::Error::invalid_value(unexpected, &"a thing");
        assert_eq!(
            ours.to_string(),
            format!("invalid type: {name}, expected a thing")
        );
        assert_eq!(
            value.to_string(),
            format!("invalid value: {name}, expected a thing")
        );
        let theirs = serde_json::Error::invalid_type(unexpected, &"a thing");
        assert_eq!(ours.to_string(), theirs.to_string());
    }
}

#[test]
fn expected_byte_messages_keep_their_text() {
    for (input, text) in [
        (r#"{"a" 1}"#, "expected `:`"),
        (r#"{"a":1 "b":2}"#, "expected `,`"),
        ("[1 2]", "expected `,`"),
    ] {
        let ours = blazingly_json::from_str::<blazingly_json::Value>(input).unwrap_err();
        assert!(ours.to_string().starts_with(text), "{input}: {ours}");
    }
}
