//! Deserializing from a borrowed `&Value`, from `Map` and `Number`, the
//! `IntoDeserializer` impls, and `value::Serializer`.
//!
//! Three references for every case: the owned `from_value` (same result and
//! the same error message), `serde_json`'s `&Value` deserializer (same result
//! where both accept), and the text parser.
#![allow(
    clippy::float_cmp,
    clippy::too_many_lines,
    clippy::cast_possible_wrap,
    clippy::cast_possible_truncation
)]

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::fmt::{Debug, Write as _};

use bj::{from_str, from_value, json, Decimal, Map, Number, RawJson, RawValue, Value};
use blazingly_json as bj;
use serde::de::{DeserializeOwned, IntoDeserializer};
use serde::{Deserialize, Serialize};

const AP: bool = cfg!(feature = "arbitrary_precision");

// ---------------------------------------------------------------- shapes

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Inner {
    a: i8,
    b: Option<bool>,
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Meters(f64);

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Pair(u8, String);

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Marker;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Record {
    id: u64,
    small: u8,
    signed: i32,
    negative: i64,
    ratio: f64,
    single: f32,
    flag: bool,
    name: String,
    letter: char,
    maybe: Option<String>,
    absent: Option<u32>,
    list: Vec<u16>,
    tuple: (u8, String, bool),
    nested: Inner,
    unit: (),
    big: u128,
    big_negative: i128,
    by_number: BTreeMap<u32, String>,
    by_signed: BTreeMap<i64, bool>,
    by_bool: BTreeMap<bool, u8>,
    by_char: HashMap<char, u8>,
    #[serde(default)]
    defaulted: Vec<u8>,
    newtype: Meters,
    pair: Pair,
    marker: Marker,
    bytes: Vec<u8>,
    #[serde(rename = "renamed-field")]
    renamed: i16,
}

const RECORD: &str = r#"{
    "id": 18446744073709551615, "small": 255, "signed": -2147483648,
    "negative": -9223372036854775808, "ratio": 2.5, "single": -0.25, "flag": true,
    "name": "café \"quoted\"", "letter": "é", "maybe": "here", "absent": null,
    "list": [1, 2, 65535], "tuple": [7, "seven", false], "nested": {"a": -128, "b": null},
    "unit": null, "big": 18446744073709551615, "big_negative": -9223372036854775808,
    "by_number": {"10": "ten", "2": "two"}, "by_signed": {"-1": true, "5": false},
    "by_bool": {"true": 1, "false": 0}, "by_char": {"x": 1, "y": 2},
    "newtype": 1.5, "pair": [9, "nine"], "marker": null, "bytes": [0, 127, 255],
    "renamed-field": -3
}"#;

#[derive(Debug, PartialEq, Deserialize, Serialize)]
enum External {
    Unit,
    Newtype(u32),
    Tuple(u8, String),
    Struct { a: i8, b: Option<bool> },
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "type")]
enum Internal {
    Ping,
    Call { method: String, id: u64 },
    Wrapped(Inner),
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "t", content = "c")]
enum Adjacent {
    Unit,
    Newtype(String),
    Tuple(u8, u8),
    Struct { x: f64 },
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
enum Untagged {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<Untagged>),
    Object(BTreeMap<String, Untagged>),
    Null(()),
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Flattened {
    id: u32,
    #[serde(flatten)]
    rest: BTreeMap<String, Untagged>,
}

// ---------------------------------------------------------------- harness

/// `T` read from `json` through a borrowed `bj::Value`, compared with the owned
/// `from_value` (result and error message), with `serde_json`'s `&Value`, and
/// with the text parser. Returns whether it was accepted.
fn three_way<T>(json: &str) -> bool
where
    T: DeserializeOwned + PartialEq + Debug,
{
    let ours: Value = from_str(json).unwrap_or_else(|error| panic!("{json}: {error}"));
    let theirs: serde_json::Value = serde_json::from_str(json).unwrap();

    let by_ref = T::deserialize(&ours).map_err(|error| error.to_string());
    let owned = from_value::<T>(ours.clone()).map_err(|error| error.to_string());
    assert_eq!(by_ref, owned, "&Value and from_value differ on {json}");

    let into = T::deserialize((&ours).into_deserializer()).map_err(|error| error.to_string());
    assert_eq!(into, by_ref, "into_deserializer of &Value on {json}");
    let into = T::deserialize(ours.clone().into_deserializer()).map_err(|error| error.to_string());
    assert_eq!(into, by_ref, "into_deserializer of Value on {json}");

    let serde_json_result = T::deserialize(&theirs);
    match (&by_ref, &serde_json_result) {
        (Ok(left), Ok(right)) => assert_eq!(left, right, "serde_json differs on {json}"),
        (Err(_), Err(_)) => {}
        (left, right) => panic!("{json}: ours {left:?}, serde_json {right:?}"),
    }

    // With `arbitrary_precision` the text parser hands a float to serde's
    // buffer (untagged, flatten) as the number token, where a `Value`, owned
    // or borrowed, visits it as an `f64` (as serde_json does): the documented
    // cost of the feature, so the text is compared in the default build only.
    if !AP {
        let text = from_str::<T>(json).map_err(|error| error.to_string());
        assert_eq!(
            text.is_ok(),
            by_ref.is_ok(),
            "text parser on {json}: {text:?}"
        );
        if let (Ok(left), Ok(right)) = (&text, &by_ref) {
            assert_eq!(left, right, "text parser on {json}");
        }
    }
    by_ref.is_ok()
}

// ---------------------------------------------------------------- typed data

#[test]
fn typed_structs_match_from_value_and_serde_json() {
    assert!(three_way::<Record>(RECORD));
    let ours: Value = from_str(RECORD).unwrap();
    let record = Record::deserialize(&ours).unwrap();
    assert_eq!(record.name, "caf\u{e9} \"quoted\"");
    assert_eq!(record.by_number[&10], "ten");
    assert_eq!(record.by_char[&'y'], 2);

    assert!(three_way::<Inner>(r#"{"a": 1}"#));
    assert!(three_way::<Inner>(
        r#"{"a": 1, "b": true, "ignored": [1, {"x": null}]}"#
    ));
    assert!(three_way::<Option<Inner>>("null"));
    assert!(three_way::<Option<Inner>>(r#"{"a": 0}"#));
    assert!(three_way::<Option<Option<u8>>>("null"));
    assert!(three_way::<Option<Option<u8>>>("4"));
    assert!(three_way::<Vec<Option<i64>>>("[null, -1, 2]"));
    assert!(three_way::<(u8, i8, f32, String)>(r#"[1, -1, 1.5, "s"]"#));
    assert!(three_way::<Meters>("3.25"));
    assert!(three_way::<Pair>(r#"[1, "one"]"#));
    assert!(three_way::<Marker>("null"));
    assert!(three_way::<()>("null"));
    assert!(three_way::<char>(r#""x""#));
    assert!(three_way::<u128>("18446744073709551615"));
    assert!(three_way::<i128>("-9223372036854775808"));
    assert!(three_way::<f64>("1e300"));
    assert!(three_way::<f32>("16777217"));
    assert!(three_way::<HashMap<String, Vec<Inner>>>(
        r#"{"x": [{"a": 1}, {"a": 2, "b": false}], "y": []}"#
    ));
    assert!(three_way::<Flattened>(
        r#"{"id": 1, "x": "y", "list": [1, 2.5, null], "nested": {"t": true}}"#
    ));
    assert!(three_way::<Value>(RECORD));
    assert!(three_way::<Number>("-12"));
    assert!(three_way::<serde_json::Value>(RECORD));
}

#[test]
fn every_enum_representation_matches() {
    for json in [
        r#""Unit""#,
        r#"{"Unit": null}"#,
        r#"{"Newtype": 5}"#,
        r#"{"Tuple": [1, "x"]}"#,
        r#"{"Struct": {"a": -1, "b": true}}"#,
        r#"{"Struct": {"a": -1}}"#,
    ] {
        assert!(three_way::<External>(json), "{json}");
    }
    for json in [
        r#""Nope""#,
        r#""Newtype""#,
        r#"{"Unit": 1}"#,
        r#"{"Newtype": "x"}"#,
        r#"{"Tuple": [1]}"#,
        r#"{"Tuple": [1, "x", 2]}"#,
        r#"{"Struct": [1]}"#,
        r#"{"Unit": null, "Newtype": 1}"#,
        "{}",
        "5",
        "[]",
        "null",
    ] {
        assert!(!three_way::<External>(json), "{json}");
    }

    for json in [
        r#"{"type": "Ping"}"#,
        r#"{"type": "Call", "method": "tools/list", "id": 3}"#,
        r#"{"id": 3, "method": "m", "type": "Call"}"#,
        r#"{"type": "Wrapped", "a": 1, "b": null}"#,
    ] {
        assert!(three_way::<Internal>(json), "{json}");
    }
    assert!(!three_way::<Internal>(r#"{"type": "Call", "id": 3}"#));
    assert!(!three_way::<Internal>(r#"{"method": "m"}"#));

    for json in [
        r#"{"t": "Unit"}"#,
        r#"{"t": "Newtype", "c": "text"}"#,
        r#"{"c": [1, 2], "t": "Tuple"}"#,
        r#"{"t": "Struct", "c": {"x": 0.5}}"#,
    ] {
        assert!(three_way::<Adjacent>(json), "{json}");
    }
    assert!(!three_way::<Adjacent>(r#"{"t": "Newtype"}"#));

    for json in [
        "true",
        "-7",
        "7",
        "2.5",
        r#""s""#,
        "null",
        r#"[1, "a", [false, null], {"k": 1.25}]"#,
        r#"{"a": {"b": [1, 2]}, "c": "d"}"#,
    ] {
        assert!(three_way::<Untagged>(json), "{json}");
    }
}

#[test]
fn type_errors_are_the_owned_errors() {
    for json in ["[1]", r#""x""#, "1", "true", "null", "{}", r#"{"a": 300}"#] {
        three_way::<Inner>(json);
        three_way::<u8>(json);
        three_way::<i64>(json);
        three_way::<u128>(json);
        three_way::<f32>(json);
        three_way::<bool>(json);
        three_way::<char>(json);
        three_way::<String>(json);
        three_way::<()>(json);
        three_way::<Vec<u8>>(json);
        three_way::<(u8,)>(json);
        three_way::<BTreeMap<String, u8>>(json);
        three_way::<BTreeMap<u8, u8>>(json);
        three_way::<Marker>(json);
        three_way::<Pair>(json);
    }
    for json in ["300", "-1", "1.5", r#""ab""#, r#""""#] {
        three_way::<u8>(json);
        three_way::<char>(json);
        three_way::<f32>(json);
    }
    // An f64 beyond the f32 range: an error both ways here (serde_json gives
    // infinity), with the same message.
    let value: Value = from_str("3.5e38").unwrap();
    let by_ref = f32::deserialize(&value).unwrap_err().to_string();
    assert_eq!(by_ref, from_value::<f32>(value).unwrap_err().to_string());
    assert!(!three_way::<BTreeMap<u8, u8>>(r#"{"x": 1}"#));
    assert!(!three_way::<Inner>(r#"{"b": true}"#));
}

// ---------------------------------------------------------------- borrowing

#[derive(Debug, Deserialize)]
enum Kind<'a> {
    Named(&'a str),
}

#[derive(Debug, Deserialize)]
struct Borrowed<'a> {
    name: &'a str,
    #[serde(borrow)]
    cow: Cow<'a, str>,
    #[serde(borrow)]
    tags: Vec<&'a str>,
    #[serde(borrow)]
    attributes: BTreeMap<&'a str, &'a str>,
    #[serde(borrow)]
    kind: Kind<'a>,
    #[serde(borrow)]
    maybe: Option<&'a str>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type")]
enum Tagged<'a> {
    Text { text: &'a str },
}

fn same_str(left: &str, right: &str) -> bool {
    std::ptr::eq(left, right)
}

#[test]
fn strings_and_keys_are_borrowed_from_the_value() {
    let value: Value = from_str(
        r#"{"name": "né", "cow": "c\"o\"w", "tags": ["a", "b"],
            "attributes": {"k1": "v1", "k2": "v2"}, "kind": {"Named": "x"},
            "maybe": "m"}"#,
    )
    .unwrap();
    let borrowed = Borrowed::deserialize(&value).unwrap();
    assert!(same_str(borrowed.name, value["name"].as_str().unwrap()));
    assert!(
        matches!(borrowed.cow, Cow::Borrowed(text) if same_str(text, value["cow"].as_str().unwrap()))
    );
    assert!(same_str(
        borrowed.tags[1],
        value["tags"][1].as_str().unwrap()
    ));
    let object = value["attributes"].as_object().unwrap();
    for ((key, text), (their_key, their_text)) in borrowed.attributes.iter().zip(object.iter()) {
        assert!(same_str(key, their_key));
        assert!(same_str(text, their_text.as_str().unwrap()));
    }
    let Kind::Named(named) = borrowed.kind;
    assert!(same_str(named, value["kind"]["Named"].as_str().unwrap()));
    assert!(same_str(
        borrowed.maybe.unwrap(),
        value["maybe"].as_str().unwrap()
    ));

    // serde_json's `&Value` borrows the same fields.
    let theirs: serde_json::Value = serde_json::to_value(&value).unwrap();
    let their_borrowed = Borrowed::deserialize(&theirs).unwrap();
    assert_eq!(their_borrowed.name, borrowed.name);
    assert_eq!(their_borrowed.tags, borrowed.tags);
    assert_eq!(their_borrowed.attributes, borrowed.attributes);

    // An owned `Value` has nothing to lend.
    assert!(Borrowed::deserialize(value.clone()).is_err());

    // Through serde's buffer (internally tagged) the string stays borrowed.
    let value: Value = from_str(r#"{"text": "hello", "type": "Text"}"#).unwrap();
    let Tagged::Text { text } = Tagged::deserialize(&value).unwrap();
    assert!(same_str(text, value["text"].as_str().unwrap()));
    assert!(Tagged::deserialize(value.clone()).is_err());

    // A borrowed str key from a map, a borrowed variant name.
    let value: Value = from_str(r#"{"Named": "y"}"#).unwrap();
    let Kind::Named(named) = Kind::deserialize(&value).unwrap();
    assert_eq!(named, "y");
}

// ---------------------------------------------------------------- private tokens

#[derive(Debug, Deserialize)]
struct Envelope {
    id: u32,
    params: Box<RawValue>,
}

/// Only ever an error: the field is not read.
#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct BorrowedEnvelope<'a> {
    #[serde(borrow)]
    params: &'a RawValue,
}

#[allow(dead_code)]
#[derive(Debug, Deserialize)]
struct JsonEnvelope<'a> {
    #[serde(borrow)]
    params: RawJson<'a>,
}

#[test]
fn a_boxed_raw_value_is_the_value_written_back() {
    let json = r#"{"id": 1, "params": {"b": [1, 2.5, "x\n", null], "a": {"deep": true}}}"#;
    let ours: Value = from_str(json).unwrap();
    let expected = bj::to_string(&ours["params"]).unwrap();
    assert_eq!(expected, r#"{"a":{"deep":true},"b":[1,2.5,"x\n",null]}"#);

    let by_ref = Envelope::deserialize(&ours).unwrap();
    let owned: Envelope = from_value(ours.clone()).unwrap();
    assert_eq!(by_ref.id, 1);
    assert_eq!(by_ref.params.get(), expected);
    assert_eq!(owned.params.get(), expected);

    // serde_json writes its value back the same way.
    let theirs: serde_json::Value = serde_json::from_str(json).unwrap();
    let their_raw: Box<serde_json::value::RawValue> =
        serde_json::from_value(theirs["params"].clone()).unwrap();
    assert_eq!(their_raw.get(), expected);

    // Bare, from every kind of value, through a borrowed and an owned `Value`.
    for json in [
        "null",
        "true",
        "-5",
        "18446744073709551616",
        "1.5",
        r#""s""#,
        "[]",
        "{}",
    ] {
        let value: Value = from_str(json).unwrap();
        let expected = bj::to_string(&value).unwrap();
        assert_eq!(
            Box::<RawValue>::deserialize(&value).unwrap().get(),
            expected
        );
        assert_eq!(
            from_value::<Box<RawValue>>(value.clone()).unwrap().get(),
            expected
        );
        let object = value.as_object();
        if let Some(object) = object {
            assert_eq!(
                Box::<RawValue>::deserialize(object).unwrap().get(),
                expected
            );
            assert_eq!(
                Box::<RawValue>::deserialize(object.clone()).unwrap().get(),
                expected
            );
        }
        // A raw value read back is the value.
        let raw = Box::<RawValue>::deserialize(&value).unwrap();
        assert_eq!(from_str::<Value>(raw.get()).unwrap(), value);
    }
    // Optional, and inside an enum's buffer.
    let value: Value = from_str(r#"[null, {"a": 1}]"#).unwrap();
    let options = Vec::<Option<Box<RawValue>>>::deserialize(&value).unwrap();
    assert!(options[0].is_none());
    assert_eq!(options[1].as_ref().unwrap().get(), r#"{"a":1}"#);
}

#[test]
fn borrowed_raw_json_is_an_error_from_a_value() {
    let value: Value = from_str(r#"{"params": {"a": 1}}"#).unwrap();
    for error in [
        BorrowedEnvelope::deserialize(&value)
            .map(|_| ())
            .unwrap_err(),
        BorrowedEnvelope::deserialize(value.clone())
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert!(error.to_string().contains("borrowed raw JSON"), "{error}");
    }
    for error in [
        JsonEnvelope::deserialize(&value).map(|_| ()).unwrap_err(),
        JsonEnvelope::deserialize(value.clone())
            .map(|_| ())
            .unwrap_err(),
        <RawJson as Deserialize>::deserialize(&value["params"])
            .map(|_| ())
            .unwrap_err(),
        <RawJson as Deserialize>::deserialize(value["params"].as_object().unwrap())
            .map(|_| ())
            .unwrap_err(),
    ] {
        assert!(error.to_string().contains("RawJson"), "{error}");
        assert_eq!(error.category(), bj::ErrorCategory::Data);
    }
    // serde_json refuses a borrowed raw value from its `Value` too.
    let theirs: serde_json::Value = serde_json::from_str(r#"{"params": {"a": 1}}"#).unwrap();
    assert!(<&serde_json::value::RawValue>::deserialize(&theirs["params"]).is_err());
}

#[derive(Debug, Deserialize)]
struct Priced {
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
struct Lenient {
    #[serde(with = "blazingly_json::decimal::serde::lenient")]
    amount: Decimal,
}

#[derive(Debug, Deserialize)]
struct MaybePriced {
    amount: Option<Decimal>,
}

/// The decimal read from `amount` in `json`, through a borrowed and an owned
/// `Value`; both must agree, error messages included.
fn decimal_both(json: &str) -> Result<Decimal, String> {
    let value: Value = from_str(json).unwrap();
    let by_ref = Priced::deserialize(&value).map(|p| p.amount);
    let owned = from_value::<Priced>(value.clone()).map(|p| p.amount);
    match (&by_ref, &owned) {
        (Ok(left), Ok(right)) => assert!(left.is_identical(*right), "{json}"),
        (Err(left), Err(right)) => assert_eq!(left.to_string(), right.to_string(), "{json}"),
        _ => panic!("{json}: {by_ref:?} against {owned:?}"),
    }
    let bare = Decimal::deserialize(&value["amount"]).map_err(|error| error.to_string());
    assert_eq!(
        bare.as_ref().ok().map(ToString::to_string),
        by_ref.as_ref().ok().map(ToString::to_string)
    );
    by_ref.map_err(|error| error.to_string())
}

#[test]
fn decimals_read_the_exact_number_as_from_an_owned_value() {
    let exact = |json: &str, text: &str| {
        let decimal = decimal_both(json).unwrap_or_else(|error| panic!("{json}: {error}"));
        assert_eq!(decimal.to_string(), text, "{json}");
    };
    exact(r#"{"amount": 19}"#, "19");
    exact(r#"{"amount": -7}"#, "-7");
    exact(r#"{"amount": "19.90"}"#, "19.90");
    exact(r#"{"amount": "-0.001"}"#, "-0.001");
    exact(
        r#"{"amount": 123456789012345678901234567890}"#,
        "123456789012345678901234567890",
    );
    exact(
        r#"{"amount": 99999999999999999999999999999999999999}"#,
        "99999999999999999999999999999999999999",
    );
    if AP {
        // The number kept its text, so the scale is kept.
        exact(r#"{"amount": 19.90}"#, "19.90");
        exact(
            r#"{"amount": 1.000000000000000001}"#,
            "1.000000000000000001",
        );
        exact(r#"{"amount": 1e3}"#, "1000");
    } else {
        // An f64 is never trusted for a decimal.
        for json in [r#"{"amount": 19.90}"#, r#"{"amount": 0.5}"#] {
            assert!(decimal_both(json).is_err(), "{json}");
        }
    }
    for json in [
        r#"{"amount": "1e5"}"#,
        r#"{"amount": "x"}"#,
        r#"{"amount": true}"#,
        r#"{"amount": null}"#,
        r#"{"amount": [1]}"#,
        r#"{"amount": 999999999999999999999999999999999999999}"#,
    ] {
        assert!(decimal_both(json).is_err(), "{json}");
    }
    // The number token object is a number in a `Value` only with the feature.
    let token = r#"{"amount": {"$serde_json::private::Number": "1.5"}}"#;
    if AP {
        exact(token, "1.5");
    } else {
        assert!(decimal_both(token).is_err());
    }

    // Lenient reads an f64 through the 15-digit guard, both ways.
    let value: Value = from_str(r#"{"amount": 19.9}"#).unwrap();
    assert_eq!(
        Lenient::deserialize(&value).unwrap().amount.to_string(),
        "19.9"
    );
    assert_eq!(
        from_value::<Lenient>(value).unwrap().amount.to_string(),
        "19.9"
    );
    let value: Value = from_str(r#"{"amount": null}"#).unwrap();
    assert_eq!(MaybePriced::deserialize(&value).unwrap().amount, None);
    let value: Value = json!({"amount": "2.50"});
    assert_eq!(
        MaybePriced::deserialize(&value)
            .unwrap()
            .amount
            .unwrap()
            .to_string(),
        "2.50"
    );
    // A Value written from a Decimal reads back the same Decimal.
    let price: Decimal = "1234.5600".parse().unwrap();
    let value = bj::to_value(price).unwrap();
    assert!(Decimal::deserialize(&value).unwrap().is_identical(price));
}

#[test]
fn numbers_kept_as_text_visit_as_from_an_owned_value() {
    for json in [
        "0",
        "-1",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775809",
        "1329227995784915872903807060280344575",
        "1329227995784915872903807060280344576",
        "340282366920938463463374607431768211456",
        "-123456789012345678901234567890123456789012",
        "1.5",
        "-0",
        "-0.0",
        "1.00",
        "1e2",
        "1E400",
        "0.1",
    ] {
        let Ok(value) = from_str::<Value>(json) else {
            assert!(!AP && json == "1E400", "{json}");
            continue;
        };
        // Value and Number round trips, borrowed, owned and from the Number.
        assert_eq!(Value::deserialize(&value).unwrap(), value, "{json}");
        assert_eq!(from_value::<Value>(value.clone()).unwrap(), value, "{json}");
        let Value::Number(number) = &value else {
            panic!("{json}")
        };
        assert_eq!(&Number::deserialize(&value).unwrap(), number, "{json}");
        assert_eq!(&Number::deserialize(number).unwrap(), number, "{json}");
        assert_eq!(
            &Number::deserialize(number.clone()).unwrap(),
            number,
            "{json}"
        );
        assert_eq!(
            &Number::deserialize(number.clone().into_deserializer()).unwrap(),
            number,
            "{json}"
        );
        assert_eq!(
            bj::to_string(&value).unwrap(),
            bj::to_string(number).unwrap()
        );

        // Into serde_json's Value, and every primitive, the same both ways.
        let by_ref = serde_json::Value::deserialize(&value).map_err(|e| e.to_string());
        let owned = from_value::<serde_json::Value>(value.clone()).map_err(|e| e.to_string());
        assert_eq!(by_ref, owned, "{json}");
        macro_rules! same {
            ($($type:ty),+) => {$(
                let by_ref = <$type>::deserialize(&value).map_err(|e| e.to_string());
                let owned = from_value::<$type>(value.clone()).map_err(|e| e.to_string());
                let number_ref = <$type>::deserialize(number).map_err(|e| e.to_string());
                let number_owned = <$type>::deserialize(number.clone()).map_err(|e| e.to_string());
                assert_eq!(by_ref, owned, "{} {json}", stringify!($type));
                assert_eq!(number_ref, owned, "{} {json}", stringify!($type));
                assert_eq!(number_owned, owned, "{} {json}", stringify!($type));
            )+};
        }
        same!(u8, i8, u64, i64, u128, i128, f32, f64, String, bool, Untagged);
        let by_ref = Option::<f64>::deserialize(&value).map(|v| v.map(f64::to_bits));
        let owned = from_value::<Option<f64>>(value.clone()).map(|v| v.map(f64::to_bits));
        assert_eq!(
            by_ref.map_err(|e| e.to_string()),
            owned.map_err(|e| e.to_string())
        );
    }
}

// ---------------------------------------------------------------- Map, Number

#[test]
fn maps_deserialize_as_the_object_value_holding_them() {
    let value: Value = from_str(r#"{"a": 1, "b": null}"#).unwrap();
    let object = value.as_object().unwrap();
    assert_eq!(Inner::deserialize(object).unwrap(), Inner { a: 1, b: None });
    assert_eq!(
        Inner::deserialize(object.clone()).unwrap(),
        Inner { a: 1, b: None }
    );
    assert_eq!(
        Inner::deserialize(object.into_deserializer()).unwrap(),
        Inner { a: 1, b: None }
    );
    assert_eq!(
        Inner::deserialize(object.clone().into_deserializer()).unwrap(),
        Inner { a: 1, b: None }
    );
    let borrowed = BTreeMap::<&str, Option<u8>>::deserialize(object).unwrap();
    assert_eq!(borrowed["a"], Some(1));
    assert_eq!(Option::<Inner>::deserialize(object).unwrap().unwrap().a, 1);
    assert_eq!(Value::deserialize(object).unwrap(), value);
    assert_eq!(Value::deserialize(object.clone()).unwrap(), value);

    let one: Value = from_str(r#"{"Newtype": 9}"#).unwrap();
    let one_object = one.as_object().unwrap();
    assert_eq!(
        External::deserialize(one_object).unwrap(),
        External::Newtype(9)
    );
    assert_eq!(
        External::deserialize(one_object.clone()).unwrap(),
        External::Newtype(9)
    );

    // Everything else is the error a `Value::Object` gives, word for word.
    macro_rules! same_error {
        ($($type:ty),+) => {$(
            let from_value_ref = <$type>::deserialize(&value).map(|_| ()).unwrap_err().to_string();
            let from_map_ref = <$type>::deserialize(object).map(|_| ()).unwrap_err().to_string();
            let from_map = <$type>::deserialize(object.clone()).map(|_| ()).unwrap_err().to_string();
            assert_eq!(from_map_ref, from_value_ref, "{}", stringify!($type));
            assert_eq!(from_map, from_value_ref, "{}", stringify!($type));
        )+};
    }
    same_error!(
        bool,
        i8,
        i16,
        i32,
        i64,
        i128,
        u8,
        u16,
        u32,
        u64,
        u128,
        f32,
        f64,
        char,
        String,
        Vec<u8>,
        (),
        Marker,
        (u8, u8),
        Pair,
        External,
        Decimal,
        Meters
    );
    let error = <&str>::deserialize(object).unwrap_err().to_string();
    assert_eq!(error, <&str>::deserialize(&value).unwrap_err().to_string());
    let error = serde_bytes_like(object);
    assert_eq!(error, serde_bytes_like(&value));

    // An empty object is no enum either.
    let empty = Map::new();
    assert!(External::deserialize(&empty).is_err());
    assert!(External::deserialize(empty).is_err());
}

/// A visitor that asks for bytes, as `serde_bytes` does.
fn serde_bytes_like<'de, D: serde::Deserializer<'de, Error = bj::Error>>(
    deserializer: D,
) -> String {
    struct Bytes;
    impl serde::de::Visitor<'_> for Bytes {
        type Value = ();
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("bytes")
        }
    }
    deserializer
        .deserialize_bytes(Bytes)
        .unwrap_err()
        .to_string()
}

#[test]
fn ignored_values_and_identifiers() {
    #[derive(Debug, Deserialize, PartialEq)]
    #[serde(deny_unknown_fields)]
    struct Strict {
        a: u8,
    }
    assert!(three_way::<Strict>(r#"{"a": 1}"#));
    assert!(!three_way::<Strict>(r#"{"a": 1, "b": 2}"#));
    let value: Value = from_str(r#"{"a": 1}"#).unwrap();
    serde::de::IgnoredAny::deserialize(&value).unwrap();
    serde::de::IgnoredAny::deserialize(value.as_object().unwrap()).unwrap();
}

#[test]
fn values_pass_through_serdes_value_deserializers() {
    // `IntoDeserializer` lets serde's combinators carry `Value`s and `&Value`s.
    let entries = vec![("a", Value::from(1)), ("b", Value::from(2))];
    let map = BTreeMap::<String, u8>::deserialize(
        serde::de::value::MapDeserializer::<_, bj::Error>::new(entries.into_iter()),
    )
    .unwrap();
    assert_eq!(map["b"], 2);

    let values = [json!("x"), json!("y")];
    let strings = Vec::<&str>::deserialize(serde::de::value::SeqDeserializer::<_, bj::Error>::new(
        values.iter(),
    ))
    .unwrap();
    assert_eq!(strings, ["x", "y"]);

    let numbers = vec![Number::from(1), Number::from(2)];
    let sum: Vec<u8> = Vec::deserialize(serde::de::value::SeqDeserializer::<_, bj::Error>::new(
        numbers.into_iter(),
    ))
    .unwrap();
    assert_eq!(sum, [1, 2]);

    let objects = [json!({"a": 1}).as_object().unwrap().clone()];
    let inners: Vec<Inner> = Vec::deserialize(
        serde::de::value::SeqDeserializer::<_, bj::Error>::new(objects.iter()),
    )
    .unwrap();
    assert_eq!(inners, [Inner { a: 1, b: None }]);
}

// ---------------------------------------------------------------- value::Serializer

#[test]
fn the_value_serializer_is_to_value() {
    let value: Value = from_str(RECORD).unwrap();
    let record = Record::deserialize(&value).unwrap();
    let serialized = record.serialize(bj::value::Serializer).unwrap();
    assert_eq!(serialized, bj::to_value(&record).unwrap());
    assert_eq!(Record::deserialize(&serialized).unwrap(), record);
    // And it agrees with serde_json's value serializer.
    let theirs = record.serialize(serde_json::value::Serializer).unwrap();
    assert_eq!(serde_json::Value::deserialize(&serialized).unwrap(), theirs);

    for variant in [
        External::Unit,
        External::Newtype(1),
        External::Tuple(2, "t".into()),
        External::Struct {
            a: -1,
            b: Some(true),
        },
    ] {
        let ours = variant.serialize(bj::value::Serializer).unwrap();
        assert_eq!(External::deserialize(&ours).unwrap(), variant);
        let theirs = serde_json::to_value(&variant).unwrap();
        assert_eq!(serde_json::to_value(&ours).unwrap(), theirs);
    }
    let raw = bj::to_raw_value(&json!({"z": [1]})).unwrap();
    assert_eq!(
        raw.serialize(bj::value::Serializer).unwrap(),
        json!({"z": [1]})
    );
    assert!(f64::NAN.serialize(bj::value::Serializer).unwrap().is_null());
    let unit = bj::value::Serializer;
    let copy = unit;
    assert_eq!(1_u8.serialize(unit).unwrap(), 1_u8.serialize(copy).unwrap());
}

// ---------------------------------------------------------------- corpus

/// A small deterministic generator of nested values.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: u64) -> u64 {
        self.next() % bound
    }
}

fn random_json(rng: &mut Rng, depth: u32, out: &mut String) {
    let choice = if depth == 0 {
        rng.below(6)
    } else {
        rng.below(8)
    };
    match choice {
        0 => out.push_str("null"),
        1 => out.push_str(if rng.below(2) == 0 { "true" } else { "false" }),
        2 => out.push_str(&(rng.next() as i64 >> rng.below(64)).to_string()),
        3 => write!(out, "{}{}", rng.next(), rng.next()).unwrap(),
        4 => write!(
            out,
            "{}.{}e{}",
            rng.below(1000),
            rng.below(1000),
            rng.below(40)
        )
        .unwrap(),
        5 => out.push_str(
            ["\"\"", "\"a\"", "\"\\u00e9\\n\"", "\"\\ud83d\\ude00\""][rng.below(4) as usize],
        ),
        6 => {
            out.push('[');
            for index in 0..rng.below(4) {
                if index > 0 {
                    out.push(',');
                }
                random_json(rng, depth - 1, out);
            }
            out.push(']');
        }
        _ => {
            out.push('{');
            for index in 0..rng.below(4) {
                if index > 0 {
                    out.push(',');
                }
                write!(out, "\"k{}\":", rng.below(6)).unwrap();
                random_json(rng, depth - 1, out);
            }
            out.push('}');
        }
    }
}

#[test]
fn random_documents_round_trip_through_a_borrowed_value() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..3_000 {
        let mut json = String::new();
        random_json(&mut rng, 4, &mut json);
        let value: Value = from_str(&json).unwrap_or_else(|error| panic!("{json}: {error}"));
        assert_eq!(Value::deserialize(&value).unwrap(), value, "{json}");
        let by_ref = serde_json::Value::deserialize(&value).map_err(|e| e.to_string());
        let owned = from_value::<serde_json::Value>(value.clone()).map_err(|e| e.to_string());
        assert_eq!(by_ref, owned, "{json}");
        let raw = Box::<RawValue>::deserialize(&value).unwrap();
        assert_eq!(raw.get(), bj::to_string(&value).unwrap());
        let any = Untagged::deserialize(&value).map_err(|e| e.to_string());
        let any_owned = from_value::<Untagged>(value.clone()).map_err(|e| e.to_string());
        assert_eq!(any, any_owned, "{json}");
    }
}

#[test]
fn the_json_test_suite_round_trips_through_a_borrowed_value() {
    let dir =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/json_test_suite/test_parsing");
    // The fixtures are in the repository only, not in the packaged crate.
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let mut checked = 0;
    for entry in entries {
        let path = entry.unwrap().path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let Ok(value) = from_str::<Value>(&text) else {
            continue;
        };
        assert_eq!(Value::deserialize(&value).unwrap(), value, "{path:?}");
        let by_ref = serde_json::Value::deserialize(&value).map_err(|e| e.to_string());
        let owned = from_value::<serde_json::Value>(value.clone()).map_err(|e| e.to_string());
        assert_eq!(by_ref, owned, "{path:?}");
        checked += 1;
    }
    assert!(checked > 90, "{checked}");
}
