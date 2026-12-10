//! `Decimal` and serde: every way a number can reach it must be exact or a
//! clear error, never a silently different amount.
//!
//! The paths of the adversarial review (finding 1) are all here: a typed field,
//! a flattened struct, a flattened map, internally tagged and untagged enums,
//! `from_value`, `Value::as_decimal`, `Document`, `serde_json`, and the serde
//! value deserializers. The default build and `arbitrary_precision` differ on
//! the buffered ones: there a fractional number is an `f64` by default (an
//! error), and exact text with the feature.
//!
//! `serde_json` with its own `arbitrary_precision`, TOML and CBOR are in the
//! crates of their own (`tests/ap_differential`, `ci/decimal-diff`): that
//! feature is global to a build and those crates are not dependencies here.
// The `f64` comparisons are against exactly the value the conversion must give.
#![allow(clippy::float_cmp, clippy::too_many_lines)]

use std::collections::{BTreeMap, HashMap};

use blazingly_json::{
    from_str, from_value, json, to_string, to_value, Decimal, DecimalErrorKind, Document, Error,
    ErrorCategory, Limits, Value,
};
use serde::{Deserialize, Serialize};

/// Whether numbers with a fraction keep their text in `Value`, `Document` and
/// serde's buffers.
const AP: bool = cfg!(feature = "arbitrary_precision");

fn dec(text: &str) -> Decimal {
    text.parse()
        .unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

// ---------------------------------------------------------------- shapes

#[derive(Debug, Serialize, Deserialize)]
struct Typed {
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
struct Inner {
    amount: Decimal,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct Flat {
    id: u32,
    #[serde(flatten)]
    inner: Inner,
}

/// `amount` is a named field of the outer struct: only the unknown keys are
/// buffered, so the amount stays exact in every build.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct FlatExtra {
    amount: Decimal,
    #[serde(flatten)]
    extra: HashMap<String, Value>,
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
#[serde(tag = "type")]
enum TaggedOut {
    Payment { amount: Decimal },
}

#[derive(Debug, Serialize, Deserialize)]
struct FlatOut {
    id: u32,
    #[serde(flatten)]
    inner: Typed,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Payment {
    id: u32,
    amount: Decimal,
    #[serde(default)]
    fee: Option<Decimal>,
}

/// What a decoded amount must be: the number written, digits and scale, or an
/// error. Anything else is a silent change.
fn exact_or_error(label: &str, got: Result<Decimal, Error>, written: &str, must_be_exact: bool) {
    let expected = dec(written);
    match got {
        Ok(value) => assert!(
            value.is_identical(expected),
            "{label}: {written} became {value} (scale {}), silently changed",
            value.scale()
        ),
        Err(error) => assert!(
            !must_be_exact,
            "{label}: {written} should be exact, got the error {error}"
        ),
    }
}

/// A plain integer within `u64`: it stays an integer on every path.
fn is_small_integer(written: &str) -> bool {
    written.parse::<u64>().is_ok() || written.parse::<i64>().is_ok()
}

/// A wide integer: kept as its digits on every path of this crate (the token
/// map survives serde's buffers), but an `f64` to `serde_json` without its
/// `arbitrary_precision`.
fn is_wide_integer(written: &str) -> bool {
    !written.contains(['.', 'e', 'E']) && !is_small_integer(written)
}

/// The number tokens a JSON document may carry an amount as.
const LITERALS: &[&str] = &[
    "19.90",
    "0.5",
    "100",
    "-7",
    "-0.00",
    "12345.67",
    // 1 ETH + 1 wei, and the others the guard of a lenient read cannot see.
    "1.000000000000000001",
    "0.100000000000000001",
    "19.900000000000001",
    "100.000000000000001",
    "0.1000000000000000000001",
    "1E2",
    "1.50e-2",
    "123456789012345678901234567890",
    "-99999999999999999999999999999999999999",
    "0.00000000000000000000000000000000000001",
];

// ---------------------------------------------------------------- every path

#[test]
fn typed_field_is_exact_from_every_text_entry_point() {
    for written in LITERALS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let expected = dec(written);
        let from = |label: &str, got: Result<Typed, Error>| {
            exact_or_error(label, got.map(|typed| typed.amount), written, true);
        };
        from("from_str", from_str::<Typed>(&input));
        from(
            "from_slice",
            blazingly_json::from_slice::<Typed>(input.as_bytes()),
        );
        from(
            "from_str_with",
            blazingly_json::from_str_with::<Typed>(&input, Limits::DEFAULT),
        );
        let mut deserializer = blazingly_json::Deserializer::from_str(&input);
        from(
            "Deserializer",
            Typed::deserialize(&mut deserializer).and_then(|typed| {
                deserializer.end()?;
                Ok(typed)
            }),
        );
        let optional: Option<Decimal> = from_str(written).unwrap();
        assert!(optional.unwrap().is_identical(expected), "{written}");
        let bare: Decimal = from_str(written).unwrap();
        assert!(bare.is_identical(expected), "{written}");
        let in_array: Vec<Decimal> = from_str(&format!("[{written},{written}]")).unwrap();
        assert!(in_array.iter().all(|value| value.is_identical(expected)));
    }
}

#[cfg(feature = "std")]
#[test]
fn typed_field_is_exact_from_readers_streams_and_lines() {
    use blazingly_json::{from_reader, json_lines, stream_from_reader};
    use std::io::Cursor;

    for written in LITERALS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let expected = dec(written);
        let got: Typed = from_reader(Cursor::new(input.clone())).unwrap();
        assert!(got.amount.is_identical(expected), "{written}");

        let lines = format!("{input}\n{input}\n");
        let all: Vec<Typed> = json_lines(Cursor::new(lines.clone()))
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|typed| typed.amount.is_identical(expected)));

        let stream: Vec<Typed> = stream_from_reader(Cursor::new(lines))
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(stream.len(), 2);
        assert!(stream
            .iter()
            .all(|typed| typed.amount.is_identical(expected)));
    }
}

#[test]
fn typed_field_reads_a_string_exactly() {
    for written in LITERALS {
        // A string holds plain notation only: an exponent is a number's.
        let plain = !written.contains(['e', 'E']);
        let input = format!(r#"{{"amount":"{written}"}}"#);
        exact_or_error(
            "string",
            from_str::<Typed>(&input).map(|typed| typed.amount),
            written,
            plain,
        );
        assert_eq!(from_str::<Typed>(&input).is_ok(), plain, "{written}");
    }
}

#[test]
fn flatten_struct_is_exact_or_a_clear_error() {
    for written in LITERALS {
        let input = format!(r#"{{"id":1,"amount":{written}}}"#);
        let got = from_str::<Flat>(&input).map(|flat| flat.inner.amount);
        // The flattened struct is read from serde's buffer: a fractional number
        // is an `f64` there unless the text is kept.
        let exact = AP || is_small_integer(written) || is_wide_integer(written);
        exact_or_error("flatten struct", got, written, exact);
    }
    let error = from_str::<Flat>(r#"{"id":1,"amount":19.90}"#);
    if !AP {
        let message = error.unwrap_err().to_string();
        assert!(message.contains("binary float"), "{message}");
    }
}

#[test]
fn flatten_map_keeps_a_named_amount_exact() {
    for written in LITERALS {
        let input = format!(r#"{{"amount":{written},"x":1.5,"y":"z"}}"#);
        let got = from_str::<FlatExtra>(&input).map(|flat| flat.amount);
        exact_or_error("flatten map", got, written, true);
    }
}

#[test]
fn internally_tagged_is_exact_or_a_clear_error() {
    for written in LITERALS {
        let input = format!(r#"{{"type":"Payment","amount":{written}}}"#);
        let got = from_str::<Tagged>(&input).map(|Tagged::Payment { amount }| amount);
        let exact = AP || is_small_integer(written) || is_wide_integer(written);
        exact_or_error("internally tagged", got, written, exact);
    }
    if !AP {
        let message = from_str::<Tagged>(r#"{"type":"Payment","amount":19.90}"#)
            .unwrap_err()
            .to_string();
        assert!(message.contains("binary float"), "{message}");
    }
}

#[test]
fn untagged_is_exact_or_a_clear_error() {
    for written in LITERALS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let got = from_str::<Untagged>(&input).map(|Untagged::Payment { amount }| amount);
        let exact = AP || is_small_integer(written) || is_wide_integer(written);
        exact_or_error("untagged", got, written, exact);
    }
    if !AP {
        // Serde hides the cause behind its own message for an untagged enum.
        let message = from_str::<Untagged>(r#"{"amount":19.90}"#)
            .unwrap_err()
            .to_string();
        assert!(message.contains("did not match any variant"), "{message}");
    }
}

#[test]
fn string_amounts_are_exact_on_every_buffered_path() {
    for written in LITERALS.iter().filter(|text| !text.contains(['e', 'E'])) {
        let flat = from_str::<Flat>(&format!(r#"{{"id":1,"amount":"{written}"}}"#)).unwrap();
        assert!(flat.inner.amount.is_identical(dec(written)), "{written}");
        let tagged =
            from_str::<Tagged>(&format!(r#"{{"type":"Payment","amount":"{written}"}}"#)).unwrap();
        let Tagged::Payment { amount } = tagged;
        assert!(amount.is_identical(dec(written)), "{written}");
        let Untagged::Payment { amount } =
            from_str::<Untagged>(&format!(r#"{{"amount":"{written}"}}"#)).unwrap();
        assert!(amount.is_identical(dec(written)), "{written}");
    }
}

#[test]
fn from_value_is_exact_or_a_clear_error() {
    for written in LITERALS {
        let value: Value = from_str(&format!(r#"{{"amount":{written}}}"#)).unwrap();
        let got = from_value::<Typed>(value.clone()).map(|typed| typed.amount);
        let exact = AP || is_small_integer(written) || is_wide_integer(written);
        exact_or_error("from_value", got, written, exact);

        // `Value::as_decimal`, exact or `None`.
        let amount = &value["amount"];
        match amount.as_decimal() {
            Some(found) => assert!(found.is_identical(dec(written)), "{written}"),
            None => assert!(!exact, "{written}"),
        }
        assert_eq!(amount.as_decimal().is_some(), exact, "{written}");

        // `Number::as_decimal` agrees.
        let number = amount.as_number().unwrap();
        assert_eq!(number.as_decimal(), amount.as_decimal());
    }
    if !AP {
        let value: Value = from_str(r#"{"amount":19.90}"#).unwrap();
        let message = from_value::<Typed>(value).unwrap_err().to_string();
        assert!(message.contains("binary float"), "{message}");
    }
}

#[test]
fn from_value_reads_strings_and_integers_exactly() {
    let value = json!({"amount": "19.90"});
    assert!(from_value::<Typed>(value)
        .unwrap()
        .amount
        .is_identical(dec("19.90")));
    let value = Value::from(7_u64);
    assert!(from_value::<Decimal>(value).unwrap().is_identical(dec("7")));
    let value = Value::from(-7_i64);
    assert!(from_value::<Decimal>(value)
        .unwrap()
        .is_identical(dec("-7")));
    let value: Value = from_str("123456789012345678901234567890").unwrap();
    assert!(from_value::<Decimal>(value)
        .unwrap()
        .is_identical(dec("123456789012345678901234567890")));
    // Not a number, not a string.
    for other in [Value::Null, Value::Bool(true), json!([1]), json!({})] {
        assert!(from_value::<Decimal>(other).is_err());
    }
}

#[test]
fn as_decimal_lossy_uses_the_fifteen_digit_guard() {
    let value: Value = from_str("[19.90, 0.5, 100.0, 1.000000000000000001, 0.1, 7]").unwrap();
    let items = value.as_array().unwrap();
    if AP {
        // Kept as text: exact, with the scale written.
        assert_eq!(items[0].as_decimal_lossy().unwrap().to_string(), "19.90");
        assert_eq!(
            items[3].as_decimal_lossy().unwrap().to_string(),
            "1.000000000000000001"
        );
    } else {
        // An f64: its shortest text, so the scale is the text's.
        assert_eq!(items[0].as_decimal_lossy().unwrap().to_string(), "19.9");
        assert_eq!(items[1].as_decimal_lossy().unwrap().to_string(), "0.5");
        assert_eq!(items[2].as_decimal_lossy().unwrap().to_string(), "100");
        // 1 + 1e-18 is the double 1.0: the guard cannot see the lost digits.
        // This is the limit of the lenient read, which is why it is opt-in.
        assert_eq!(items[3].as_decimal_lossy().unwrap().to_string(), "1");
        // The strict read refuses every one of these.
        assert_eq!(items[0].as_decimal(), None);
        assert_eq!(items[3].as_decimal(), None);
    }
    assert_eq!(items[4].as_decimal_lossy().unwrap().to_string(), "0.1");
    assert_eq!(items[5].as_decimal_lossy().unwrap().to_string(), "7");
    // 17 digits of a double that is not a short decimal.
    let sum = Value::from(0.1_f64 + 0.2_f64);
    assert_eq!(sum.as_decimal_lossy(), None);
    assert_eq!(Value::Null.as_decimal_lossy(), None);
    assert_eq!(Value::Null.as_decimal(), None);
}

#[test]
fn document_is_exact_or_none() {
    for written in LITERALS {
        let input = format!(r#"{{"amount":{written},"s":"{written}"}}"#);
        let doc = Document::parse(&input).unwrap();
        let root = doc.root();
        let amount = root.get("amount").unwrap();
        let exact = AP || is_small_integer(written) || is_wide_integer(written);
        match amount.as_decimal() {
            Some(found) => assert!(found.is_identical(dec(written)), "{written}"),
            None => assert!(!exact, "{written}"),
        }
        assert_eq!(amount.as_decimal().is_some(), exact, "{written}");
        // A string is exact whenever it is in plain notation.
        let text = root.get("s").unwrap();
        assert_eq!(
            text.as_decimal().is_some(),
            !written.contains(['e', 'E']),
            "{written}"
        );
        if let Some(found) = text.as_decimal() {
            assert!(found.is_identical(dec(written)), "{written}");
        }
    }
    let doc = Document::parse("[19.90, 0.1]").unwrap();
    let root = doc.root();
    let first = root.at(0).unwrap();
    if AP {
        assert_eq!(first.as_decimal_lossy().unwrap().to_string(), "19.90");
    } else {
        assert_eq!(first.as_decimal_lossy().unwrap().to_string(), "19.9");
        assert_eq!(first.as_decimal(), None);
    }
    assert_eq!(
        root.at(1).unwrap().as_decimal_lossy().unwrap().to_string(),
        "0.1"
    );
    assert_eq!(Document::parse("null").unwrap().root().as_decimal(), None);
    // `to_value` of a document reads the same.
    let value = doc.to_value();
    assert_eq!(value[0].as_decimal().is_some(), AP);
}

#[test]
fn serde_json_without_arbitrary_precision_is_exact_or_a_clear_error() {
    // serde_json hands a fractional number over as an `f64` in this build of it
    // (its `arbitrary_precision` is a global feature, tested in
    // `tests/ap_differential`), so it can only be an error here, and its own
    // parser is not correctly rounded: it must never become another amount.
    for written in LITERALS {
        let input = format!(r#"{{"amount":{written}}}"#);
        let got = serde_json::from_str::<Typed>(&input)
            .map(|typed| typed.amount)
            .map_err(|error| error_message(&error.to_string()));
        exact_or_error("serde_json", got, written, is_small_integer(written));
    }
    let message = serde_json::from_str::<Typed>(r#"{"amount":19.90}"#)
        .unwrap_err()
        .to_string();
    assert!(message.contains("binary float"), "{message}");
    // A string is exact, and so is what this crate writes.
    for written in LITERALS.iter().filter(|text| !text.contains(['e', 'E'])) {
        let got = serde_json::from_str::<Typed>(&format!(r#"{{"amount":"{written}"}}"#));
        assert!(got.unwrap().amount.is_identical(dec(written)), "{written}");
    }
}

fn error_message(message: &str) -> Error {
    serde::de::Error::custom(message.to_owned())
}

#[test]
fn serde_json_value_round_trips_a_string_and_refuses_a_float() {
    let typed = Typed {
        amount: dec("19.90"),
    };
    let value = serde_json::to_value(&typed).unwrap();
    assert_eq!(
        value["amount"],
        serde_json::Value::String("19.90".to_owned())
    );
    let back: Typed = serde_json::from_value(value).unwrap();
    assert!(back.amount.is_identical(dec("19.90")));

    let float = serde_json::json!({"amount": 19.9});
    assert!(serde_json::from_value::<Typed>(float).is_err());
    let int = serde_json::json!({"amount": 19});
    assert!(serde_json::from_value::<Typed>(int)
        .unwrap()
        .amount
        .is_identical(dec("19")));
}

// ---------------------------------------------------------------- serde values

#[test]
fn serde_value_deserializers() {
    use serde::de::value::{
        BorrowedStrDeserializer, F32Deserializer, F64Deserializer, I128Deserializer,
        I64Deserializer, StrDeserializer, U128Deserializer, U64Deserializer,
    };
    type E = serde::de::value::Error;

    let float = Decimal::deserialize(F64Deserializer::<E>::new(19.9));
    assert!(float.unwrap_err().to_string().contains("binary float"));
    let float = Decimal::deserialize(F32Deserializer::<E>::new(19.5));
    assert!(float.is_err());
    let nan = Decimal::deserialize(F64Deserializer::<E>::new(f64::NAN));
    assert!(nan.is_err());
    assert_eq!(
        Decimal::deserialize(I64Deserializer::<E>::new(-5))
            .unwrap()
            .to_string(),
        "-5"
    );
    assert_eq!(
        Decimal::deserialize(U64Deserializer::<E>::new(u64::MAX))
            .unwrap()
            .to_string(),
        "18446744073709551615"
    );
    assert_eq!(
        Decimal::deserialize(I128Deserializer::<E>::new(-(10_i128.pow(37))))
            .unwrap()
            .to_string(),
        "-10000000000000000000000000000000000000"
    );
    // A 128-bit integer of 39 digits does not fit.
    assert!(Decimal::deserialize(U128Deserializer::<E>::new(10_u128.pow(38))).is_err());
    assert!(Decimal::deserialize(I128Deserializer::<E>::new(i128::MIN)).is_err());
    assert_eq!(
        Decimal::deserialize(U128Deserializer::<E>::new(10_u128.pow(38) - 1))
            .unwrap()
            .to_string(),
        "9".repeat(38)
    );
    assert_eq!(
        Decimal::deserialize(StrDeserializer::<E>::new("19.90"))
            .unwrap()
            .to_string(),
        "19.90"
    );
    assert_eq!(
        Decimal::deserialize(BorrowedStrDeserializer::<E>::new("-0.5"))
            .unwrap()
            .to_string(),
        "-0.5"
    );
    for bad in [
        "", " 1", "1 ", "+1", ".5", "1.", "NaN", "Infinity", "1_000", "0x10", "1e5", "1E5", "--1",
    ] {
        assert!(
            Decimal::deserialize(StrDeserializer::<E>::new(bad)).is_err(),
            "{bad:?}"
        );
    }
}

/// A compact, non-self-describing format: a decimal is asked for as a string.
struct Compact<'a>(&'a str);

impl<'de> serde::Deserializer<'de> for Compact<'_> {
    type Error = serde::de::value::Error;

    fn deserialize_any<V: serde::de::Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
        Err(serde::de::Error::custom("not self-describing"))
    }

    fn deserialize_str<V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_str(self.0)
    }

    fn deserialize_newtype_struct<V: serde::de::Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_newtype_struct(self)
    }

    fn is_human_readable(&self) -> bool {
        false
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char string bytes byte_buf
        option unit unit_struct seq tuple tuple_struct map struct enum identifier
        ignored_any
    }
}

#[test]
fn a_compact_format_gets_a_string() {
    // Not human-readable: the decimal is read with `deserialize_str`, which is
    // what this crate's `Serialize` wrote.
    assert_eq!(
        Decimal::deserialize(Compact("19.90")).unwrap().to_string(),
        "19.90"
    );
    assert!(Decimal::deserialize(Compact("1e5")).is_err());
}

// ---------------------------------------------------------------- strings

#[test]
fn strings_are_plain_notation_only() {
    for plain in [
        "0",
        "-0",
        "19.90",
        "-0.5",
        "100",
        "0.00000000000000000000000000000000000001",
    ] {
        let got: Decimal = from_str(&format!("\"{plain}\"")).unwrap();
        assert!(got.is_identical(dec(plain)), "{plain}");
    }
    for bad in [
        "",
        " 1",
        "1 ",
        "+1",
        ".5",
        "1.",
        "01",
        "1e5",
        "1E5",
        "1e+5",
        "NaN",
        "inf",
        "1,5",
        "0x1",
        "\\u0031\\u0065\\u0035",
        "１",
        "999999999999999999999999999999999999999",
    ] {
        let input = format!("\"{bad}\"");
        let error = from_str::<Decimal>(&input).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data, "{bad:?}");
        assert!(error.line() > 0, "{bad:?}: the error is located");
        let value = Value::String(bad.to_owned());
        assert_eq!(value.as_decimal(), None, "{bad:?}");
    }
    // An escaped digit is decoded first: `"1.5"` is `"1.5"`.
    let got: Decimal = from_str(r#""1.50""#).unwrap();
    assert!(got.is_identical(dec("1.50")));
    // `max_string` bounds the string form.
    let limits = Limits::DEFAULT.max_string(8);
    let error = blazingly_json::from_str_with::<Decimal>("\"1.000000000\"", limits).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
}

// ---------------------------------------------------------------- errors

#[test]
fn errors_have_a_category_and_a_position() {
    // Out of range: well-formed JSON that does not fit, a Data error located
    // after the number.
    for (input, category) in [
        ("1e999999999", ErrorCategory::Data),
        (
            "0.000000000000000000000000000000000000001",
            ErrorCategory::Data,
        ),
        (
            "999999999999999999999999999999999999999",
            ErrorCategory::Data,
        ),
        // The input ends where a digit must follow.
        ("1.", ErrorCategory::Eof),
        ("-", ErrorCategory::Eof),
        ("1e", ErrorCategory::Eof),
        ("1.x", ErrorCategory::Syntax),
        ("-x", ErrorCategory::Syntax),
        ("01", ErrorCategory::Syntax),
        ("1e+", ErrorCategory::Eof),
        ("null", ErrorCategory::Data),
        ("true", ErrorCategory::Data),
        ("[]", ErrorCategory::Data),
        ("{}", ErrorCategory::Data),
        ("", ErrorCategory::Eof),
    ] {
        let error = from_str::<Decimal>(input).unwrap_err();
        assert_eq!(error.category(), category, "{input:?}: {error}");
    }
    let error = from_str::<Typed>("{\"amount\":\n  1e999999999}").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.line(), 2, "{error}");
    let error = from_str::<Typed>(r#"{"amount":null}"#).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert!(
        error.to_string().contains("expected a decimal number"),
        "{error}"
    );

    // `max_number` bounds the token, before it is converted to anything.
    let limits = Limits::DEFAULT.max_number(10);
    let error = blazingly_json::from_str_with::<Decimal>("1.00000000000", limits).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    // `max_input` too.
    let limits = Limits::DEFAULT.max_input(3);
    assert!(blazingly_json::from_str_with::<Decimal>("1.00000", limits).is_err());
}

#[test]
fn a_decimal_error_converts_to_a_data_error() {
    let error = "x".parse::<Decimal>().unwrap_err();
    assert_eq!(error.kind(), DecimalErrorKind::Syntax);
    let converted = Error::from(error);
    assert_eq!(converted.category(), ErrorCategory::Data);
    assert_eq!(converted.to_string(), error.to_string());
    let inexact = Error::from(blazingly_json::DecimalError::new(
        DecimalErrorKind::InexactFloat,
    ));
    assert!(inexact.to_string().contains("binary float"));
}

#[test]
fn a_token_shaped_object_is_not_a_number() {
    let object = r#"{"$serde_json::private::Number":"1e5"}"#;
    // From text: an object is a type error, as `{}` is.
    let error = from_str::<Typed>(&format!(r#"{{"amount":{object}}}"#)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    // From a `Value`: the object stays an object (without the feature, and with
    // it, as `Value::Object` in either case), and `value_de` rejects it.
    let value: Value = from_str(&format!(r#"{{"amount":{object}}}"#)).unwrap();
    if !AP {
        assert!(value["amount"].is_object());
    }
    if value["amount"].is_object() {
        assert!(from_value::<Typed>(value).is_err());
    }
    assert!(from_value::<Decimal>(json!({"x": 1})).is_err());
    // Through serde's buffer a one-entry map with this key is indistinguishable
    // from the token this crate and serde_json hand over for a number kept as
    // text, so a flattened or untagged read takes it as that number. That is
    // exact (1e5, nothing else), and it is the limit of the buffered paths.
    let flat = from_str::<Flat>(&format!(r#"{{"id":1,"amount":{object}}}"#));
    if let Ok(flat) = flat {
        assert_eq!(flat.inner.amount, dec("100000"));
    }
    // Any other key, an extra entry or a non-string text is an error.
    for other in [
        r#"{"x":"1"}"#,
        r#"{"$serde_json::private::Number":"1","y":2}"#,
        r#"{"$serde_json::private::Number":1}"#,
        r#"{"$serde_json::private::Number":"nope"}"#,
        r#"{"$serde_json::private::Number":""}"#,
    ] {
        assert!(from_str::<Flat>(&format!(r#"{{"id":1,"amount":{other}}}"#)).is_err());
    }
}

// ---------------------------------------------------------------- writing

#[test]
fn serializes_as_a_string_with_its_scale_everywhere() {
    let typed = Typed {
        amount: dec("19.90"),
    };
    assert_eq!(to_string(&typed).unwrap(), r#"{"amount":"19.90"}"#);
    assert_eq!(
        serde_json::to_string(&typed).unwrap(),
        r#"{"amount":"19.90"}"#
    );
    assert_eq!(
        blazingly_json::to_string_pretty(&typed).unwrap(),
        "{\n  \"amount\": \"19.90\"\n}"
    );
    assert_eq!(
        blazingly_json::to_vec(&typed).unwrap(),
        br#"{"amount":"19.90"}"#
    );
    let mut written = Vec::new();
    blazingly_json::to_writer(&mut written, &typed).unwrap();
    assert_eq!(written, br#"{"amount":"19.90"}"#);

    // Bare, in a sequence, a tuple, an option and an array.
    assert_eq!(to_string(&dec("-0.5")).unwrap(), r#""-0.5""#);
    assert_eq!(
        to_string(&vec![dec("1.0"), dec("2")]).unwrap(),
        r#"["1.0","2"]"#
    );
    assert_eq!(to_string(&Some(dec("1.50"))).unwrap(), r#""1.50""#);
    assert_eq!(to_string(&Option::<Decimal>::None).unwrap(), "null");

    // Zero keeps its scale, there is no negative zero, and no exponent.
    assert_eq!(to_string(&dec("-0.00")).unwrap(), r#""0.00""#);
    assert_eq!(to_string(&dec("1E2")).unwrap(), r#""100""#);
    assert_eq!(to_string(&dec("1.50e-2")).unwrap(), r#""0.0150""#);
}

#[test]
fn serializes_inside_flatten_tag_and_maps() {
    let flat = FlatOut {
        id: 1,
        inner: Typed {
            amount: dec("19.90"),
        },
    };
    assert_eq!(to_string(&flat).unwrap(), r#"{"id":1,"amount":"19.90"}"#);
    let tagged = TaggedOut::Payment {
        amount: dec("19.90"),
    };
    assert_eq!(
        to_string(&tagged).unwrap(),
        r#"{"type":"Payment","amount":"19.90"}"#
    );

    // As a map key: the string, in plain notation.
    let mut map = BTreeMap::new();
    map.insert(dec("1.50"), 1_u32);
    map.insert(dec("-2"), 2);
    assert_eq!(to_string(&map).unwrap(), r#"{"-2":2,"1.50":1}"#);
    let back: BTreeMap<Decimal, u32> = from_str(r#"{"-2":2,"1.50":1}"#).unwrap();
    assert_eq!(back, map);
}

#[test]
fn map_keys_equal_by_value_collide() {
    // `1.5` and `1.50` are the same key: the last one read wins, no error.
    let map: HashMap<Decimal, u32> = from_str(r#"{"1.5":1,"1.50":2}"#).unwrap();
    assert_eq!(map.len(), 1);
    assert_eq!(map[&dec("1.5")], 2);
    let map: BTreeMap<Decimal, u32> = from_str(r#"{"1.5":1,"1.50":2,"1.500":3}"#).unwrap();
    assert_eq!(map.len(), 1);
    // A key is read in plain notation: an exponent is an error.
    assert!(from_str::<HashMap<Decimal, u32>>(r#"{"15e-1":1}"#).is_err());
    assert!(from_str::<HashMap<Decimal, u32>>(r#"{"x":1}"#).is_err());
}

#[test]
fn number_module_writes_a_bare_number_here_and_a_string_elsewhere() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Priced {
        #[serde(with = "blazingly_json::decimal::serde::number")]
        amount: Decimal,
        #[serde(default, with = "blazingly_json::decimal::serde::number::option")]
        fee: Option<Decimal>,
    }
    #[derive(Serialize)]
    #[serde(tag = "type")]
    enum PricedTagged {
        Payment {
            #[serde(with = "blazingly_json::decimal::serde::number")]
            amount: Decimal,
        },
    }
    #[derive(Serialize)]
    struct PricedFlat {
        id: u32,
        #[serde(flatten)]
        inner: Priced,
    }

    let priced = Priced {
        amount: dec("19.90"),
        fee: Some(dec("0.50")),
    };
    let text = r#"{"amount":19.90,"fee":0.50}"#;
    assert_eq!(to_string(&priced).unwrap(), text);
    // Exact echo: the digits and scale as read.
    let back: Priced = from_str(text).unwrap();
    assert!(back.amount.is_identical(dec("19.90")));
    assert!(back.fee.unwrap().is_identical(dec("0.50")));
    assert_eq!(to_string(&back).unwrap(), text);
    assert_eq!(
        blazingly_json::to_string_pretty(&priced).unwrap(),
        "{\n  \"amount\": 19.90,\n  \"fee\": 0.50\n}"
    );
    let none = Priced {
        amount: dec("1"),
        fee: None,
    };
    assert_eq!(to_string(&none).unwrap(), r#"{"amount":1,"fee":null}"#);
    let missing: Priced = from_str(r#"{"amount":1}"#).unwrap();
    assert_eq!(missing.fee, None);
    let null: Priced = from_str(r#"{"amount":1,"fee":null}"#).unwrap();
    assert_eq!(null.fee, None);

    // Inside a tag and a flatten, the writer is the same.
    let tagged = PricedTagged::Payment {
        amount: dec("19.90"),
    };
    assert_eq!(
        to_string(&tagged).unwrap(),
        r#"{"type":"Payment","amount":19.90}"#
    );
    let flat = PricedFlat {
        id: 1,
        inner: priced,
    };
    assert_eq!(
        to_string(&flat).unwrap(),
        r#"{"id":1,"amount":19.90,"fee":0.50}"#
    );

    // Any other serializer writes the string, which is exact.
    let again = Priced {
        amount: dec("19.90"),
        fee: Some(dec("0.50")),
    };
    assert_eq!(
        serde_json::to_string(&again).unwrap(),
        r#"{"amount":"19.90","fee":"0.50"}"#
    );
    // And a `Value` holds the string (the number text with `arbitrary_precision`).
    let value = to_value(&again).unwrap();
    assert_eq!(value["amount"].as_decimal(), Some(dec("19.90")));
    assert_eq!(value["fee"].as_decimal(), Some(dec("0.50")));

    // The number written is read back by the number module and by the default.
    let typed: Typed = from_str(text.replace(r#","fee":0.50"#, "").as_str()).unwrap();
    assert!(typed.amount.is_identical(dec("19.90")));
}

#[test]
fn lenient_module_accepts_a_float_through_the_guard() {
    type E = serde::de::value::Error;

    #[derive(Debug, Serialize, Deserialize)]
    struct Soft {
        #[serde(with = "blazingly_json::decimal::serde::lenient")]
        amount: Decimal,
        #[serde(default, with = "blazingly_json::decimal::serde::lenient::option")]
        fee: Option<Decimal>,
    }
    #[derive(Debug, Deserialize)]
    #[serde(untagged)]
    enum SoftUntagged {
        Payment {
            #[serde(with = "blazingly_json::decimal::serde::lenient")]
            amount: Decimal,
        },
    }

    // From text this crate's deserializer is exact whatever the module.
    let soft: Soft = from_str(r#"{"amount":19.90,"fee":0.50}"#).unwrap();
    assert!(soft.amount.is_identical(dec("19.90")));
    assert!(soft.fee.unwrap().is_identical(dec("0.50")));
    let soft: Soft = from_str(r#"{"amount":"19.90","fee":null}"#).unwrap();
    assert!(soft.amount.is_identical(dec("19.90")));
    assert_eq!(soft.fee, None);
    let soft: Soft = from_str(r#"{"amount":1}"#).unwrap();
    assert_eq!(soft.fee, None);
    assert_eq!(to_string(&soft).unwrap(), r#"{"amount":"1","fee":null}"#);

    // From a buffer or a `Value` the number is an f64: up to 15 digits it is
    // read, with the shortest text's scale.
    if AP {
        // Exact text with the feature, scale included.
        let value: Value = from_str(r#"{"amount":19.90}"#).unwrap();
        assert_eq!(
            from_value::<Soft>(value).unwrap().amount.to_string(),
            "19.90"
        );
    } else {
        let value: Value = from_str(r#"{"amount":19.90,"fee":0.5}"#).unwrap();
        let soft: Soft = from_value(value).unwrap();
        assert_eq!(soft.amount.to_string(), "19.9");
        assert_eq!(soft.fee.unwrap().to_string(), "0.5");
        let untagged: SoftUntagged = from_str(r#"{"amount":12345.67}"#).unwrap();
        let SoftUntagged::Payment { amount } = untagged;
        assert_eq!(amount.to_string(), "12345.67");

        // More digits are an error, never a guess ...
        let value: Value = from_str(r#"{"amount":19.900000000000001}"#).unwrap();
        let error = from_value::<Soft>(value).unwrap_err().to_string();
        assert!(error.contains("binary float"), "{error}");
        let value: Value = from_str(r#"{"amount":0.30000000000000004}"#).unwrap();
        assert!(from_value::<Soft>(value).is_err());
        // ... except where the double itself prints short: the limit of the guard.
        let value: Value = from_str(r#"{"amount":1.000000000000000001}"#).unwrap();
        assert_eq!(from_value::<Soft>(value).unwrap().amount.to_string(), "1");
    }

    // The same through serde's own float deserializer.
    let got = blazingly_json::decimal::serde::lenient::deserialize(
        serde::de::value::F64Deserializer::<E>::new(19.5),
    );
    assert_eq!(got.unwrap().to_string(), "19.5");
    // An f64 from 2^53 up cannot tell which integer was written, so it is
    // refused whatever its digits; below it an integer is exact.
    let got = blazingly_json::decimal::serde::lenient::deserialize(
        serde::de::value::F64Deserializer::<E>::new(123_456_789_012_345.0),
    );
    assert_eq!(got.unwrap().to_string(), "123456789012345");
    for bad in [
        0.1 + 0.2,
        f64::NAN,
        f64::INFINITY,
        1e-50,
        1e300,
        1e20,
        1e22,
        9_007_199_254_740_992.0,
        -1e22,
    ] {
        let got = blazingly_json::decimal::serde::lenient::deserialize(
            serde::de::value::F64Deserializer::<E>::new(bad),
        );
        assert!(got.is_err(), "{bad}");
    }
    let none = blazingly_json::decimal::serde::lenient::option::deserialize(
        serde::de::value::UnitDeserializer::<E>::new(),
    );
    assert_eq!(none.unwrap(), None);
}

#[test]
fn serialize_then_deserialize_round_trips_hard_values() {
    let hard = [
        "0",
        "0.00",
        "0.10",
        "-0.01",
        "1.0",
        "19.90",
        "1000000",
        "-1000000.000",
        "0.12345678901234567",
        "1.000000000000000001",
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
        "9999999999999999999999999999999999999.9",
        "0.99999999999999999999999999999999999999",
        "-0.99999999999999999999999999999999999999",
        "0.00000000000000000000000000000000000001",
        "1.0000000000000000000000000000000000000",
        "123456789012345678.123456789012345678",
    ];
    for written in hard {
        let amount = dec(written);
        let payment = Payment {
            id: 7,
            amount,
            fee: Some(amount),
        };
        let text = to_string(&payment).unwrap();
        assert_eq!(
            text,
            format!(r#"{{"id":7,"amount":"{written}","fee":"{written}"}}"#)
        );

        // From the string this crate wrote, on every path.
        let back: Payment = from_str(&text).unwrap();
        assert!(back.amount.is_identical(amount), "{written}");
        assert!(back.fee.unwrap().is_identical(amount), "{written}");
        let via_serde_json: Payment = serde_json::from_str(&text).unwrap();
        assert!(via_serde_json.amount.is_identical(amount), "{written}");
        assert_eq!(serde_json::to_string(&payment).unwrap(), text);

        // Through a `Value`: the string (a number with `arbitrary_precision`).
        let value = to_value(&payment).unwrap();
        assert_eq!(value["amount"].is_string(), !AP);
        assert!(
            value["amount"].as_decimal().unwrap().is_identical(amount),
            "{written}"
        );
        let back: Payment = from_value(value.clone()).unwrap();
        assert!(back.amount.is_identical(amount), "{written}");
        assert_eq!(
            to_string(&value)
                .unwrap()
                .contains(&format!("\"{written}\"")),
            !AP
        );
        // And back from the text of that `Value`.
        let reparsed: Payment = from_str(&to_string(&value).unwrap()).unwrap();
        assert!(reparsed.amount.is_identical(amount), "{written}");

        // Through a `Document`.
        let doc = Document::parse(&text).unwrap();
        let found = doc.root().get("amount").unwrap().as_decimal().unwrap();
        assert!(found.is_identical(amount), "{written}");

        // Through the buffered paths, where the string is exact.
        let flat: Flat = from_str(&format!(r#"{{"id":1,"amount":"{written}"}}"#)).unwrap();
        assert!(flat.inner.amount.is_identical(amount), "{written}");
    }
}

#[test]
fn number_module_round_trips_hard_values_through_text() {
    #[derive(Debug, Serialize, Deserialize)]
    struct Bare {
        #[serde(with = "blazingly_json::decimal::serde::number")]
        amount: Decimal,
    }
    for written in [
        "0",
        "0.00",
        "-0.01",
        "19.90",
        "0.12345678901234567",
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
        "0.00000000000000000000000000000000000001",
        "123456789012345678.123456789012345678",
    ] {
        let text = to_string(&Bare {
            amount: dec(written),
        })
        .unwrap();
        assert_eq!(text, format!(r#"{{"amount":{written}}}"#));
        let back: Bare = from_str(&text).unwrap();
        assert!(back.amount.is_identical(dec(written)), "{written}");
        // The same number text is a valid `Document` number: exact for an
        // integer, text with the feature, an `f64` otherwise.
        let doc = Document::parse(&text).unwrap();
        let found = doc.root().get("amount").unwrap().as_decimal();
        if AP || !written.contains('.') {
            assert!(found.unwrap().is_identical(dec(written)), "{written}");
        } else {
            assert_eq!(found, None, "{written}");
        }
    }
}

// ---------------------------------------------------------------- Value, json!

#[test]
fn to_value_and_json_never_fail_or_panic() {
    // `0.12345678901234567` is a 17-digit amount a client can send as a string:
    // it was a panic in `json!`.
    let hard = [
        "0.12345678901234567",
        "19.90",
        "-0.00",
        "99999999999999999999999999999999999999",
        "0.00000000000000000000000000000000000001",
        "1.000000000000000001",
        "0",
        "7",
    ];
    for written in hard {
        let amount = dec(written);
        // There is no negative zero: `-0.00` is `0.00`.
        let text = amount.to_string();
        let value = to_value(amount).unwrap();
        if AP {
            assert_eq!(value.to_string_json(), text, "{written}");
            assert!(value.is_number());
        } else {
            assert_eq!(value, Value::String(text));
        }
        assert!(
            value.as_decimal().unwrap().is_identical(amount),
            "{written}"
        );
        assert!(value.as_decimal_lossy().is_some() || !AP);

        let object =
            json!({ "amount": amount, "list": [amount, amount], "nested": { "a": amount } });
        assert!(object["amount"].as_decimal().unwrap().is_identical(amount));
        assert!(object["list"][1].as_decimal().unwrap().is_identical(amount));
        assert!(object["nested"]["a"]
            .as_decimal()
            .unwrap()
            .is_identical(amount));
        let single = json!(amount);
        assert_eq!(single, value);
        let key = "amount";
        let dynamic = json!({ (key): amount });
        assert!(dynamic["amount"].as_decimal().unwrap().is_identical(amount));
        let in_array = json!([amount, null]);
        assert!(in_array[0].as_decimal().unwrap().is_identical(amount));
    }
    let text = to_string(&json!({ "amount": dec("19.90") })).unwrap();
    assert_eq!(
        text,
        if AP {
            r#"{"amount":19.90}"#
        } else {
            r#"{"amount":"19.90"}"#
        }
    );
}

/// `Value` text, for the assertion above.
trait ToJson {
    fn to_string_json(&self) -> String;
}

impl ToJson for Value {
    fn to_string_json(&self) -> String {
        to_string(self).unwrap()
    }
}

#[test]
fn number_from_decimal_is_exact_or_none() {
    use blazingly_json::Number;
    // A whole number at scale 0 is exact in every build.
    for written in [
        "0",
        "7",
        "-7",
        "18446744073709551615",
        "-9223372036854775808",
        "123456789012345678901234567890",
        "-99999999999999999999999999999999999999",
    ] {
        let number = Number::from_decimal(dec(written)).unwrap();
        assert_eq!(number.to_string(), written);
        assert!(
            number.as_decimal().unwrap().is_identical(dec(written)),
            "{written}"
        );
    }
    // A scale: the number text with the feature, nothing without (an integer
    // cannot keep it, and an `f64` cannot be trusted to).
    for written in [
        "19.90",
        "2.00",
        "0.1",
        "-0.5",
        "0.00000000000000000000000000000000000001",
    ] {
        let number = Number::from_decimal(dec(written));
        if AP {
            let number = number.unwrap();
            assert_eq!(number.to_string(), written);
            assert!(
                number.as_decimal().unwrap().is_identical(dec(written)),
                "{written}"
            );
        } else {
            assert_eq!(number, None, "{written}");
        }
    }
}

#[test]
fn number_as_decimal() {
    use blazingly_json::Number;
    assert_eq!(Number::from(5_u8).as_decimal(), Some(dec("5")));
    assert_eq!(Number::from(-5_i64).as_decimal(), Some(dec("-5")));
    assert_eq!(
        Number::from(u64::MAX).as_decimal(),
        Some(dec("18446744073709551615"))
    );
    let wide: Number = "170141183460469231731687303715884105727".parse().unwrap();
    assert_eq!(wide.as_decimal(), None, "39 digits do not fit");
    let wide: Number = "12345678901234567890123".parse().unwrap();
    assert_eq!(
        wide.as_decimal().unwrap().to_string(),
        "12345678901234567890123"
    );
    let float = Number::from_f64(19.9).unwrap();
    assert_eq!(float.as_decimal(), None);
    assert_eq!(float.as_decimal_lossy().unwrap().to_string(), "19.9");
    // From 2^53 an f64 stands for a run of integers: not taken for one.
    assert_eq!(Number::from_f64(1e20).unwrap().as_decimal_lossy(), None);
    assert_eq!(
        Number::from_f64(9_007_199_254_740_992.0)
            .unwrap()
            .as_decimal_lossy(),
        None
    );
    assert_eq!(
        Number::from_f64(-123_456_789_012_345.0)
            .unwrap()
            .as_decimal_lossy()
            .unwrap()
            .to_string(),
        "-123456789012345"
    );
    assert_eq!(
        Number::from_f64(0.1 + 0.2).unwrap().as_decimal_lossy(),
        None
    );
    assert_eq!(Number::from_f64(1e-50).unwrap().as_decimal_lossy(), None);
}

// ---------------------------------------------------------------- Field, RawValue

#[test]
fn field_decimal_reads_a_member() {
    let mut cursor =
        blazingly_json::JsonCursor::from_str(r#"{"gross":19.90,"net":"16.50","fee":1}"#);
    cursor
        .object(|object| {
            let mut seen = Vec::new();
            while let Some(field) = object.next_field()? {
                let name = field.name().to_owned();
                seen.push((name, field.decimal()?));
            }
            assert_eq!(seen.len(), 3);
            assert!(seen[0].1.is_identical(dec("19.90")));
            assert!(seen[1].1.is_identical(dec("16.50")));
            assert!(seen[2].1.is_identical(dec("1")));
            Ok(())
        })
        .unwrap();
    // A value that is not a decimal is an error from `decimal()`.
    for bad in [
        r#"{"a":null}"#,
        r#"{"a":1e999}"#,
        r#"{"a":"1e5"}"#,
        r#"{"a":true}"#,
    ] {
        let mut cursor = blazingly_json::JsonCursor::from_str(bad);
        let result = cursor.object(|object| {
            let field = object.next_field()?.unwrap();
            field.decimal()
        });
        assert!(result.is_err(), "{bad}");
    }
}

#[test]
fn raw_value_and_raw_json_deliver_the_exact_number() {
    use blazingly_json::RawValue;

    #[derive(Deserialize)]
    struct Envelope<'a> {
        #[serde(borrow)]
        body: &'a RawValue,
    }

    let raw: Box<RawValue> = from_str("19.90").unwrap();
    let got = Decimal::deserialize(&*raw).unwrap();
    assert!(got.is_identical(dec("19.90")));
    let raw: Box<RawValue> = from_str(r#""19.90""#).unwrap();
    assert!(Decimal::deserialize(&*raw)
        .unwrap()
        .is_identical(dec("19.90")));
    let raw: Box<RawValue> = from_str("1.5e1").unwrap();
    assert!(Decimal::deserialize(&*raw).unwrap().is_identical(dec("15")));
    let raw: Box<RawValue> = from_str("null").unwrap();
    assert!(Decimal::deserialize(&*raw).is_err());

    // A `Decimal` embedded in a raw field is read from its text when asked.
    let envelope: Envelope = from_str(r#"{"body":{"amount":0.10}}"#).unwrap();
    let typed: Typed = from_str(envelope.body.get()).unwrap();
    assert!(typed.amount.is_identical(dec("0.10")));
}

// ---------------------------------------------------------------- README

/// The README's "Exact decimals for money" example, as written.
#[test]
fn readme_payment_example() -> Result<(), Error> {
    use blazingly_json::RoundingMode;

    #[derive(Serialize, Deserialize)]
    struct Payment<'a> {
        id: &'a str,
        currency: &'a str,
        amount: Decimal,
        #[serde(default)]
        fee: Option<Decimal>,
    }

    let json = r#"{"id":"p-1","currency":"EUR","amount":1999.90,"fee":0.50}"#;
    let payment: Payment = blazingly_json::from_str(json)?;
    assert_eq!(payment.amount.to_string(), "1999.90");
    assert_eq!(payment.amount, "1999.9".parse()?);
    assert!(!payment.amount.is_identical("1999.9".parse()?));
    let charged = payment.amount.checked_add(payment.fee.unwrap_or_default());
    assert_eq!(charged.unwrap().to_string(), "2000.40");
    assert_eq!(
        blazingly_json::to_string(&payment)?,
        r#"{"id":"p-1","currency":"EUR","amount":"1999.90","fee":"0.50"}"#
    );
    assert_eq!(payment.id, "p-1");
    assert_eq!(payment.currency, "EUR");

    let items = ["19.99", "0.01", "100.00"].map(|s| s.parse::<Decimal>().unwrap());
    let total = Decimal::checked_sum(items).expect("overflow");
    assert_eq!(total.to_string(), "120.00");
    assert_eq!(
        total.to_minor_units(2, RoundingMode::HalfEven),
        Some(12_000)
    );
    Ok(())
}

/// The numbers in the README's "Decimals in JSON and serde" section.
#[test]
fn readme_wei_amounts_are_not_changed_silently() {
    for written in ["1.000000000000000001", "0.1000000000000000000001"] {
        let value: Value = from_str(&format!(r#"{{"amount":{written}}}"#)).unwrap();
        match from_value::<Typed>(value) {
            Ok(typed) => assert!(typed.amount.is_identical(dec(written))),
            Err(error) => assert!(error.to_string().contains("binary float") && !AP),
        }
    }
}

// ---------------------------------------------------------------- nested shapes

#[test]
fn nested_containers_stay_exact() {
    #[allow(clippy::option_option)]
    #[derive(Debug, Serialize, Deserialize)]
    struct Order {
        lines: Vec<Line>,
        totals: BTreeMap<String, Decimal>,
        pair: (Decimal, Decimal),
        boxed: Box<Decimal>,
        maybe: Option<Option<Decimal>>,
    }
    #[derive(Debug, Serialize, Deserialize)]
    struct Line {
        qty: u32,
        price: Decimal,
    }
    let input = r#"{"lines":[{"qty":2,"price":19.90},{"qty":1,"price":0.05}],
        "totals":{"gross":39.85,"vat":"7.57"},"pair":[1.0,2.50],"boxed":3.140,"maybe":0.0}"#;
    let order: Order = from_str(input).unwrap();
    assert_eq!(order.lines[0].price.to_string(), "19.90");
    assert_eq!(order.lines[1].price.to_string(), "0.05");
    assert_eq!(order.totals["gross"].to_string(), "39.85");
    assert_eq!(order.totals["vat"].to_string(), "7.57");
    assert_eq!(order.pair.1.to_string(), "2.50");
    assert_eq!(order.boxed.to_string(), "3.140");
    assert_eq!(order.maybe, Some(Some(dec("0.0"))));
    let sum = Decimal::checked_sum(order.lines.iter().map(|line| line.price)).unwrap();
    assert_eq!(sum.to_string(), "19.95");
    // What is written reads back to the same amounts.
    let back: Order = from_str(&to_string(&order).unwrap()).unwrap();
    assert!(back.boxed.is_identical(order.boxed.as_ref().to_owned()));
    assert!(back.lines[0].price.is_identical(order.lines[0].price));
}

#[test]
fn lenient_refuses_a_big_integer_that_arrived_as_an_f64() {
    #[derive(Debug, Deserialize)]
    struct Soft {
        #[serde(with = "blazingly_json::decimal::serde::lenient")]
        a: Decimal,
    }
    // `10000000000000000000001` does not fit a u64, so a reader without exact
    // numbers turns it into the double 1e22, whose shortest text is one digit:
    // the digit guard alone would pass it as 10000000000000000000000.
    for text in [
        r#"{"a":10000000000000000000001}"#,
        r#"{"a":123456789012345678901234567890}"#,
        r#"{"a":-10000000000000000000001}"#,
    ] {
        let written = &text[5..text.len() - 1];
        // Through serde_json, which turns an integer above u64 into an f64
        // (unless built with arbitrary_precision): lenient must refuse that,
        // never read 1e22 as 10000000000000000000000.
        let via_json = serde_json::from_str::<Soft>(text);
        let json_value: serde_json::Value = serde_json::from_str(text).unwrap();
        if json_value["a"].is_f64() {
            let error = via_json.unwrap_err().to_string();
            assert!(error.contains("binary float"), "{text}: {error}");
        } else {
            assert_eq!(via_json.unwrap().a.to_string(), written, "{text}");
        }
        // This crate's `Value` holds the integer exactly in every build.
        let value: Value = from_str(text).unwrap();
        assert_eq!(
            from_value::<Soft>(value.clone()).unwrap().a.to_string(),
            written
        );
        assert_eq!(value["a"].as_decimal_lossy().unwrap().to_string(), written);
        // This crate's own text reader holds the integer exactly.
        let own: Soft = from_str(text).unwrap();
        assert_eq!(own.a.to_string(), written, "{text}");
    }
    // An integer below 2^53 and a fraction of up to 15 digits are still read.
    let value: Value = from_str(r#"{"a":9007199254740}"#).unwrap();
    assert_eq!(
        from_value::<Soft>(value).unwrap().a.to_string(),
        "9007199254740"
    );
}
#[test]
fn from_value_into_buffered_targets_reads_a_big_integer_exactly_or_errors() {
    // `from_value` into a flattened, internally tagged or untagged target is
    // read from serde's buffer, which has no 128-bit variant. Without
    // `arbitrary_precision` a wide integer arrives as the token map and is
    // exact. With it, `from_value` visits it as a `u128`/`i128`, as
    // `serde_json`'s `Value` does, and serde's buffer refuses that: an error,
    // never a changed amount (`tests/ap_differential` pins the same refusal in
    // `serde_json`).
    for written in [
        "12345678901234567890123",
        "-12345678901234567890123",
        "99999999999999999999999999999999999999",
        "-99999999999999999999999999999999999999",
    ] {
        let value: Value = from_str(&format!(
            r#"{{"id":1,"type":"Payment","amount":{written}}}"#
        ))
        .unwrap();
        let flat = from_value::<Flat>(value.clone()).map(|flat| flat.inner.amount);
        let tagged = from_value::<Tagged>(value.clone()).map(|Tagged::Payment { amount }| amount);
        let untagged =
            from_value::<Untagged>(value.clone()).map(|Untagged::Payment { amount }| amount);
        for (label, got) in [("flat", flat), ("tagged", tagged), ("untagged", untagged)] {
            exact_or_error(label, got, written, !AP);
        }
        // The typed read and the strict accessor are exact in every build.
        assert!(from_value::<Typed>(value.clone())
            .unwrap()
            .amount
            .is_identical(dec(written)));
        assert!(value["amount"]
            .as_decimal()
            .unwrap()
            .is_identical(dec(written)));
    }
}
#[test]
fn a_token_shaped_object_with_a_fraction_is_read_as_that_number_where_serde_buffers() {
    // `{"$serde_json::private::Number":"19.90"}` is how `serde_json` with
    // `arbitrary_precision` hands over a number kept as text, so a `Decimal`
    // that sees this shape in a buffer reads the text it holds: the amount the
    // document spells, exact, never a changed one. Where this crate reads the
    // field directly (not through serde's buffer) the object is not a number,
    // in every build.
    let object = r#"{"$serde_json::private::Number":"19.90"}"#;
    let typed = from_str::<Typed>(&format!(r#"{{"amount":{object}}}"#));
    let flat = from_str::<Flat>(&format!(r#"{{"id":1,"amount":{object}}}"#));
    let tagged = from_str::<Tagged>(&format!(r#"{{"type":"Payment","amount":{object}}}"#));
    let untagged = from_str::<Untagged>(&format!(r#"{{"amount":{object}}}"#));
    assert!(typed.unwrap_err().to_string().contains("decimal number"));
    // Every buffered read agrees with itself in every build: the spelled amount.
    assert!(flat.unwrap().inner.amount.is_identical(dec("19.90")));
    let Tagged::Payment { amount } = tagged.unwrap();
    assert!(amount.is_identical(dec("19.90")));
    let Untagged::Payment { amount } = untagged.unwrap();
    assert!(amount.is_identical(dec("19.90")));
    // The amount is never a different one, whatever text the object holds.
    for text in ["19.9", "0.5", "1e2", "-7", "0.1000000000000000000001"] {
        let object = format!(r#"{{"$serde_json::private::Number":"{text}"}}"#);
        let flat = from_str::<Flat>(&format!(r#"{{"id":1,"amount":{object}}}"#)).unwrap();
        assert!(flat.inner.amount.is_identical(dec(text)), "{text}");
    }
}

/// A number of the common shape is read a word at a time. It must read the same
/// wherever it stands (a long input, the end of the input, after white space),
/// obey `max_number` to the byte, and leave every error to the slow reader.
#[test]
fn common_shape_reads_the_same_in_every_position() {
    let tokens = [
        "0",
        "-0",
        "7",
        "-7",
        "19.90",
        "-19.90",
        "932222.00848816",
        "99967114.129",
        "0.000001",
        "12345678.12345678",
        "1234567890123456789",
        "-1.2345678901234567",
        "0.10",
        "100",
        "10.0",
    ];
    for token in tokens {
        // The expected value from the digits, without this crate's readers.
        let negative = token.starts_with('-');
        let digits: String = token.chars().filter(char::is_ascii_digit).collect();
        let scale = token.find('.').map_or(0, |dot| token.len() - dot - 1);
        let mantissa = digits.parse::<i128>().unwrap() * if negative { -1 } else { 1 };
        let expected = Decimal::new(mantissa, u32::try_from(scale).unwrap()).unwrap();

        let same = |value: Decimal, place: &str| {
            assert_eq!(
                (value.mantissa(), value.scale()),
                (expected.mantissa(), expected.scale()),
                "{token} {place}"
            );
        };
        same(from_str::<Decimal>(token).unwrap(), "alone");
        same(
            from_str::<Decimal>(&format!("  \n\t{token}\r\n ")).unwrap(),
            "padded",
        );
        let list = from_str::<Vec<Decimal>>(&format!("[ {token} ,{token}\n,{token}]")).unwrap();
        assert_eq!(list.len(), 3, "{token}");
        for value in list {
            same(value, "in an array");
        }
        let far = format!("[{}{token}{}]", " ".repeat(40), " ".repeat(40));
        same(
            from_str::<Vec<Decimal>>(&far).unwrap()[0],
            "far from both ends",
        );
        same(
            from_str::<Typed>(&format!("{{\"amount\":{token}}}"))
                .unwrap()
                .amount,
            "at the end of an object",
        );
    }

    // `max_number` counts the bytes of the token: the limit itself passes.
    let token = "12345.67890";
    for (limit, ok) in [(token.len(), true), (token.len() - 1, false)] {
        for input in [token.to_owned(), format!("[{token}{}]", " ".repeat(40))] {
            let limits = Limits::DEFAULT.max_number(limit);
            let result = if input.starts_with('[') {
                blazingly_json::from_str_with::<Vec<Decimal>>(&input, limits).map(|_| ())
            } else {
                blazingly_json::from_str_with::<Decimal>(&input, limits).map(|_| ())
            };
            assert_eq!(result.is_ok(), ok, "{input:?} limit {limit}");
        }
    }

    // Anything the word reader leaves alone keeps its error and its place.
    for (input, category, column) in [
        ("[1.5, 01 ,2]", ErrorCategory::Syntax, 8),
        ("[1.5, 1. ,2]", ErrorCategory::Syntax, 9),
        ("[1.5, 1.5.5 ,2]", ErrorCategory::Syntax, 10),
    ] {
        let error = from_str::<Vec<Decimal>>(&format!("{input}{}", " ".repeat(40))).unwrap_err();
        assert_eq!(error.category(), category, "{input}: {error}");
        assert_eq!(error.column(), column, "{input}: {error}");
    }
}
