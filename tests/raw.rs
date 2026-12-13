use blazingly_json::{from_str, to_string, RawJson};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Debug, Deserialize)]
struct Envelope<'a> {
    jsonrpc: &'a str,
    #[serde(borrow)]
    id: RawJson<'a>,
    method: &'a str,
    #[serde(borrow)]
    params: RawJson<'a>,
}

#[derive(Deserialize)]
struct Wrapper<'a> {
    #[serde(borrow)]
    id: RawJson<'a>,
}

#[derive(Debug, Deserialize, PartialEq)]
struct Params<'a> {
    name: &'a str,
    limit: u64,
}

#[test]
fn borrows_exact_raw_values_and_defers_typed_work() {
    let input = r#"{"jsonrpc":"2.0","id":"req-7","method":"tools/call","ignored":[1,{"x":"y"}],"params": { "name":"query_graph", "limit":20 }}"#;
    let request: Envelope<'_> = from_str(input).unwrap();

    assert_eq!(request.jsonrpc, "2.0");
    assert_eq!(request.id.get(), r#""req-7""#);
    assert_eq!(request.method, "tools/call");
    assert_eq!(
        request.params.get(),
        r#"{ "name":"query_graph", "limit":20 }"#
    );
    assert_eq!(
        request.params.deserialize::<Params<'_>>().unwrap(),
        Params {
            name: "query_graph",
            limit: 20
        }
    );
}

#[test]
fn raw_capture_validates_nested_json_without_allocating_a_dom() {
    for malformed in [
        r#"{"value":[1,]}"#,
        r#"{"value":{"key":}}"#,
        r#"{"value":"\uD800"}"#,
        r#"{"value":"line
break"}"#,
    ] {
        assert!(
            from_str::<RawJson<'_>>(malformed).is_err(),
            "{malformed:?} must be rejected"
        );
    }
}

#[test]
fn raw_capture_matches_serde_json_for_supported_values() {
    for fixture in [
        "null",
        "true",
        "-9223372036854775808",
        r#""escaped\ntext \u2764""#,
        r#"[1,2,{"nested":[false,null]}]"#,
        r#"{"query":"entry points","limit":20,"include_source":true}"#,
    ] {
        let ours = from_str::<RawJson<'_>>(fixture).unwrap();
        let reference = serde_json::from_str::<&RawValue>(fixture).unwrap();
        assert_eq!(ours.get(), reference.get(), "fixture: {fixture}");
    }
}

/// `RawJson` was built from any borrowed string a deserializer handed it, so
/// a deserializer that forwards `deserialize_newtype_struct` to
/// `deserialize_any` (serde's own `BorrowedStrDeserializer`, for one) could
/// make one from text that was never validated, and `as_raw_value` and
/// `Serialize` then wrote that text out verbatim. It now takes only the
/// private marker map this crate's deserializer answers with, as `RawValue`
/// does.
#[test]
fn raw_json_cannot_be_forged_from_an_unvalidated_string() {
    use serde::de::value::{BorrowedStrDeserializer, StrDeserializer, StringDeserializer};

    for forged in [r#"{"a":"#, r#"1}],"admin":true,"x":["#, "", "not json"] {
        let borrowed = <RawJson<'_> as Deserialize>::deserialize(BorrowedStrDeserializer::<
            blazingly_json::Error,
        >::new(forged));
        assert!(borrowed.is_err(), "{forged:?} became {borrowed:?}");
        let error = borrowed.unwrap_err().to_string();
        assert!(error.contains("a borrowed raw JSON value"), "{error}");
        assert!(<RawJson<'_> as Deserialize>::deserialize(
            StrDeserializer::<blazingly_json::Error>::new(forged)
        )
        .is_err());
        assert!(
            <RawJson<'_> as Deserialize>::deserialize(
                StringDeserializer::<blazingly_json::Error>::new(forged.to_owned())
            )
            .is_err()
        );
        // Nor through serde_json, whose deserializer does not know the token.
        let quoted = serde_json::to_string(forged).unwrap();
        assert!(serde_json::from_str::<RawJson<'_>>(&quoted).is_err());
    }

    // Every path that validates still captures.
    let input = r#"{"id":[1,{"a":"b"}]}"#;
    assert_eq!(
        from_str::<Wrapper<'_>>(input).unwrap().id.get(),
        r#"[1,{"a":"b"}]"#
    );
    assert_eq!(
        blazingly_json::from_slice::<RawJson<'_>>(input.as_bytes())
            .unwrap()
            .get(),
        input
    );
    let raw: &blazingly_json::RawValue = from_str(input).unwrap();
    let through_raw_value: RawJson<'_> = Deserialize::deserialize(raw).unwrap();
    assert_eq!(through_raw_value.get(), input);
    let items: Vec<RawJson<'_>> = blazingly_json::Deserializer::from_str("[1] {\"a\":2}")
        .into_iter::<RawJson<'_>>()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        items.iter().map(|raw| raw.get()).collect::<Vec<_>>(),
        ["[1]", "{\"a\":2}"]
    );
}

#[test]
fn raw_json_serializes_verbatim_and_converts_to_raw_value() {
    let raw = from_str::<RawJson<'_>>(r#"{"a":1}"#).unwrap();
    assert_eq!(raw.as_raw_value().as_raw_json().get(), raw.get());
    assert_eq!(to_string(&raw).unwrap(), r#"{"a":1}"#);
}
