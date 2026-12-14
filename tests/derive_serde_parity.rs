//! `#[derive(JsonObject)]` against `serde_derive` + `serde_json` on JSON-RPC and
//! MCP shaped structs: the encoder writes the same bytes as `serde_json` for
//! the same struct (a `None` is `null`, `skip_serializing_if` leaves the member
//! out, comma included) and the decoders accept and reject the same inputs.
//!
//! Every struct derives both `JsonObject` and serde's `Serialize` and
//! `Deserialize` from one set of `serde` attributes, so the two crates read
//! the same declaration.
#![cfg(feature = "derive")]

use blazingly_json::{JsonObject, Value};
use proptest::prelude::*;
use serde::{Deserialize, Serialize};

// serde calls a `skip_serializing_if` function with a reference.
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(value: &u64) -> bool {
    *value == 0
}

/// A JSON-RPC id: a number or a string. Not an object, so it goes through
/// serde with `#[blazingly(serde)]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
enum Id {
    Num(u64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct Request {
    jsonrpc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[blazingly(serde)]
    id: Option<Id>,
    method: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    params: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct RpcError {
    code: i64,
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct Response {
    jsonrpc: String,
    // Present as `null` when None: JSON-RPC answers a request it could not
    // parse with `"id": null`.
    #[blazingly(serde)]
    id: Option<Id>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<RpcError>,
}

/// An MCP tool: camelCase, many optional members.
#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tool {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    input_schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_schema: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "_meta")]
    meta: Option<Value>,
}

/// Every kind of predicate: containers, strings, bools, numbers, and a
/// required field in the middle, between skipped ones.
#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct Mixed {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    first: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    list: Vec<u64>,
    always: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    flag: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    count: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    last: Option<i64>,
}

/// Skip predicates on every field: the output can be `{}`.
#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct AllSkippable {
    #[serde(skip_serializing_if = "Option::is_none")]
    a: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    b: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    c: Option<bool>,
}

#[derive(Debug, PartialEq, JsonObject, Serialize)]
struct Borrowed<'a> {
    #[serde(skip_serializing_if = "str::is_empty")]
    name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<&'a str>,
    id: u64,
}

/// A None is `null`, as in serde, when no predicate is set.
#[derive(Debug, Clone, PartialEq, JsonObject, Serialize, Deserialize)]
struct Nulls {
    id: u64,
    note: Option<String>,
    payload: Option<Value>,
    nested: Option<RpcError>,
    list: Option<Vec<u64>>,
}

/// `omit_none` against the same struct spelled with a predicate per field.
#[derive(Debug, Clone, PartialEq, JsonObject)]
#[blazingly(omit_none)]
struct Omit {
    id: u64,
    note: Option<String>,
    payload: Option<Value>,
    nested: Option<RpcError>,
    #[serde(default, skip_serializing_if = "is_zero")]
    zero: u64,
    #[serde(skip_serializing)]
    hidden: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct OmitTwin {
    id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    nested: Option<RpcError>,
    #[serde(default, skip_serializing_if = "is_zero")]
    zero: u64,
    #[serde(skip_serializing)]
    hidden: Option<u64>,
}

fn same_bytes<'de, T>(value: &T) -> String
where
    T: JsonObject<'de> + Serialize,
{
    let expected = serde_json::to_string(value).unwrap();
    assert_eq!(value.encode_string().unwrap(), expected);
    assert_eq!(value.encode_vec().unwrap(), expected.as_bytes());
    // Also the serde path of this crate, which is the same as serde_json's.
    assert_eq!(blazingly_json::to_string(value).unwrap(), expected);
    expected
}

/// Both decoders and the serde path of both crates agree on one input.
fn same_decode<T>(text: &str)
where
    T: for<'a> JsonObject<'a> + for<'a> Deserialize<'a> + PartialEq + std::fmt::Debug,
{
    let serde: Result<T, _> = serde_json::from_str(text);
    let ours: Result<T, _> = T::from_json_str(text);
    let decoder: Result<T, _> = T::decode_str(text);
    let slice: Result<T, _> = T::from_json_slice(text.as_bytes());
    let through_serde: Result<T, _> = blazingly_json::from_str(text);
    if let Ok(expected) = &serde {
        assert_eq!(ours.as_ref().unwrap(), expected, "{text}");
        assert_eq!(decoder.as_ref().unwrap(), expected, "{text}");
        assert_eq!(slice.as_ref().unwrap(), expected, "{text}");
        assert_eq!(through_serde.as_ref().unwrap(), expected, "{text}");
    } else {
        assert!(ours.is_err(), "{text}: {ours:?}");
        assert!(decoder.is_err(), "{text}: {decoder:?}");
        assert!(slice.is_err(), "{text}: {slice:?}");
        assert!(through_serde.is_err(), "{text}: {through_serde:?}");
    }
}

fn value(text: &str) -> Value {
    blazingly_json::from_str(text).unwrap()
}

#[test]
fn json_rpc_requests_match_serde_for_every_combination() {
    let ids = [None, Some(Id::Num(7)), Some(Id::Text("a\"b".to_string()))];
    let params = [
        None,
        Some(value(r#"{"a":[1,2,{"b":null}],"c":"x"}"#)),
        Some(value("null")),
        Some(value("[]")),
    ];
    for id in &ids {
        for params in &params {
            let request = Request {
                jsonrpc: "2.0".to_string(),
                id: id.clone(),
                method: "tools/call".to_string(),
                params: params.clone(),
            };
            let text = same_bytes(&request);
            assert_eq!(text.contains("\"id\""), id.is_some(), "{text}");
            assert_eq!(text.contains("\"params\""), params.is_some(), "{text}");
            same_decode::<Request>(&text);
            assert_eq!(Request::from_json_str(&text).unwrap().id, *id);
        }
    }
}

#[test]
fn a_notification_has_no_id_member_at_all() {
    let notification = Request {
        jsonrpc: "2.0".to_string(),
        id: None,
        method: "notifications/initialized".to_string(),
        params: None,
    };
    assert_eq!(
        notification.encode_string().unwrap(),
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
    );
    same_bytes(&notification);
}

#[test]
fn json_rpc_responses_keep_a_null_id_and_skip_the_unused_result_or_error() {
    let error = RpcError {
        code: -32700,
        message: "Parse error".to_string(),
        data: None,
    };
    let with_data = RpcError {
        data: Some(value(r#"{"line":3}"#)),
        ..error.clone()
    };
    for id in [None, Some(Id::Num(1)), Some(Id::Text("x".to_string()))] {
        for (result, error) in [
            (Some(value(r#"{"tools":[]}"#)), None),
            (None, Some(error.clone())),
            (None, Some(with_data.clone())),
            (None, None),
            (Some(value("1")), Some(error.clone())),
        ] {
            let response = Response {
                jsonrpc: "2.0".to_string(),
                id: id.clone(),
                result,
                error,
            };
            let text = same_bytes(&response);
            same_decode::<Response>(&text);
            // The id is always written, as `null` when it is None.
            assert!(text.contains("\"id\":"), "{text}");
        }
    }
    let parse_error = Response {
        jsonrpc: "2.0".to_string(),
        id: None,
        result: None,
        error: Some(error),
    };
    assert_eq!(
        parse_error.encode_string().unwrap(),
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}"#
    );
}

#[test]
fn mcp_tools_match_serde_for_every_subset_of_the_optional_members() {
    let schema =
        value(r#"{"type":"object","properties":{"q":{"type":"string"}},"required":["q"]}"#);
    for mask in 0_u32..16 {
        let tool = Tool {
            name: "search".to_string(),
            title: (mask & 1 != 0).then(|| "Search \u{1F50D}".to_string()),
            description: (mask & 2 != 0).then(|| "line\nbreak \"quoted\" \u{7f}".to_string()),
            input_schema: schema.clone(),
            output_schema: (mask & 4 != 0).then(|| value(r#"{"type":"object"}"#)),
            meta: (mask & 8 != 0).then(|| value(r#"{"k":1}"#)),
        };
        let text = same_bytes(&tool);
        assert_eq!(text.contains("\"title\""), mask & 1 != 0, "{text}");
        assert_eq!(text.contains("\"outputSchema\""), mask & 4 != 0, "{text}");
        assert_eq!(text.contains("\"_meta\""), mask & 8 != 0, "{text}");
        same_decode::<Tool>(&text);
        assert_eq!(Tool::from_json_str(&text).unwrap(), tool);
    }
}

#[test]
fn every_predicate_kind_and_member_position_matches_serde() {
    for mask in 0_u32..64 {
        let mixed = Mixed {
            first: if mask & 1 != 0 {
                "x".to_string()
            } else {
                String::new()
            },
            list: if mask & 2 != 0 {
                vec![1, 2]
            } else {
                Vec::new()
            },
            always: mask & 4 != 0,
            flag: mask & 8 != 0,
            count: u64::from(mask & 16 != 0) * 5,
            last: (mask & 32 != 0).then_some(-9),
        };
        let text = same_bytes(&mixed);
        // The required member is in every output, wherever the commas fall.
        assert!(text.contains("\"always\":"), "{text}");
        same_decode::<Mixed>(&text);
        assert_eq!(Mixed::from_json_str(&text).unwrap(), mixed, "{text}");
    }
    for mask in 0_u32..8 {
        let all = AllSkippable {
            a: (mask & 1 != 0).then_some(1),
            b: (mask & 2 != 0).then(|| "b".to_string()),
            c: (mask & 4 != 0).then_some(false),
        };
        let text = same_bytes(&all);
        assert_eq!(text == "{}", mask == 0, "{text}");
        same_decode::<AllSkippable>(&text);
        assert_eq!(AllSkippable::from_json_str(&text).unwrap(), all, "{text}");
    }
}

#[test]
fn a_borrowed_str_member_can_be_skipped_when_empty() {
    for (name, note) in [("", None), ("n", None), ("", Some("x")), ("n", Some("y"))] {
        let value = Borrowed { name, note, id: 3 };
        let text = same_bytes(&value);
        assert_eq!(text.contains("\"name\""), !name.is_empty(), "{text}");
    }
}

#[test]
fn a_none_is_null_unless_it_is_skipped() {
    let nulls = Nulls {
        id: 1,
        note: None,
        payload: None,
        nested: None,
        list: None,
    };
    assert_eq!(
        same_bytes(&nulls),
        r#"{"id":1,"note":null,"payload":null,"nested":null,"list":null}"#
    );
    let full = Nulls {
        id: 2,
        note: Some("n".to_string()),
        payload: Some(value("null")),
        nested: Some(RpcError {
            code: 1,
            message: "m".to_string(),
            data: None,
        }),
        list: Some(vec![]),
    };
    // `Some(Value::Null)` is `null` as well, like a None.
    same_bytes(&full);
    same_decode::<Nulls>(&same_bytes(&nulls));
    same_decode::<Nulls>(r#"{"id":1}"#);
    same_decode::<Nulls>(
        r#"{"id":1,"note":"a","payload":{"x":[1]},"nested":{"code":2,"message":"z","data":3},"list":[1,2]}"#,
    );
}

#[test]
fn omit_none_writes_what_a_predicate_per_field_writes() {
    for mask in 0_u32..32 {
        let omit = Omit {
            id: 4,
            note: (mask & 1 != 0).then(|| "n".to_string()),
            payload: (mask & 2 != 0).then(|| value("[1,2]")),
            nested: (mask & 4 != 0).then(|| RpcError {
                code: 3,
                message: "m".to_string(),
                data: (mask & 8 != 0).then(|| value("{}")),
            }),
            zero: u64::from(mask & 16 != 0),
            hidden: Some(9),
        };
        let twin = OmitTwin {
            id: omit.id,
            note: omit.note.clone(),
            payload: omit.payload.clone(),
            nested: omit.nested.clone(),
            zero: omit.zero,
            hidden: omit.hidden,
        };
        let expected = serde_json::to_string(&twin).unwrap();
        assert_eq!(omit.encode_string().unwrap(), expected);
        assert!(!expected.contains("hidden"), "{expected}");
        // What it writes, it reads back.
        let back = Omit::from_json_str(&expected).unwrap();
        assert_eq!(back.id, 4);
        assert_eq!(back.note, omit.note);
        assert_eq!(back.nested, omit.nested);
    }
}

#[test]
fn the_decoders_agree_with_serde_on_null_absent_and_malformed_members() {
    for text in [
        r#"{"jsonrpc":"2.0","method":"m"}"#,
        r#"{"jsonrpc":"2.0","method":"m","id":null}"#,
        r#"{"jsonrpc":"2.0","method":"m","id":5,"params":null}"#,
        r#"{"jsonrpc":"2.0","method":"m","params":{"a":1},"id":"s"}"#,
        r#"{ "method" : "m" , "jsonrpc" : "2.0" , "extra" : [1,{"x":2}] }"#,
        r#"{"jsonrpc":"2.0","method":"m","id":1.5}"#,
        r#"{"jsonrpc":"2.0","method":"m","id":true}"#,
        r#"{"jsonrpc":"2.0","method":"m","id":1,"id":2}"#,
        r#"{"jsonrpc":"2.0"}"#,
        r#"{"jsonrpc":"2.0","method":null}"#,
        r#"{"jsonrpc":"2.0","method":"m","params":}"#,
        "[]",
        "",
        r#"{"jsonrpc":"2.0","method":"m"} x"#,
    ] {
        same_decode::<Request>(text);
    }
    for text in [
        r#"{"jsonrpc":"2.0","id":null,"error":{"code":-1,"message":"m"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"result":{}}"#,
        r#"{"jsonrpc":"2.0","result":{}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":"x","message":"m"}}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":null}"#,
        r#"{"jsonrpc":"2.0","id":1,"error":{"code":1,"message":"m","data":null}}"#,
    ] {
        same_decode::<Response>(text);
    }
}

fn strings() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>(),
        "[ -~]{0,12}",
        Just("\u{0}\u{1f}\"\\/\u{7f}\u{2028}\u{1F600}".to_string()),
    ]
}

fn values() -> impl Strategy<Value = Value> {
    prop_oneof![
        Just(value("null")),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        strings().prop_map(Value::from),
        proptest::collection::vec(any::<u32>().prop_map(Value::from), 0..4).prop_map(Value::from),
    ]
}

fn ids() -> impl Strategy<Value = Option<Id>> {
    prop_oneof![
        Just(None),
        any::<u64>().prop_map(|n| Some(Id::Num(n))),
        strings().prop_map(|s| Some(Id::Text(s))),
    ]
}

proptest! {
    #[test]
    fn random_requests_and_responses_match_serde(
        id in ids(),
        method in strings(),
        params in proptest::option::of(values()),
        result in proptest::option::of(values()),
        code in any::<i64>(),
        message in strings(),
        data in proptest::option::of(values()),
        with_error in any::<bool>(),
    ) {
        let request = Request { jsonrpc: "2.0".to_string(), id: id.clone(), method, params };
        let text = same_bytes(&request);
        same_decode::<Request>(&text);
        let error = with_error.then_some(RpcError { code, message, data });
        let response = Response { jsonrpc: "2.0".to_string(), id, result, error };
        let text = same_bytes(&response);
        same_decode::<Response>(&text);
    }

    #[test]
    fn random_mixed_structs_match_serde(
        first in strings(),
        list in proptest::collection::vec(any::<u64>(), 0..4),
        always in any::<bool>(),
        flag in any::<bool>(),
        count in prop_oneof![Just(0_u64), any::<u64>()],
        last in proptest::option::of(any::<i64>()),
    ) {
        let mixed = Mixed { first, list, always, flag, count, last };
        let text = same_bytes(&mixed);
        same_decode::<Mixed>(&text);
    }
}
