//! Truncated input is `Eof`, like `serde_json`: every proper prefix of a valid
//! document either is itself a complete value or fails with
//! `ErrorCategory::Eof`, never `Syntax`. Malformed input stays `Syntax`.
//!
//! The prefixes are checked on every entry point: `Value`, typed structs and
//! collections, the `JsonObject` derive, `JsonCursor`, `Document`, the slice
//! stream, the readers and the value streams, always against `serde_json`.
#![cfg(feature = "std")]

use blazingly_json::{
    array_from_reader, from_reader, from_slice, from_str, json_lines, stream_from_reader,
    Deserializer, Document, Error, ErrorCategory, JsonCursor, Value,
};
use proptest::prelude::*;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{self, Read};

/// Valid documents of every shape: containers, strings with escapes and
/// multi-byte characters, numbers, literals, whitespace, deep nesting.
const DOCS: &[&str] = &[
    r#"{"a":[1.5e-3,-12,true,false,null,"x"],"b":{"c":"d"},"e":[]}"#,
    r#"[1, 2.5, -0.0, 1E+2, 0, 10, "s", [], {}, [[1],[2,[3]]]]"#,
    r#"{"s":"plain","esc":"a\"b\\c\/d\b\f\n\r\t","u":"\u00e9\u20ac\ud83d\ude00","raw":"é€😀 ünï"}"#,
    "  \n\t{ \"k\" : [ 1 , 2 ] }  \r\n",
    r#""top level string with \u00e9 and é and 😀""#,
    r#""x""#,
    r"[true]",
    r#"{"a":null}"#,
    "[ ]",
    "{ }",
    "true",
    "false",
    "null",
    "-12.5e-3",
    "0.25",
    "[[[[[[1]]]]]]",
    r#"{"a":{"b":{"c":[{"d":"e"}]}}}"#,
    r#"{"k\u00e9y":"v\ud83d\ude00","é":"\u00e9"}"#,
    r#"["\ud834\udd1e","\u0041\u0042","\\u0041"]"#,
    r"[-0, -1, 1e5, 1E-5, 12345678901234567890, 0.5e+10]",
];

/// Documents with several values, for the value streams. Every value ends in
/// a delimiter or whitespace, so a complete prefix is never ambiguous.
const STREAMS: &[&str] = &[
    "{\"a\":[1,2]}\n\"str\\u00e9\" [true,null,-0.5e3]\n{\"k\":\"v\"} ",
    "[1][2][3] {} [] \"\" ",
    "{\"é\":\"€😀\"}\n{\"é\":\"\\ud83d\\ude00\"}\n",
    "true false null [true] ",
];

/// A reader that hands out at most `chunk` bytes per call.
struct Chunked<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn their_category(error: &serde_json::Error) -> ErrorCategory {
    match error.classify() {
        serde_json::error::Category::Io => ErrorCategory::Io,
        serde_json::error::Category::Syntax => ErrorCategory::Syntax,
        serde_json::error::Category::Data => ErrorCategory::Data,
        serde_json::error::Category::Eof => ErrorCategory::Eof,
    }
}

/// Every proper byte prefix of `doc`, the empty one included. Large documents
/// are sampled: all prefixes near both ends, every few bytes in between.
fn prefixes(doc: &str) -> Vec<&[u8]> {
    let bytes = doc.as_bytes();
    (0..bytes.len())
        .filter(|&len| bytes.len() <= 600 || len < 250 || len + 250 > bytes.len() || len % 7 == 0)
        .map(|len| &bytes[..len])
        .collect()
}

/// A prefix of a valid document either is itself valid (then the reference
/// accepts it too) or ends early: `Eof`, located at the end of the input.
fn check(api: &str, prefix: &[u8], result: Result<(), Error>) {
    let shown = String::from_utf8_lossy(prefix);
    match (result, serde_json::from_slice::<serde_json::Value>(prefix)) {
        (Ok(()), Ok(_)) => {}
        (Err(error), Err(theirs)) => {
            assert_eq!(
                their_category(&theirs),
                ErrorCategory::Eof,
                "{api}: serde_json on {shown:?}"
            );
            assert_eq!(
                error.category(),
                ErrorCategory::Eof,
                "{api}: {shown:?}: {error}"
            );
            assert_eq!(
                error.byte_offset(),
                Some(prefix.len()),
                "{api}: {shown:?}: {error}"
            );
        }
        (ours, theirs) => panic!("{api}: {shown:?}: ours {ours:?}, serde_json {theirs:?}"),
    }
}

/// The steps of a stream as categories: `None` for a value.
fn steps<T, E>(
    items: impl Iterator<Item = Result<T, E>>,
    category: fn(&E) -> ErrorCategory,
) -> Vec<Option<ErrorCategory>> {
    let mut steps = Vec::new();
    for item in items {
        match item {
            Ok(_) => steps.push(None),
            Err(error) => {
                steps.push(Some(category(&error)));
                break;
            }
        }
    }
    steps
}

fn ours_category(error: &Error) -> ErrorCategory {
    error.category()
}

fn theirs_category(error: &serde_json::Error) -> ErrorCategory {
    their_category(error)
}

/// The value streams over one prefix, against `serde_json`'s stream.
fn check_streams(prefix: &[u8], lines: bool) {
    let shown = String::from_utf8_lossy(prefix);
    let theirs = steps(
        serde_json::Deserializer::from_slice(prefix).into_iter::<serde_json::Value>(),
        theirs_category,
    );
    let mut all = vec![(
        "slice stream",
        steps(
            Deserializer::from_slice(prefix).into_iter::<Value>(),
            ours_category,
        ),
    )];
    if let Ok(text) = std::str::from_utf8(prefix) {
        all.push((
            "str stream",
            steps(
                Deserializer::from_str(text).into_iter::<Value>(),
                ours_category,
            ),
        ));
    }
    for chunk in [1, 3, 64] {
        all.push((
            "reader stream",
            steps(
                stream_from_reader::<_, Value>(Chunked {
                    data: prefix,
                    chunk,
                }),
                ours_category,
            ),
        ));
    }
    if lines && !prefix.contains(&b'\n') {
        all.push((
            "json_lines",
            steps(
                json_lines::<_, Value>(Chunked {
                    data: prefix,
                    chunk: 5,
                }),
                ours_category,
            ),
        ));
    }
    for (api, ours) in all {
        assert_eq!(ours, theirs, "{api}: {shown:?}");
    }
}

/// Every entry point that takes one document and builds a `Value`-like tree.
fn check_value_apis(doc: &str) {
    for prefix in prefixes(doc) {
        check(
            "from_slice::<Value>",
            prefix,
            from_slice::<Value>(prefix).map(drop),
        );
        check(
            "Document::parse_slice",
            prefix,
            Document::parse_slice(prefix).map(drop),
        );
        check(
            "from_slice::<()>",
            prefix,
            from_slice::<serde::de::IgnoredAny>(prefix).map(drop),
        );
        check(
            "from_reader",
            prefix,
            from_reader::<_, Value>(Chunked {
                data: prefix,
                chunk: 4,
            })
            .map(drop),
        );
        if let Ok(text) = std::str::from_utf8(prefix) {
            check(
                "from_str::<Value>",
                prefix,
                from_str::<Value>(text).map(drop),
            );
            check("Document::parse", prefix, Document::parse(text).map(drop));
            check(
                "from_str::<IgnoredAny>",
                prefix,
                from_str::<serde::de::IgnoredAny>(text).map(drop),
            );
        }
        check_streams(prefix, !doc.contains('\n'));
    }
}

#[test]
fn every_prefix_of_a_document_is_eof_on_value_apis() {
    for doc in DOCS {
        check_value_apis(doc);
    }
}

#[test]
fn every_prefix_of_a_value_stream_ends_in_eof() {
    for doc in STREAMS {
        for prefix in prefixes(doc) {
            check_streams(prefix, false);
        }
    }
}

/// JSON Lines over every prefix: the lines before the last one are complete,
/// the last one is cut anywhere.
#[test]
fn every_prefix_of_json_lines_ends_in_eof() {
    let doc = "{\"a\":1}\n  \n[2,\"é\\u00e9\"]\n\"x😀\"\n{\"k\":[true,null,-1.5e3]}";
    for prefix in prefixes(doc) {
        let theirs: Vec<_> = prefix
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.iter().all(u8::is_ascii_whitespace))
            .map(|line| {
                serde_json::from_slice::<serde_json::Value>(line)
                    .err()
                    .map(|error| their_category(&error))
            })
            .collect();
        for chunk in [1, 5, 4096] {
            let ours: Vec<_> = json_lines::<_, Value>(Chunked {
                data: prefix,
                chunk,
            })
            .map(|item| item.err().map(|error| error.category()))
            .collect();
            assert_eq!(
                ours,
                theirs,
                "{:?} chunk {chunk}",
                String::from_utf8_lossy(prefix)
            );
        }
    }
}

/// Typed deserialization of `doc` into `T`: every proper prefix is Eof.
fn check_typed<T: DeserializeOwned>(doc: &str) {
    from_str::<T>(doc).unwrap_or_else(|error| {
        panic!(
            "{doc:?} is not a valid {}: {error}",
            std::any::type_name::<T>()
        )
    });
    for prefix in prefixes(doc) {
        check(
            std::any::type_name::<T>(),
            prefix,
            from_slice::<T>(prefix).map(drop),
        );
        check(
            "from_reader",
            prefix,
            from_reader::<_, T>(Chunked {
                data: prefix,
                chunk: 3,
            })
            .map(drop),
        );
        if let Ok(text) = std::str::from_utf8(prefix) {
            check(
                std::any::type_name::<T>(),
                prefix,
                from_str::<T>(text).map(drop),
            );
        }
    }
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Inner {
    x: f64,
    ok: bool,
    none: Option<u8>,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Rec {
    id: u64,
    name: String,
    tags: Vec<String>,
    nested: Inner,
    list: Vec<f64>,
    flag: Option<bool>,
    signed: i32,
}

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
enum Shape {
    Unit,
    Newtype(String),
    Tuple(u8, String),
    Struct { a: i64, b: Vec<bool> },
}

#[test]
fn every_prefix_of_a_typed_document_is_eof() {
    check_typed::<Rec>(
        r#"{"id":7,"name":"é\u00e9\n😀","tags":["a","b"],"nested":{"x":1.5e-3,"ok":true,"none":null},"list":[1,-2,3.25],"flag":false,"signed":-9,"extra":{"deep":[1,{"a":"b\u00e9"}],"t":true}}"#,
    );
    check_typed::<Rec>(
        "{ \"id\" : 0 , \"name\" : \"\" , \"tags\" : [ ] , \"nested\" : { \"x\" : 0.5 , \"ok\" : false , \"none\" : 3 } , \"list\" : [ ] , \"signed\" : 0 }",
    );
    check_typed::<Vec<u8>>("[1, 22, 255, 0]");
    check_typed::<(u8, String, bool)>(r#"[1,"é\u00e9",true]"#);
    check_typed::<BTreeMap<String, Vec<i32>>>(r#"{"k":[1,-2],"é":[],"z":[3]}"#);
    check_typed::<Vec<Shape>>(
        r#"["Unit",{"Newtype":"é"},{"Tuple":[1,"x"]},{"Struct":{"a":-5,"b":[true,false]}}]"#,
    );
    check_typed::<String>(r#""a\u00e9\ud83d\ude00é\n""#);
    check_typed::<f64>("-12.5e-3");
    check_typed::<u64>("12345");
    check_typed::<i64>("-12345");
    check_typed::<bool>("false");
    check_typed::<Option<u32>>("null");
    check_typed::<()>("null");
}

#[cfg(feature = "derive")]
mod derive {
    use super::*;
    use blazingly_json::JsonObject;

    #[derive(Debug, JsonObject)]
    #[allow(dead_code)]
    struct Arguments<'a> {
        query: &'a str,
        limit: u64,
        include_source: bool,
    }

    #[derive(Debug, JsonObject)]
    #[allow(dead_code)]
    struct ToolCall<'a> {
        method: &'a str,
        #[serde(default)]
        id: Option<u64>,
        params: Arguments<'a>,
    }

    const CALLS: &[&str] = &[
        r#"{"method":"tools/call","id":7,"params":{"query":"entry é€","limit":20,"include_source":true}}"#,
        r#"{ "params" : { "limit" : 1 , "query" : "q😀" , "include_source" : false } , "method" : "m" , "ignored" : [ 1 , { "a" : "b\u00e9" } ] }"#,
    ];

    #[test]
    fn every_prefix_of_a_derived_object_is_eof() {
        for doc in CALLS {
            ToolCall::from_json_str(doc).unwrap();
            for prefix in prefixes(doc) {
                check(
                    "from_json_slice",
                    prefix,
                    ToolCall::from_json_slice(prefix).map(drop),
                );
                check(
                    "decode_slice",
                    prefix,
                    ToolCall::decode_slice(prefix).map(drop),
                );
                assert!(
                    ToolCall::recognize_slice(prefix).is_none(),
                    "recognize_slice accepted {:?}",
                    String::from_utf8_lossy(prefix)
                );
                if let Ok(text) = std::str::from_utf8(prefix) {
                    check(
                        "from_json_str",
                        prefix,
                        ToolCall::from_json_str(text).map(drop),
                    );
                    check("decode_str", prefix, ToolCall::decode_str(text).map(drop));
                    assert!(
                        ToolCall::recognize_str(text).is_none(),
                        "recognize_str accepted {text:?}"
                    );
                }
            }
        }
    }
}

/// Walks a request with the cursor: strings, numbers, booleans, nested
/// objects, raw values and skipped fields.
fn walk(cursor: &mut JsonCursor<'_>) -> Result<(), Error> {
    cursor.object(|request| {
        while let Some(field) = request.next_field()? {
            match field.name() {
                "id" | "method" => drop(field.string()?),
                "count" => drop(field.unsigned()?),
                "neg" => drop(field.signed()?),
                "flag" => drop(field.boolean()?),
                "arguments" => drop(field.raw()?),
                "tags" => drop(field.deserialize::<Vec<String>>()?),
                "params" => field.object(|params| {
                    while let Some(field) = params.next_field()? {
                        match field.name() {
                            "name" => drop(field.string()?),
                            _ => field.skip()?,
                        }
                    }
                    Ok(())
                })?,
                _ => field.skip()?,
            }
        }
        Ok(())
    })?;
    cursor.end()
}

#[test]
fn every_prefix_of_a_cursor_document_is_eof() {
    for doc in [
        r#"{"jsonrpc":"2.0","id":"req-7","method":"tools/call","ignored":[1,2,3,{"a":"\u00e9"}],"params":{"name":"q\u00e9","other":[null],"arguments":{"query":"é€","limit":20}},"count":42,"neg":-5,"flag":true,"tags":["a","é"],"last":1.5e3}"#,
        "{ \"id\" : \"x\" , \"params\" : { \"name\" : \"n\\ud83d\\ude00\" } , \"count\" : 1 , \"arguments\" : [ 1 , 2 ] }",
    ] {
        walk(&mut JsonCursor::from_str(doc)).unwrap();
        for prefix in prefixes(doc) {
            check(
                "JsonCursor::from_slice",
                prefix,
                walk(&mut JsonCursor::from_slice(prefix)),
            );
            if let Ok(text) = std::str::from_utf8(prefix) {
                check(
                    "JsonCursor::from_str",
                    prefix,
                    walk(&mut JsonCursor::from_str(text)),
                );
            }
        }
    }
}

/// Malformed input is a syntax error, on every entry point that has no other
/// way to describe it, and it is the same category as `serde_json` reports.
#[test]
fn malformed_input_stays_syntax() {
    for input in [
        "x",
        "{1:2}",
        "[1,]",
        "{\"a\":1,}",
        "01",
        "-01",
        "[1 2]",
        "{\"a\" 1}",
        "{\"a\":1 \"b\":2}",
        "\"\\q\"",
        "\"a\nb\"",
        "\"a\tb\"",
        "trux",
        "nulx",
        "tru e",
        "[tx]",
        // The offending byte is the last one: still malformed, not cut short.
        "\"\\x",
        "[\"\\q",
        "\"\\udc00",
        "\"\\ud800\\u0041",
        "\"\\ud800\\ud800",
        "\"\\u12g4",
        "\"\\u12x4\"",
        "\"\\u12\"",
        "\"\\u1\"x",
        "\"\\ud800x\"",
        "\"\\ud800\\u0041\"",
        "\"\\udc00\"",
        "1.x",
        "1ex",
        "1e+x",
        "-x",
        "[1]x",
        "{\"a\":1}}",
        "]",
        "}",
        ",",
        ":",
        "\"a\" \"b\"",
        "[\"a\" \"b\"]",
    ] {
        let expected = ErrorCategory::Syntax;
        // `serde_json` wants four bytes after `\u` before it looks at them, so
        // it reports `"\u12"` as `Eof`. The closing quote is not a hex digit,
        // so no document starts like that: it is malformed.
        if !["\"\\u12\"", "\"\\u1\"x"].contains(&input) {
            let theirs = serde_json::from_str::<serde_json::Value>(input).unwrap_err();
            assert_eq!(their_category(&theirs), expected, "serde_json on {input:?}");
        }
        let bytes = input.as_bytes();
        for (api, result) in [
            ("from_str", from_str::<Value>(input).map(drop)),
            ("from_slice", from_slice::<Value>(bytes).map(drop)),
            ("Document", Document::parse(input).map(drop)),
            ("Document slice", Document::parse_slice(bytes).map(drop)),
            (
                "from_reader",
                from_reader::<_, Value>(Chunked {
                    data: bytes,
                    chunk: 2,
                })
                .map(drop),
            ),
            (
                "ignored",
                from_str::<serde::de::IgnoredAny>(input).map(drop),
            ),
        ] {
            let error = result.unwrap_err();
            assert_eq!(error.category(), expected, "{api}: {input:?}: {error}");
        }
        if input.starts_with('{') {
            assert_eq!(
                walk(&mut JsonCursor::from_str(input))
                    .unwrap_err()
                    .category(),
                expected,
                "cursor: {input:?}"
            );
        }
    }
}

/// Invalid UTF-8 that is not a cut-off character is a syntax error at the
/// first bad byte, and a complete value followed by a cut-off character stays
/// one too.
#[test]
fn invalid_utf8_stays_syntax() {
    for bytes in [
        &b"\"\xff\""[..],
        b"\"\xc3(\"",
        b"[\"a\", \"\xe2\x28\xa1\"]",
        b"[1]\xc3",
        b"\"x\" \xe2\x82",
        b"\xff",
    ] {
        for (api, result) in [
            ("from_slice", from_slice::<Value>(bytes).map(drop)),
            ("Document", Document::parse_slice(bytes).map(drop)),
        ] {
            let error = result.unwrap_err();
            assert_eq!(
                error.category(),
                ErrorCategory::Syntax,
                "{api}: {bytes:?}: {error}"
            );
        }
        // The slice stream checks UTF-8 lazily; the value that hits the bad
        // byte still fails with a syntax error, never `Eof`.
        let last = Deserializer::from_slice(bytes)
            .into_iter::<Value>()
            .last()
            .unwrap();
        assert_eq!(
            last.unwrap_err().category(),
            ErrorCategory::Syntax,
            "slice stream: {bytes:?}"
        );
    }
    // A string cut inside a character is a truncated document.
    for bytes in [&b"\"\xc3"[..], b"[\"a\\n\xe2\x82", b"{\"k\":\"\xf0\x9f\x98"] {
        let error = from_slice::<Value>(bytes).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Eof, "{bytes:?}: {error}");
        assert_eq!(error.byte_offset(), Some(bytes.len()));
        let error = Document::parse_slice(bytes).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Eof, "{bytes:?}: {error}");
        assert_eq!(error.byte_offset(), Some(bytes.len()));
    }
}

/// Positions of a few truncations, exactly.
#[test]
fn eof_is_located_at_the_end_of_the_input() {
    for (input, line, column) in [
        ("", 1, 1),
        ("[", 1, 2),
        ("[1,", 1, 4),
        ("tru", 1, 4),
        ("\"ab", 1, 4),
        ("\"ab\\", 1, 5),
        ("\"\\u12", 1, 6),
        ("\"\\ud800", 1, 8),
        ("1.", 1, 3),
        ("-", 1, 2),
        ("{\"a\":1\n", 2, 1),
        ("[\n \"x", 2, 4),
    ] {
        for (api, error) in [
            ("from_str", from_str::<Value>(input).unwrap_err()),
            ("Document", Document::parse(input).unwrap_err()),
        ] {
            assert_eq!(error.category(), ErrorCategory::Eof, "{api}: {input:?}");
            assert_eq!(
                (error.line(), error.column(), error.byte_offset()),
                (line, column, Some(input.len())),
                "{api}: {input:?}"
            );
        }
    }
}

fn leaf() -> impl Strategy<Value = serde_json::Value> {
    prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::Bool),
        any::<i64>().prop_map(|value| serde_json::Value::Number(value.into())),
        any::<f64>()
            .prop_filter("finite", |value| value.is_finite())
            .prop_map(|value| serde_json::json!(value)),
        prop::collection::vec(any::<char>(), 0..12)
            .prop_map(|characters| characters.into_iter().collect())
            .prop_map(serde_json::Value::String),
    ]
}

fn json_value() -> impl Strategy<Value = serde_json::Value> {
    leaf().prop_recursive(4, 48, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..5).prop_map(serde_json::Value::Array),
            prop::collection::btree_map("\\PC{0,6}", inner, 0..5)
                .prop_map(|map| serde_json::Value::Object(map.into_iter().collect())),
        ]
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn every_prefix_of_a_random_document_is_eof(reference in json_value(), pretty in any::<bool>()) {
        let doc = if pretty {
            serde_json::to_string_pretty(&reference).unwrap()
        } else {
            serde_json::to_string(&reference).unwrap()
        };
        check_value_apis(&doc);
    }
}

/// Valid array documents for the array stream.
const ARRAY_DOCS: &[&str] = &[
    r#"[{"a":[1.5e-3,-12,true,false,null,"x"],"b":{"c":"d"}}, [], {}, "s"]"#,
    r#"[1, 2.5, -0.0, 1E+2, 0, 10, "s", [], {}, [[1],[2,[3]]]]"#,
    r#"["plain", "a\"b\\c\/d\b\f\n\r\t", "\u00e9\u20ac\ud83d\ude00", "é€😀 ünï"]"#,
    "  \n\t[ 1 , 2 , { \"k\" : [ 1 , 2 ] } ]  \r\n",
    r#"[[[[[[1]]]]]] "#,
];

/// Every proper prefix of a valid array, cut anywhere a character allows and
/// read one byte at a time, gives what `Vec<Value>` gives: the same elements,
/// and for a prefix that is not a complete array the same `Eof` error, located
/// at the end of the input.
#[test]
fn every_prefix_of_an_array_ends_in_eof_on_the_array_stream() {
    for doc in ARRAY_DOCS {
        for end in 0..doc.len() {
            if !doc.is_char_boundary(end) {
                continue;
            }
            let prefix = &doc.as_bytes()[..end];
            let shown = String::from_utf8_lossy(prefix);
            let expected = from_slice::<Vec<Value>>(prefix);
            let mut stream = array_from_reader::<_, Value>(Chunked {
                data: prefix,
                chunk: 1,
            });
            let mut values = Vec::new();
            let mut failure = None;
            for item in &mut stream {
                match item {
                    Ok(value) => values.push(value),
                    Err(error) => failure = Some(error),
                }
            }
            match (expected, failure) {
                (Ok(expected), None) => assert_eq!(values, expected, "{shown:?}"),
                (Err(expected), Some(error)) => {
                    assert_eq!(error.category(), ErrorCategory::Eof, "{shown:?}: {error}");
                    assert_eq!(error.byte_offset(), Some(prefix.len()), "{shown:?}");
                    assert_eq!(
                        (error.line(), error.column(), error.byte_offset()),
                        (expected.line(), expected.column(), expected.byte_offset()),
                        "{shown:?}"
                    );
                    assert_eq!(error.to_string(), expected.to_string(), "{shown:?}");
                    assert!(
                        serde_json::from_slice::<Vec<serde_json::Value>>(prefix)
                            .is_err_and(|theirs| their_category(&theirs) == ErrorCategory::Eof),
                        "{shown:?}"
                    );
                }
                (expected, failure) => {
                    panic!("{shown:?}: slice {expected:?}, array stream {failure:?}")
                }
            }
        }
    }
}
