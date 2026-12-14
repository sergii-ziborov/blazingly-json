//! The public formatting API (`bj::ser`): pretty output is byte-identical to
//! `serde_json`'s, with the default and with custom indents, through every
//! entry point.

use blazingly_json::ser::{CompactFormatter, PrettyFormatter, Serializer};
use blazingly_json::{
    from_str, json, to_string, to_string_pretty, to_vec, to_vec_pretty, to_writer,
    to_writer_pretty, Value,
};
use proptest::prelude::*;
use serde::Serialize;

fn leaf() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::Bool),
        any::<i64>().prop_map(|value| serde_json::Value::Number(value.into())),
        any::<u64>().prop_map(|value| serde_json::Value::Number(value.into())),
        // Dyadic fractions print the same shortest text in every float writer.
        any::<i32>().prop_map(|value| serde_json::json!(f64::from(value) / 8.0)),
        prop::collection::vec(any::<char>(), 0..12)
            .prop_map(|characters| characters.into_iter().collect())
            .prop_map(serde_json::Value::String),
    ]
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    leaf().prop_recursive(5, 96, 6, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..6).prop_map(serde_json::Value::Array),
            prop::collection::btree_map("\\PC{0,6}", inner, 0..6)
                .prop_map(|map| serde_json::Value::Object(map.into_iter().collect())),
        ]
    })
}

const INDENTS: [&[u8]; 5] = [b"  ", b"\t", b"    ", b"", b" "];

fn theirs_with_indent<T: Serialize>(value: &T, indent: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let formatter = serde_json::ser::PrettyFormatter::with_indent(indent);
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer).unwrap();
    out
}

fn ours_with_indent<T: Serialize>(value: &T, indent: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let formatter = PrettyFormatter::with_indent(indent);
    let mut serializer = Serializer::with_formatter(&mut out, formatter);
    value.serialize(&mut serializer).unwrap();
    out
}

/// Lines deeper than the table of indents the formatter writes in one piece
/// (64 bytes), for runs of spaces, of tabs, and for an indent that is neither.
#[test]
fn deep_nesting_is_byte_identical_to_serde_json() {
    let indents: [&[u8]; 8] = [
        b"  ", b"\t", b"    ", b"", b" ", b"\t\t\t", b" \t", b"       ",
    ];
    for depth in [1_usize, 31, 32, 33, 63, 64, 65, 129, 200] {
        let mut value = serde_json::json!({"leaf": [1, {}]});
        for level in 0..depth {
            value = if level % 2 == 0 {
                serde_json::json!({"k": value})
            } else {
                serde_json::json!([value, []])
            };
        }
        assert_eq!(
            to_string_pretty(&value).unwrap(),
            serde_json::to_string_pretty(&value).unwrap(),
            "depth {depth}"
        );
        for indent in indents {
            assert_eq!(
                ours_with_indent(&value, indent),
                theirs_with_indent(&value, indent),
                "depth {depth}, indent {indent:?}"
            );
        }
    }
}

proptest! {
    #[test]
    fn pretty_is_byte_identical_to_serde_json(reference in json_value()) {
        let expected = serde_json::to_string_pretty(&reference).unwrap();
        prop_assert_eq!(to_string_pretty(&reference).unwrap(), expected.clone());
        prop_assert_eq!(to_vec_pretty(&reference).unwrap(), expected.clone().into_bytes());

        let mut streamed = Vec::new();
        to_writer_pretty(&mut streamed, &reference).unwrap();
        let mut theirs = Vec::new();
        serde_json::to_writer_pretty(&mut theirs, &reference).unwrap();
        prop_assert_eq!(&streamed, &theirs);
        prop_assert_eq!(&streamed, expected.as_bytes());

        // From bj's own Value, parsed from compact text.
        let parsed: Value = from_str(&serde_json::to_string(&reference).unwrap()).unwrap();
        prop_assert_eq!(to_string_pretty(&parsed).unwrap(), expected);
    }

    #[test]
    fn custom_indents_are_byte_identical_to_serde_json(reference in json_value()) {
        for indent in INDENTS {
            prop_assert_eq!(
                ours_with_indent(&reference, indent),
                theirs_with_indent(&reference, indent),
                "indent {:?}", indent
            );
        }
    }

    #[test]
    fn compact_formatter_matches_to_string(reference in json_value()) {
        let mut out = Vec::new();
        reference
            .serialize(&mut Serializer::with_formatter(&mut out, CompactFormatter))
            .unwrap();
        prop_assert_eq!(out, to_vec(&reference).unwrap());
    }
}

#[derive(Serialize)]
struct Inner {
    id: u32,
    tags: Vec<&'static str>,
    none: Option<u8>,
    empty_vec: Vec<u8>,
}

#[derive(Serialize)]
struct Unit;

#[derive(Serialize)]
struct Newtype(u16);

#[derive(Serialize)]
struct Tuple(i8, &'static str, bool);

#[derive(Serialize)]
enum Shape {
    Empty,
    Newtype(Inner),
    Tuple(u8, u8),
    Struct { x: i32, inner: Inner },
    EmptyStruct {},
    EmptyTuple(),
}

#[derive(Serialize)]
struct Everything {
    text: &'static str,
    escaped: &'static str,
    int: i64,
    big: u128,
    neg: i128,
    float: f64,
    unit: (),
    unit_struct: Unit,
    newtype: Newtype,
    tuple: Tuple,
    shapes: Vec<Shape>,
    map: std::collections::BTreeMap<u32, Vec<Option<bool>>>,
    nested_empty: Vec<Vec<std::collections::BTreeMap<String, u8>>>,
}

fn everything() -> Everything {
    let inner = || Inner {
        id: 7,
        tags: vec!["a", "b\"c"],
        none: None,
        empty_vec: Vec::new(),
    };
    Everything {
        text: "plain",
        escaped: "tab\there \u{1} \u{7f} é \u{1F600} \\ / \"",
        int: -42,
        big: u128::MAX,
        neg: i128::MIN,
        float: 1.5e10,
        unit: (),
        unit_struct: Unit,
        newtype: Newtype(65_535),
        tuple: Tuple(-1, "x", true),
        shapes: vec![
            Shape::Empty,
            Shape::Newtype(inner()),
            Shape::Tuple(1, 2),
            Shape::Struct {
                x: -5,
                inner: inner(),
            },
            Shape::EmptyStruct {},
            Shape::EmptyTuple(),
        ],
        map: [
            (1, vec![Some(true), None]),
            (20, vec![]),
            (3, vec![Some(false)]),
        ]
        .into_iter()
        .collect(),
        nested_empty: vec![vec![], vec![std::collections::BTreeMap::default()]],
    }
}

#[test]
fn typed_data_model_is_byte_identical_to_serde_json() {
    let value = everything();
    assert_eq!(
        to_string_pretty(&value).unwrap(),
        serde_json::to_string_pretty(&value).unwrap()
    );
    for indent in INDENTS {
        assert_eq!(
            ours_with_indent(&value, indent),
            theirs_with_indent(&value, indent),
            "indent {indent:?}"
        );
    }
}

#[test]
fn documented_layout() {
    let value = json!({"a": [1, 2], "b": {}, "c": []});
    assert_eq!(
        to_string_pretty(&value).unwrap(),
        "{\n  \"a\": [\n    1,\n    2\n  ],\n  \"b\": {},\n  \"c\": []\n}"
    );
    assert_eq!(to_string_pretty(&1).unwrap(), "1");
    assert_eq!(to_string_pretty(&Vec::<u8>::new()).unwrap(), "[]");
}

#[test]
fn serializer_constructors_agree() {
    let value = json!({"k": [true, null]});
    let mut by_pretty = Serializer::pretty(Vec::new());
    value.serialize(&mut by_pretty).unwrap();
    let mut by_formatter = Serializer::with_formatter(Vec::new(), PrettyFormatter::new());
    value.serialize(&mut by_formatter).unwrap();
    let mut by_default = Serializer::with_formatter(Vec::new(), PrettyFormatter::default());
    value.serialize(&mut by_default).unwrap();
    let expected = to_vec_pretty(&value).unwrap();
    assert_eq!(by_pretty.get_ref(), &expected);
    assert_eq!(by_formatter.into_inner(), expected);
    assert_eq!(by_default.into_inner(), expected);

    let mut compact = Serializer::new(Vec::new());
    value.serialize(&mut compact).unwrap();
    compact.get_mut().push(b'\n');
    assert_eq!(
        compact.into_inner(),
        format!("{}\n", to_string(&value).unwrap()).into_bytes()
    );
}

#[test]
fn one_serializer_writes_several_values() {
    let mut serializer = Serializer::pretty(Vec::new());
    [1].serialize(&mut serializer).unwrap();
    serializer.get_mut().push(b'\n');
    json!({"k": 2}).serialize(&mut serializer).unwrap();
    assert_eq!(
        String::from_utf8(serializer.into_inner()).unwrap(),
        "[\n  1\n]\n{\n  \"k\": 2\n}"
    );
}

#[test]
fn indent_from_text_and_const_construction() {
    const TABS: PrettyFormatter<'static> = PrettyFormatter::with_indent(b"\t\t");
    const SPACES: PrettyFormatter<'static> = PrettyFormatter::with_indent_str("   ");
    let mut out = Vec::new();
    [[0]]
        .serialize(&mut Serializer::with_formatter(&mut out, TABS))
        .unwrap();
    assert_eq!(out, b"[\n\t\t[\n\t\t\t\t0\n\t\t]\n]");
    let mut out = Vec::new();
    [[0]]
        .serialize(&mut Serializer::with_formatter(&mut out, SPACES))
        .unwrap();
    assert_eq!(out, b"[\n   [\n      0\n   ]\n]");
}

#[test]
#[should_panic(expected = "not valid UTF-8")]
fn indent_that_is_not_utf8_is_rejected() {
    let _ = PrettyFormatter::with_indent(&[0xff, 0xfe]);
}

#[test]
fn pretty_failure_is_an_io_error_on_a_full_slice() {
    let mut buf = [0_u8; 6];
    let error = blazingly_json::to_slice_pretty(&[1, 2], &mut buf).unwrap_err();
    assert!(error.is_io());
}

#[test]
fn formatters_are_plain_values() {
    let pretty = PrettyFormatter::with_indent(b" ");
    let copy = pretty;
    assert_eq!(format!("{pretty:?}"), format!("{copy:?}"));
    assert_eq!(format!("{CompactFormatter:?}"), "CompactFormatter");
}

#[test]
fn to_writer_still_compact() {
    let mut out = Vec::new();
    to_writer(&mut out, &json!({"a": [1]})).unwrap();
    assert_eq!(out, br#"{"a":[1]}"#);
}
