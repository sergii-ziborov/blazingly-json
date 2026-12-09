//! `--cfg blazingly_json_compact_errors`: the messages serde builds drop the
//! formatted values and the "expected" lists, nothing is formatted through
//! `core::fmt`, and the category and position are those of the default build.
//!
//! Run with
//! `RUSTFLAGS="--cfg blazingly_json_compact_errors" cargo test --test compact_errors`.
#![cfg(blazingly_json_compact_errors)]

use blazingly_json::{from_str, from_value, ErrorCategory, Value};
use serde::de::{Error as _, Unexpected};
use serde::Deserialize;
use std::fmt;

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
only!(OnlySmall, "a small number", {
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<OnlySmall, E> {
        if value < 200 {
            Ok(OnlySmall)
        } else {
            Err(E::invalid_value(Unexpected::Unsigned(value), &self))
        }
    }
});
only!(Custom, "anything", {
    fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Custom, E> {
        Err(E::custom(format_args!("secret {value}")))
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
}

#[test]
fn compact_messages_drop_the_values_and_keep_the_names() {
    let text = |result: blazingly_json::Result<()>| result.unwrap_err().to_string();

    // With `arbitrary_precision` a float reaches the visitor as the number token
    // map, as in `serde_json`.
    #[cfg(not(feature = "arbitrary_precision"))]
    assert_eq!(
        text(from_str::<OnlyStr>("1.5").map(drop)),
        "invalid type: floating point at line 1 column 3"
    );
    assert_eq!(
        text(from_str::<OnlyStr>("null").map(drop)),
        "invalid type: null at line 1 column 4"
    );
    assert_eq!(
        text(from_str::<OnlySmall>("300").map(drop)),
        "invalid value: integer at line 1 column 3"
    );
    assert_eq!(
        text(from_str::<Custom>("42").map(drop)),
        "invalid data at line 1 column 2"
    );
    assert_eq!(
        text(from_str::<(u8, u8)>("[1]").map(drop)),
        "invalid length 1 at line 1 column 3"
    );
    assert_eq!(
        text(from_str::<Kind>("\"Delta\"").map(drop)),
        "unknown variant `Delta` at line 1 column 7"
    );
    assert_eq!(
        text(from_str::<Plain>(r#"{"a":1,"b":"x","c":2}"#).map(drop)),
        "unknown field `c` at line 1 column 18"
    );
    assert_eq!(
        text(from_str::<Plain>(r#"{"a":1}"#).map(drop)),
        "missing field `b` at line 1 column 7"
    );
    assert_eq!(
        text(from_str::<Plain>(r#"{"a":1,"a":2,"b":"x"}"#).map(drop)),
        "duplicate field `a` at line 1 column 10"
    );
}

#[test]
fn compact_messages_leave_no_value_text() {
    let message = from_str::<OnlyStr>("123456789").unwrap_err().to_string();
    assert!(!message.contains("123456789"), "{message}");
    let message = from_str::<Custom>("77").unwrap_err().to_string();
    assert!(!message.contains("secret"), "{message}");
    let message = from_value::<OnlyStr>(Value::Bool(true))
        .unwrap_err()
        .to_string();
    assert_eq!(message, "invalid type: boolean");
}

#[test]
fn every_unexpected_kind_has_a_static_name() {
    let cases = [
        (Unexpected::Bool(true), "boolean"),
        (Unexpected::Unsigned(7), "integer"),
        (Unexpected::Signed(-7), "integer"),
        (Unexpected::Float(1.5), "floating point"),
        (Unexpected::Char('x'), "character"),
        (Unexpected::Str("secret"), "string"),
        (Unexpected::Bytes(b"x"), "byte array"),
        (Unexpected::Unit, "null"),
        (Unexpected::Option, "Option value"),
        (Unexpected::NewtypeStruct, "newtype struct"),
        (Unexpected::Seq, "sequence"),
        (Unexpected::Map, "map"),
        (Unexpected::Enum, "enum"),
        (Unexpected::UnitVariant, "unit variant"),
        (Unexpected::NewtypeVariant, "newtype variant"),
        (Unexpected::TupleVariant, "tuple variant"),
        (Unexpected::StructVariant, "struct variant"),
        (Unexpected::Other("something"), "something"),
    ];
    for (unexpected, name) in cases {
        assert_eq!(
            blazingly_json::Error::invalid_type(unexpected, &"x").to_string(),
            format!("invalid type: {name}")
        );
        assert_eq!(
            blazingly_json::Error::invalid_value(unexpected, &"x").to_string(),
            format!("invalid value: {name}")
        );
    }
    assert_eq!(
        blazingly_json::Error::custom("secret").to_string(),
        "invalid data"
    );
    assert_eq!(
        <blazingly_json::Error as serde::ser::Error>::custom("secret").to_string(),
        "invalid data"
    );
    assert_eq!(
        blazingly_json::Error::invalid_length(9, &"x").to_string(),
        "invalid length 9"
    );
}

#[test]
fn category_and_position_match_serde_json() {
    // The category and the position are what code handles errors by.
    for input in [
        r#"{"a":1}"#,
        r#"{"a":1,"b":"x","c":2}"#,
        r#"{"a":300,"b":""}"#,
    ] {
        let ours = from_str::<Plain>(input).unwrap_err();
        let theirs = serde_json::from_str::<Plain>(input).unwrap_err();
        assert_eq!(ours.category(), ErrorCategory::Data, "{input}");
        assert_eq!(ours.line(), theirs.line(), "{input}");
        assert_eq!(ours.column(), theirs.column(), "{input}");
        assert!(ours.byte_offset().is_some());
    }
    let error = from_str::<OnlyStr>("1.5").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!((error.line(), error.column()), (1, 3));
    let error = from_str::<Value>("[1,").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Eof);
}
