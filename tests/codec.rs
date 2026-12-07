#![cfg(feature = "derive")]

use blazingly_json::{ErrorCategory, JsonObject, Limits};

#[derive(Debug, PartialEq, JsonObject)]
struct Ping<'a> {
    method: &'a str,
    #[serde(default)]
    id: Option<u64>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Arguments<'a> {
    query: &'a str,
    limit: u64,
    include_source: bool,
}

#[derive(Debug, PartialEq, JsonObject)]
struct ToolCall<'a> {
    method: &'a str,
    params: Arguments<'a>,
}

#[derive(Debug, PartialEq, JsonObject)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Strict<'a> {
    protocol_version: &'a str,
}

#[test]
fn cursor_compares_unescaped_field_names() {
    let mut cursor = blazingly_json::JsonCursor::from_str(r#"{"met\u0068od":"ping"}"#);
    cursor
        .object(|object| {
            let field = object.next_field()?.expect("field");
            assert_eq!(field.name(), "method");
            assert_eq!(field.string()?.as_ref(), "ping");
            Ok(())
        })
        .unwrap();
}

#[test]
fn order_independent_decoder_accepts_spaces_aliases_and_extra_fields() {
    let ping = Ping::from_json_str(r#"{ "id" : 7 , "method" : "ping" }"#).unwrap();
    assert_eq!(
        ping,
        Ping {
            method: "ping",
            id: Some(7)
        }
    );

    let escaped = Ping::from_json_str(r#"{"met\u0068od":"ping"}"#).unwrap();
    assert_eq!(escaped.method, "ping");

    let extra = Ping::from_json_str(r#"{"method":"ping","ignored":true}"#).unwrap();
    assert_eq!(extra.method, "ping");
    assert_eq!(extra.id, None);

    assert!(Ping::recognize_str(r#"{"method":"ping"}"#).is_some());
    assert!(Ping::recognize_str(r#"{"method":"ping","id":7}"#).is_some());
    assert_eq!(
        Ping::recognize_str(r#"{"method":"ping","id":7}"#)
            .unwrap()
            .id,
        Some(7)
    );
}

#[test]
fn required_fields_defaults_and_duplicates_match_across_paths() {
    assert_eq!(
        Ping::from_json_str(r#"{"method":"ping"}"#).unwrap().id,
        None
    );
    assert!(Ping::from_json_str(r#"{"id":1}"#)
        .unwrap_err()
        .to_string()
        .contains("missing field"));

    let duplicate = r#"{"method":"ping","method":"tools/call"}"#;
    let escaped_dup = r#"{"method":"ping","met\u0068od":"tools/call"}"#;
    for input in [duplicate, escaped_dup] {
        let error = Ping::from_json_str(input).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data);
        assert!(error.to_string().contains("duplicate field"));
        assert!(Ping::recognize_str(input).is_none());
    }
}

#[test]
fn exact_layout_hits_and_near_misses_share_semantics() {
    let compact = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true}}"#;
    let recognized = ToolCall::recognize_str(compact).unwrap();
    let decoded = ToolCall::decode_str(compact).unwrap();
    assert_eq!(recognized, decoded);
    assert_eq!(recognized.params.limit, 20);

    let spaced = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source": true}}"#;
    assert_eq!(ToolCall::recognize_str(spaced).unwrap(), decoded);
    assert_eq!(ToolCall::from_json_str(spaced).unwrap(), decoded);

    let padded = r#"{ "method" : "tools/call" , "params" : { "query" : "entry points" , "limit" : 20 , "include_source" : true } }"#;
    assert_eq!(ToolCall::recognize_str(padded).unwrap(), decoded);

    let reordered = r#"{"params":{"limit":20,"include_source":true,"query":"entry points"},"method":"tools/call"}"#;
    assert!(ToolCall::recognize_str(reordered).is_none());
    assert_eq!(ToolCall::from_json_str(reordered).unwrap(), decoded);

    let near_miss = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true,"extra":1}}"#;
    assert_eq!(
        ToolCall::recognize_str(near_miss).unwrap().params.query,
        "entry points"
    );
    assert_eq!(
        ToolCall::from_json_str(near_miss).unwrap().params.query,
        "entry points"
    );
}

#[test]
fn encoder_round_trips_through_both_decoders() {
    let call = ToolCall {
        method: "tools/call",
        params: Arguments {
            query: "entry points",
            limit: 20,
            include_source: true,
        },
    };
    let encoded = call.encode_string().unwrap();
    assert_eq!(ToolCall::recognize_str(&encoded).unwrap(), call);
    assert_eq!(ToolCall::decode_str(&encoded).unwrap(), call);
    assert_eq!(ToolCall::from_json_slice(encoded.as_bytes()).unwrap(), call);
}

#[test]
fn deny_unknown_fields_and_limits_are_enforced() {
    assert!(Strict::recognize_str(r#"{"protocolVersion":"1","extra":true}"#).is_none());
    assert!(Strict::from_json_str(r#"{"protocolVersion":"1","extra":true}"#).is_err());
    assert!(Ping::recognize_str(r#"{"method":"ping","ignored":true}"#).is_some());
    assert_eq!(
        Strict::from_json_str(r#"{"protocolVersion":"1"}"#)
            .unwrap()
            .protocol_version,
        "1"
    );

    let error = blazingly_json::from_str_with::<blazingly_json::Value>(
        r#"{"a":1}"#,
        Limits::DEFAULT.max_input(3),
    )
    .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);

    let oversize =
        Ping::from_json_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_input(3)).unwrap_err();
    assert_eq!(oversize.category(), ErrorCategory::Limit);
    assert!(Ping::recognize_str(r#"{"method":"ping"}"#).is_some());

    let shallow =
        Ping::from_json_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_depth(0)).unwrap_err();
    assert_eq!(shallow.category(), ErrorCategory::Limit);

    assert!(
        Ping::recognize_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(3)).is_none()
    );
    assert_eq!(
        Ping::from_json_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(3))
            .unwrap_err()
            .category(),
        ErrorCategory::Limit
    );
    assert!(
        Ping::recognize_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(4)).is_none(),
        "known key `method` is six source bytes and must honor max_string"
    );
    assert_eq!(
        Ping::from_json_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(4))
            .unwrap_err()
            .category(),
        ErrorCategory::Limit
    );
    assert!(
        Ping::recognize_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(6)).is_some()
    );
    assert!(
        Ping::from_json_str_with(r#"{"method":"ping"}"#, Limits::DEFAULT.max_string(6)).is_ok()
    );

    assert!(Arguments::recognize_str_with(
        r#"{"query":"q","limit":20,"include_source":true}"#,
        Limits::DEFAULT.max_number(1)
    )
    .is_none());
    assert!(Arguments::recognize_str_with(
        r#"{"query":"q","limit":20,"include_source":true}"#,
        Limits::DEFAULT.max_collection(2)
    )
    .is_none());
    assert!(Arguments::recognize_str_with(
        r#"{"query":"q","limit":20,"include_source":true}"#,
        Limits::DEFAULT.max_collection(3)
    )
    .is_some());
}

#[allow(clippy::unnecessary_wraps)]
fn default_limit() -> Option<u64> {
    Some(20)
}

fn skipped_label() -> String {
    "from-default".to_owned()
}

#[derive(Debug, PartialEq, JsonObject)]
struct CustomLimit {
    #[serde(default = "default_limit")]
    limit: Option<u64>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct PlainOption {
    limit: Option<u64>,
}

#[derive(Debug, PartialEq, JsonObject)]
struct DefaultedRequired {
    #[serde(default)]
    limit: u64,
}

#[derive(Debug, PartialEq, JsonObject)]
struct SkipWithDefault<'a> {
    #[serde(skip_deserializing, default = "skipped_label")]
    label: String,
    method: &'a str,
}

#[derive(Debug, PartialEq, JsonObject)]
struct QuotedKey {
    #[serde(rename = "a\"b")]
    count: u64,
}

#[derive(Debug, PartialEq, JsonObject)]
struct CowNote<'a> {
    method: &'a str,
    note: std::borrow::Cow<'a, str>,
}

fn assert_same_limit<'a, T>(input: &'a str, expected: &T)
where
    T: JsonObject<'a> + PartialEq + std::fmt::Debug,
{
    let recognized = T::recognize_str(input);
    let decoded = T::decode_str(input).expect(input);
    let from_str = T::from_json_str(input).expect(input);
    let from_slice = T::from_json_slice(input.as_bytes()).expect(input);
    let forced = T::decode_slice(input.as_bytes()).expect(input);
    assert_eq!(&decoded, expected, "decode_str {input}");
    assert_eq!(&from_str, expected, "from_json_str {input}");
    assert_eq!(&from_slice, expected, "from_json_slice {input}");
    assert_eq!(&forced, expected, "decode_slice {input}");
    if let Some(recognized) = recognized {
        assert_eq!(&recognized, expected, "recognize_str {input}");
        assert!(
            serde_json::from_str::<serde_json::Value>(input).is_ok(),
            "successful recognizer must accept valid JSON: {input}"
        );
    }
}

#[test]
fn optional_missing_null_and_value_share_one_field_model() {
    let missing_compact = CustomLimit { limit: Some(20) };
    for input in ["{}", "{ }"] {
        assert_same_limit::<CustomLimit>(input, &missing_compact);
    }
    assert_eq!(CustomLimit::recognize_str("{}").unwrap().limit, Some(20));
    assert_eq!(CustomLimit::recognize_str("{ }").unwrap().limit, Some(20));
    assert_eq!(
        CustomLimit::decode_str("{ }").unwrap().limit,
        Some(20),
        "whitespace must not drop a custom default"
    );

    for input in [r#"{"limit":null}"#, r#"{ "limit" : null }"#] {
        assert_same_limit::<CustomLimit>(input, &CustomLimit { limit: None });
    }
    for input in [r#"{"limit":7}"#, r#"{ "limit" : 7 }"#] {
        assert_same_limit::<CustomLimit>(input, &CustomLimit { limit: Some(7) });
    }

    assert_eq!(PlainOption::from_json_str("{}").unwrap().limit, None);
    assert_eq!(
        PlainOption::from_json_str(r#"{"limit":null}"#)
            .unwrap()
            .limit,
        None
    );
    assert_eq!(
        PlainOption::from_json_str(r#"{"limit":7}"#).unwrap().limit,
        Some(7)
    );
    assert_eq!(
        PlainOption::recognize_str(r#"{"limit":7}"#).unwrap().limit,
        Some(7)
    );

    assert_eq!(DefaultedRequired::from_json_str("{}").unwrap().limit, 0);
    assert!(DefaultedRequired::from_json_str(r#"{"limit":null}"#).is_err());
    assert_eq!(
        DefaultedRequired::from_json_str(r#"{"limit":7}"#)
            .unwrap()
            .limit,
        7
    );
}

#[test]
fn skip_deserializing_uses_the_same_custom_default_on_both_paths() {
    let expected = SkipWithDefault {
        label: "from-default".to_owned(),
        method: "ping",
    };
    for input in [r#"{"method":"ping"}"#, r#"{ "method" : "ping" }"#] {
        let decoded = SkipWithDefault::from_json_str(input).unwrap();
        assert_eq!(decoded, expected);
        assert_eq!(SkipWithDefault::decode_str(input).unwrap(), expected);
    }
    assert_eq!(
        SkipWithDefault::recognize_str(r#"{"method":"ping"}"#).unwrap(),
        expected
    );
}

#[test]
fn json_encoded_field_names_are_used_by_recognizer_and_encoder() {
    let record = QuotedKey { count: 7 };
    let encoded = record.encode_string().unwrap();
    assert_eq!(encoded, r#"{"a\"b":7}"#);
    assert_eq!(QuotedKey::recognize_str(&encoded).unwrap(), record);
    assert_eq!(QuotedKey::from_json_str(&encoded).unwrap(), record);
    assert!(QuotedKey::recognize_str(r#"{"a"b":7}"#).is_none());
    assert!(QuotedKey::from_json_str(r#"{"a"b":7}"#).is_err());
}

#[test]
fn cow_plain_strings_hit_the_exact_layout() {
    let input = r#"{"method":"ping","note":"ok"}"#;
    let value = CowNote::recognize_str(input).unwrap();
    assert_eq!(value.method, "ping");
    assert!(matches!(value.note, std::borrow::Cow::Borrowed("ok")));
    assert_eq!(CowNote::from_json_str(input).unwrap(), value);
    assert!(CowNote::recognize_str(r#"{"method":"ping","note":"o\u006b"}"#).is_none());
    assert_eq!(
        CowNote::from_json_str(r#"{"method":"ping","note":"o\u006b"}"#)
            .unwrap()
            .note
            .as_ref(),
        "ok"
    );
}

#[test]
fn recognizer_rejects_invalid_skipped_strings() {
    let invalid_escape = r#"{"method":"ping","extra":"\q"}"#;
    assert!(Ping::recognize_str(invalid_escape).is_none());
    assert!(Ping::decode_str(invalid_escape).is_err());
    assert!(Ping::from_json_str(invalid_escape).is_err());

    let lone_surrogate = r#"{"method":"ping","extra":{"k":"\uD800"}}"#;
    assert!(Ping::recognize_str(lone_surrogate).is_none());
    assert!(Ping::from_json_str(lone_surrogate).is_err());

    let valid_escape = r#"{"method":"ping","extra":"a\nb"}"#;
    assert_eq!(Ping::recognize_str(valid_escape).unwrap().method, "ping");
    assert_eq!(Ping::from_json_str(valid_escape).unwrap().method, "ping");

    let invalid_utf8 = b"{\"method\":\"ping\",\"extra\":\"\xff\"}";
    assert!(Ping::recognize_slice(invalid_utf8).is_none());
    assert!(Ping::decode_slice(invalid_utf8).is_err());
    assert!(Ping::from_json_slice(invalid_utf8).is_err());
}

#[test]
fn encode_writes_optional_none_as_null() {
    let encoded = CustomLimit { limit: None }.encode_string().unwrap();
    assert_eq!(encoded, r#"{"limit":null}"#);
    assert_eq!(
        CustomLimit::from_json_str(&encoded).unwrap(),
        CustomLimit { limit: None }
    );
    assert_eq!(
        Ping {
            method: "ping",
            id: None
        }
        .encode_string()
        .unwrap(),
        r#"{"method":"ping","id":null}"#
    );
}

#[test]
fn raw_identifier_uses_the_unraw_wire_name() {
    let value = Content::from_json_str(r#"{"type":"text"}"#).unwrap();
    assert_eq!(value.r#type, "text");
    assert!(Content::recognize_str(r#"{"type":"text"}"#).is_some());
    assert!(Content::recognize_str(r#"{"r#type":"text"}"#).is_none());
    assert_eq!(value.encode_string().unwrap(), r#"{"type":"text"}"#);
}

#[test]
fn nested_recognizers_do_not_retry_compact_on_every_level() {
    LEAF_HITS.store(0, std::sync::atomic::Ordering::Relaxed);
    let input = r#"{"a":{"a":{"a":{"a":{ }}}}}"#;
    let value = Nest4::from_json_str(input).unwrap();
    assert_eq!(
        value,
        Nest4 {
            a: Nest3 {
                a: Nest2 {
                    a: Nest1 { a: Leaf }
                }
            }
        }
    );
    let hits = LEAF_HITS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(
        hits <= 2,
        "leaf recognizer should run once per root attempt, got {hits}"
    );
}

#[derive(Debug, PartialEq, JsonObject)]
struct Content<'a> {
    r#type: &'a str,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Nest4 {
    a: Nest3,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Nest3 {
    a: Nest2,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Nest2 {
    a: Nest1,
}

#[derive(Debug, PartialEq, JsonObject)]
struct Nest1 {
    a: Leaf,
}

#[derive(Debug, PartialEq)]
struct Leaf;

static LEAF_HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

impl<'de> JsonObject<'de> for Leaf {
    fn decode_object(object: &mut blazingly_json::Object<'_, 'de>) -> blazingly_json::Result<Self> {
        while let Some(field) = object.next_field()? {
            field.skip()?;
        }
        Ok(Self)
    }

    fn recognize_value_str(scanner: &mut blazingly_json::CanonicalScanner<'de>) -> Option<Self> {
        LEAF_HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if scanner.is_spaced() {
            scanner.skip_ws();
        }
        scanner.literal("{")?;
        scanner.enter()?;
        if scanner.is_spaced() {
            scanner.skip_ws();
        }
        scanner.literal("}")?;
        scanner.leave();
        Some(Self)
    }

    fn recognize_value_slice(
        scanner: &mut blazingly_json::CanonicalBytesScanner<'de>,
    ) -> Option<Self> {
        if scanner.is_spaced() {
            scanner.skip_ws();
        }
        scanner.literal("{")?;
        scanner.enter()?;
        if scanner.is_spaced() {
            scanner.skip_ws();
        }
        scanner.literal("}")?;
        scanner.leave();
        Some(Self)
    }

    fn encode_to(&self, writer: &mut Vec<u8>) -> blazingly_json::Result<()> {
        writer.extend_from_slice(b"{}");
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Error categories and positions on the derive paths, checked against serde_json.
// ---------------------------------------------------------------------------

#[derive(Debug, JsonObject, serde::Deserialize)]
struct Inner {
    #[allow(dead_code)]
    x: u64,
}

#[derive(Debug, JsonObject, serde::Deserialize)]
struct Mixed {
    #[allow(dead_code)]
    count: u64,
    #[allow(dead_code)]
    delta: i64,
    #[allow(dead_code)]
    name: String,
    #[allow(dead_code)]
    inner: Inner,
    #[allow(dead_code)]
    tags: Vec<String>,
}

#[derive(Debug, JsonObject, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Tight {
    #[allow(dead_code)]
    count: u64,
}

fn serde_category(error: &serde_json::Error) -> ErrorCategory {
    match error.classify() {
        serde_json::error::Category::Syntax => ErrorCategory::Syntax,
        serde_json::error::Category::Data => ErrorCategory::Data,
        serde_json::error::Category::Eof => ErrorCategory::Eof,
        serde_json::error::Category::Io => ErrorCategory::Io,
    }
}

// Every JsonObject entry point must agree with serde_json on the category.
fn assert_derive_category<T>(input: &str)
where
    T: for<'de> JsonObject<'de> + for<'de> serde::Deserialize<'de> + std::fmt::Debug,
{
    let expected = serde_category(&serde_json::from_str::<T>(input).unwrap_err());
    let results = [
        ("from_json_str", T::from_json_str(input)),
        ("from_json_slice", T::from_json_slice(input.as_bytes())),
        ("decode_str", T::decode_str(input)),
        ("decode_slice", T::decode_slice(input.as_bytes())),
    ];
    for (entry, result) in results {
        let error = result.unwrap_err();
        assert_eq!(error.category(), expected, "{entry} <- {input}: {error}");
    }
}

fn mixed_with(field: &str, value: &str) -> String {
    let mut fields = [
        ("count", "1"),
        ("delta", "-1"),
        ("name", "\"n\""),
        ("inner", "{\"x\":1}"),
        ("tags", "[\"t\"]"),
    ];
    for (name, current) in &mut fields {
        if *name == field {
            *current = value;
        }
    }
    let body: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("\"{name}\":{value}"))
        .collect();
    format!("{{{}}}", body.join(","))
}

#[test]
fn derive_wrong_type_is_data_like_serde_json() {
    assert!(serde_json::from_str::<Mixed>(&mixed_with("count", "1")).is_ok());
    assert!(Mixed::from_json_str(&mixed_with("count", "1")).is_ok());

    let cases: &[(&str, &[&str])] = &[
        (
            "count",
            &[
                "\"x\"",
                "true",
                "-1",
                "1.5",
                "1e2",
                "[]",
                "{}",
                "null",
                "18446744073709551616",
            ],
        ),
        (
            "delta",
            &[
                "\"x\"",
                "true",
                "1.5",
                "1e2",
                "[]",
                "{}",
                "null",
                "9223372036854775808",
            ],
        ),
        ("name", &["1", "-1", "1.5", "true", "[]", "{}", "null"]),
        (
            "inner",
            &["1", "\"x\"", "true", "[]", "null", "{\"x\":\"y\"}", "{}"],
        ),
        ("tags", &["1", "\"x\"", "{}", "null", "[1]", "[[]]", "[{}]"]),
    ];
    for (field, values) in cases {
        for value in *values {
            assert_derive_category::<Mixed>(&mixed_with(field, value));
        }
    }
    // The same through the whitespace-tolerant path and with reordered keys.
    assert_derive_category::<Mixed>(
        "{ \"count\" : \"x\" , \"delta\" : 1 , \"name\" : \"\" , \"inner\" : {\"x\":1} , \"tags\" : [] }",
    );
    assert_derive_category::<Mixed>(
        "{\"tags\":[],\"inner\":{\"x\":1},\"name\":\"\",\"delta\":1,\"count\":true}",
    );
    assert_derive_category::<Tight>("1");
    assert_derive_category::<Tight>("[]");
    assert_derive_category::<Tight>("\"x\"");
    assert_derive_category::<Tight>("null");
}

#[test]
fn derive_wrong_type_is_located_at_the_value() {
    let input =
        "{\"count\": 1,\n \"delta\": \"x\", \"name\": \"n\", \"inner\": {\"x\":1}, \"tags\": []}";
    for error in [
        Mixed::from_json_str(input).unwrap_err(),
        Mixed::decode_str(input).unwrap_err(),
        Mixed::from_json_slice(input.as_bytes()).unwrap_err(),
    ] {
        assert_eq!(error.category(), ErrorCategory::Data);
        assert_eq!((error.line(), error.column()), (2, 11), "{error}");
        assert_eq!(error.byte_offset(), Some(23));
    }
    let error = Mixed::from_json_str("1").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.byte_offset(), Some(0));
}

#[test]
fn derive_schema_errors_are_located_like_serde_json() {
    fn same_position<T>(input: &str)
    where
        T: for<'de> JsonObject<'de> + for<'de> serde::Deserialize<'de> + std::fmt::Debug,
    {
        let theirs = serde_json::from_str::<T>(input).unwrap_err();
        for (entry, result) in [
            ("from_json_str", T::from_json_str(input)),
            ("from_json_slice", T::from_json_slice(input.as_bytes())),
            ("decode_str", T::decode_str(input)),
            ("decode_slice", T::decode_slice(input.as_bytes())),
        ] {
            let ours = result.unwrap_err();
            assert_eq!(ours.category(), serde_category(&theirs), "{entry} {input}");
            assert_ne!(ours.line(), 0, "{entry} {input} is unlocated: {ours}");
            assert!(ours.byte_offset().is_some(), "{entry} {input}");
            assert_eq!(
                (ours.line(), ours.column()),
                (theirs.line(), theirs.column()),
                "{entry} {input}\n  ours:   {ours}\n  theirs: {theirs}"
            );
        }
    }

    // Missing field: after the closing brace.
    same_position::<Mixed>("{}");
    same_position::<Mixed>("{\"count\":1,\n \"delta\":1,\n \"name\":\"\"\n}");
    same_position::<Mixed>(
        "{ \"tags\" : [] , \"name\" : \"\" , \"inner\" : {\"x\":1} , \"count\":1 }",
    );
    // Nested missing field.
    same_position::<Mixed>(
        "{\"count\":1,\"delta\":1,\"name\":\"\",\n \"inner\": {\n }, \"tags\": []}",
    );
    // Unknown field with `deny_unknown_fields`: after the name.
    same_position::<Tight>("{\"z\":1}");
    same_position::<Tight>("{ \"z\" : 1 }");
    same_position::<Tight>("{\"count\":1,\n \"zz\"\n  :1}");
    // Duplicate field: after the repeated name.
    same_position::<Mixed>(
        "{\"count\":1,\n \"count\" : 2,\"delta\":1,\"name\":\"\",\"inner\":{\"x\":1},\"tags\":[]}",
    );
    same_position::<Mixed>(
        "{\"count\":1,\"delta\":1,\"name\":\"\",\"inner\":{\"x\":1},\"tags\":[],\"tags\":[]}",
    );
    same_position::<Tight>("{\"count\":1,\"count\":2}");
}

#[test]
fn derive_value_errors_inside_nested_objects_are_located() {
    // An out-of-range value read through the Serde fallback of a derive field
    // is located after that value, like serde_json.
    #[derive(Debug, JsonObject, serde::Deserialize)]
    struct Small {
        #[allow(dead_code)]
        n: u8,
    }
    let input = "{\n \"n\": 300\n}";
    let theirs = serde_json::from_str::<Small>(input).unwrap_err();
    let ours = Small::from_json_str(input).unwrap_err();
    assert_eq!(ours.category(), ErrorCategory::Data);
    assert_eq!(
        (ours.line(), ours.column()),
        (theirs.line(), theirs.column()),
        "{ours} vs {theirs}"
    );

    // A borrowed-string field given an escaped string fails after the value.
    let error = Ping::from_json_str("{\"method\":\"a\\nb\"}").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.byte_offset(), Some(16));
}

#[test]
fn derive_limits_and_syntax_keep_their_categories() {
    let error = Ping::from_json_str_with("{\"method\":\"ping\"}", Limits::DEFAULT.max_string(2))
        .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    for input in [
        "{\"method\":}",
        "{\"method\":tru}",
        "{\"method\"\"ping\"}",
        "{\"method\":01}",
    ] {
        assert_eq!(
            Ping::from_json_str(input).unwrap_err().category(),
            ErrorCategory::Syntax,
            "{input}"
        );
        assert_eq!(
            Ping::decode_str(input).unwrap_err().category(),
            ErrorCategory::Syntax,
            "{input}"
        );
    }
    assert_eq!(
        Ping::from_json_str("{\"method\":").unwrap_err().category(),
        ErrorCategory::Eof
    );
    assert_eq!(
        Ping::from_json_str("").unwrap_err().category(),
        ErrorCategory::Eof
    );
}

#[test]
fn cursor_typed_readers_report_wrong_types_as_data() {
    // (input, reader): the value starts at byte 5 in every case.
    for (input, reader) in [
        (r#"{"u":"x"}"#, "unsigned"),
        (r#"{"u":-1}"#, "unsigned"),
        (r#"{"u":1.5}"#, "unsigned"),
        (r#"{"u":null}"#, "unsigned"),
        (r#"{"u":true}"#, "signed"),
        (r#"{"u":1.5}"#, "signed"),
        (r#"{"u":1}"#, "boolean"),
        (r#"{"u":[]}"#, "string"),
        (r#"{"u":1}"#, "object"),
        (r#"{"u":"x"}"#, "object"),
    ] {
        let mut cursor = blazingly_json::JsonCursor::from_str(input);
        let error = cursor
            .object(|object| {
                let field = object.next_field()?.expect("field");
                match reader {
                    "unsigned" => field.unsigned().map(drop),
                    "signed" => field.signed().map(drop),
                    "boolean" => field.boolean().map(drop),
                    "string" => field.string().map(drop),
                    _ => field.object(|_| Ok(())),
                }
            })
            .unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data, "{input} {reader}");
        assert_eq!(error.byte_offset(), Some(5), "{input} {reader}");
    }

    // A value that is not an object is Data at the top level of the cursor too.
    let error = blazingly_json::JsonCursor::from_str("  []")
        .object(|_| Ok(()))
        .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.byte_offset(), Some(2));
}
