//! `to_slice` and `SliceWriter`: serialization into a caller's buffer, with
//! and without the `std` feature (this file runs in both builds).

use blazingly_json::io::{self, SliceWriter, Write};
use blazingly_json::{
    json, to_slice, to_slice_pretty, to_string, to_string_pretty, to_vec, to_vec_pretty, to_writer,
    Value,
};
use proptest::prelude::*;
use serde::Serialize;

fn leaf() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::Bool),
        any::<i64>().prop_map(|value| serde_json::Value::Number(value.into())),
        any::<i32>().prop_map(|value| serde_json::json!(f64::from(value) / 8.0)),
        prop::collection::vec(any::<char>(), 0..12)
            .prop_map(|characters| characters.into_iter().collect())
            .prop_map(serde_json::Value::String),
    ]
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    leaf().prop_recursive(4, 64, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(serde_json::Value::Array),
            prop::collection::btree_map("\\PC{0,6}", inner, 0..5)
                .prop_map(|map| serde_json::Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #[test]
    fn to_slice_is_to_vec(reference in json_value()) {
        let expected = to_vec(&reference).unwrap();
        let mut buf = vec![0xAA_u8; expected.len() + 7];
        let len = to_slice(&reference, &mut buf).unwrap();
        prop_assert_eq!(len, expected.len());
        prop_assert_eq!(&buf[..len], expected.as_slice());
        // Nothing past the document is touched.
        prop_assert!(buf[len..].iter().all(|&byte| byte == 0xAA));

        let pretty = to_vec_pretty(&reference).unwrap();
        let mut buf = vec![0_u8; pretty.len()];
        prop_assert_eq!(to_slice_pretty(&reference, &mut buf).unwrap(), pretty.len());
        prop_assert_eq!(buf, pretty);
    }

    #[test]
    fn every_too_small_buffer_is_a_write_zero_error(reference in json_value()) {
        let expected = to_vec(&reference).unwrap();
        for size in [0, expected.len() / 2, expected.len().saturating_sub(1)] {
            if size >= expected.len() {
                continue;
            }
            let mut buf = vec![0_u8; size];
            let error = to_slice(&reference, &mut buf).unwrap_err();
            prop_assert!(error.is_io());
            prop_assert_eq!(error.io_error_kind(), Some(io::ErrorKind::WriteZero));
            // What was written is a prefix of the document.
            prop_assert!(expected.starts_with(&buf[..size.min(expected.len())]));
        }
    }
}

#[derive(Serialize)]
struct Telemetry<'a> {
    device: &'a str,
    seq: u64,
    temp: f64,
    ok: bool,
    tags: [&'a str; 2],
    note: Option<&'a str>,
}

#[test]
fn typed_value_exact_fit_and_one_short() {
    let value = Telemetry {
        device: "esp32-01",
        seq: 1234,
        temp: 21.5,
        ok: true,
        tags: ["a\"b", "c"],
        note: None,
    };
    let expected = to_string(&value).unwrap();
    assert_eq!(
        expected,
        r#"{"device":"esp32-01","seq":1234,"temp":21.5,"ok":true,"tags":["a\"b","c"],"note":null}"#
    );

    let mut exact = vec![0_u8; expected.len()];
    assert_eq!(to_slice(&value, &mut exact).unwrap(), expected.len());
    assert_eq!(exact, expected.as_bytes());

    let mut short = vec![0_u8; expected.len() - 1];
    let error = to_slice(&value, &mut short).unwrap_err();
    assert!(error.is_io());
    assert_eq!(error.category(), blazingly_json::ErrorCategory::Io);
    assert_eq!(error.io_error_kind(), Some(io::ErrorKind::WriteZero));
    assert_eq!(
        &short[..short.len() - 1],
        &expected.as_bytes()[..short.len() - 1]
    );
}

#[test]
fn empty_buffer_and_scalars() {
    assert_eq!(to_slice(&(), &mut [0_u8; 4]).unwrap(), 4);
    assert!(to_slice(&(), &mut []).unwrap_err().is_io());
    let mut buf = [0_u8; 4];
    assert_eq!(to_slice(&1, &mut buf).unwrap(), 1);
    assert_eq!(buf[0], b'1');
    assert_eq!(to_slice("", &mut buf).unwrap(), 2);
    assert_eq!(&buf[..2], b"\"\"");
    assert_eq!(to_slice(&Value::Null, &mut buf).unwrap(), 4);
}

#[test]
fn serialization_errors_are_not_io_errors() {
    // A sequence as a map key is a data error, not a full buffer.
    let mut map = std::collections::BTreeMap::new();
    map.insert(1_u8, 1_u8);
    let bad = std::collections::BTreeMap::from([(vec![1_u8], 1_u8)]);
    let mut buf = [0_u8; 64];
    assert!(to_slice(&map, &mut buf).is_ok());
    let error = to_slice(&bad, &mut buf).unwrap_err();
    assert!(!error.is_io());
    assert_eq!(error.io_error_kind(), None);
}

#[test]
fn pretty_slice_matches_pretty_string() {
    let value = json!({"a": [1, {"b": null}], "c": {}});
    let expected = to_string_pretty(&value).unwrap();
    let mut buf = [0_u8; 128];
    let len = to_slice_pretty(&value, &mut buf).unwrap();
    assert_eq!(&buf[..len], expected.as_bytes());
}

#[test]
fn slice_writer_tracks_and_returns_its_prefix() {
    let mut buf = [b'.'; 12];
    let mut writer = SliceWriter::new(&mut buf);
    assert!(writer.is_empty());
    assert_eq!(
        (writer.len(), writer.capacity(), writer.remaining()),
        (0, 12, 12)
    );
    to_writer(&mut writer, &[1, 2]).unwrap();
    assert_eq!((writer.len(), writer.remaining()), (5, 7));
    assert_eq!(writer.written(), b"[1,2]");
    assert!(!writer.is_empty());
    assert!(format!("{writer:?}").contains("capacity"));
    writer.write_all(b"xy").unwrap();
    assert_eq!(writer.flush().ok(), Some(()));
    let written = writer.into_written();
    assert_eq!(written, b"[1,2]xy");
    written[0] = b'(';
    assert_eq!(&buf, b"(1,2]xy.....");
}

#[test]
fn slice_writer_partial_write_then_error() {
    let mut buf = [0_u8; 4];
    let mut writer = SliceWriter::new(&mut buf);
    // `write` takes what fits, like `&mut [u8]`.
    assert_eq!(writer.write(b"abcdef").unwrap(), 4);
    assert_eq!(writer.write(b"x").unwrap(), 0);
    assert!(writer.write(b"").is_ok());
    let error = writer.write_all(b"y").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::WriteZero);
    assert_eq!(writer.written(), b"abcd");
}

#[test]
fn byte_slice_is_a_writer_in_both_builds() {
    // `impl Write for &mut [u8]`: std has it, the no_std shim adds it.
    let mut buf = [0_u8; 8];
    let mut cursor: &mut [u8] = &mut buf;
    to_writer(&mut cursor, &[1, 2, 3]).unwrap();
    let left = cursor.len();
    assert_eq!(left, 1);
    assert_eq!(&buf[..7], b"[1,2,3]");

    let mut small = [0_u8; 3];
    let mut cursor: &mut [u8] = &mut small;
    let error = to_writer(&mut cursor, &[1, 2, 3]).unwrap_err();
    assert_eq!(error.io_error_kind(), Some(io::ErrorKind::WriteZero));
}
