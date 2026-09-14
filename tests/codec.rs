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
    assert!(Ping::recognize_str(r#"{"method":"ping","id":7}"#).is_none());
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
    assert!(ToolCall::recognize_str(spaced).is_none());
    assert_eq!(ToolCall::from_json_str(spaced).unwrap(), decoded);

    let reordered = r#"{"params":{"limit":20,"include_source":true,"query":"entry points"},"method":"tools/call"}"#;
    assert!(ToolCall::recognize_str(reordered).is_none());
    assert_eq!(ToolCall::from_json_str(reordered).unwrap(), decoded);

    let near_miss = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true,"extra":1}}"#;
    assert!(ToolCall::recognize_str(near_miss).is_none());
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
    assert!(Strict::from_json_str(r#"{"protocolVersion":"1","extra":true}"#).is_err());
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
}
