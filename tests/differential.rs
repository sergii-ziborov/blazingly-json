use blazingly_json::{
    from_slice, from_str, from_value, json, to_string, to_string_pretty, to_value, to_vec,
    to_vec_pretty, Map, Value,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct ToolCall {
    jsonrpc: String,
    id: RequestId,
    method: String,
    params: ToolParams,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
enum RequestId {
    Number(u64),
    String(String),
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct ToolParams {
    name: String,
    arguments: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
enum Event {
    Ready,
    Progress { current: u64, total: u64 },
    Failed(String),
}

const VALID_FIXTURES: &[&str] = &[
    "null",
    "true",
    "false",
    "0",
    "-0",
    "18446744073709551615",
    "-9223372036854775808",
    "1.25e-3",
    r#""""#,
    r#""plain ASCII""#,
    r#""escaped\nline\t\u20ac""#,
    r#""surrogate \ud83d\ude80""#,
    "[]",
    "{}",
    r#"{"jsonrpc":"2.0","id":1,"method":"ping","params":{}}"#,
    r#"{"a":[null,true,false,1,-2,3.5,"x"],"b":{"c":"d"}}"#,
];

const INVALID_FIXTURES: &[&str] = &[
    "",
    "nul",
    "True",
    "01",
    "-",
    "1.",
    "1e",
    "1e+",
    "[1,]",
    r#"{"a":1,}"#,
    r#"{"a" 1}"#,
    r#""unterminated"#,
    "\"control\ncharacter\"",
    r#""\x""#,
    r#""\ud800""#,
    r#""\udc00""#,
    "null true",
];

#[test]
fn valid_value_corpus_matches_serde_json() {
    for fixture in VALID_FIXTURES {
        let ours: Value = from_str(fixture).unwrap_or_else(|error| {
            panic!("blazingly-json rejected {fixture:?}: {error}");
        });
        let reference: serde_json::Value = serde_json::from_str(fixture).unwrap();

        let ours_as_reference: serde_json::Value =
            serde_json::from_str(&to_string(&ours).unwrap()).unwrap();
        assert_eq!(ours_as_reference, reference, "fixture: {fixture}");

        let reference_as_ours: Value =
            from_str(&serde_json::to_string(&reference).unwrap()).unwrap();
        if cfg!(feature = "arbitrary_precision") && ours.is_f64() {
            // A float keeps its text and text numbers compare as text, so
            // compare the values: serde_json writes `-0` as `-0.0`.
            assert_eq!(
                reference_as_ours.as_f64().map(f64::to_bits),
                ours.as_f64().map(f64::to_bits),
                "fixture: {fixture}"
            );
        } else {
            assert_eq!(reference_as_ours, ours, "fixture: {fixture}");
        }
    }
}

#[test]
fn invalid_value_corpus_is_rejected_by_both_engines() {
    for fixture in INVALID_FIXTURES {
        assert!(
            from_str::<Value>(fixture).is_err(),
            "blazingly-json accepted {fixture:?}"
        );
        assert!(
            serde_json::from_str::<serde_json::Value>(fixture).is_err(),
            "serde_json accepted {fixture:?}"
        );
    }
}

#[test]
fn typed_float_parser_preserves_json_syntax_rules() {
    for fixture in ["01", "-01", "1.", "1e", "1e+", "+1", "NaN", "Infinity"] {
        assert!(
            from_str::<f64>(fixture).is_err(),
            "blazingly-json accepted typed float {fixture:?}"
        );
        assert!(
            serde_json::from_str::<f64>(fixture).is_err(),
            "serde_json accepted typed float {fixture:?}"
        );
    }
}

#[test]
fn fixed_size_float_array_consumes_its_closing_delimiter() {
    #[derive(Debug, Deserialize)]
    struct Point {
        coordinates: [f32; 4],
    }

    let expected_bits = [1.0_f32, 2.0, 3.0, 4.0].map(f32::to_bits);
    assert_eq!(
        from_str::<[f32; 4]>("[1,2,3,4]").unwrap().map(f32::to_bits),
        expected_bits
    );
    assert_eq!(
        from_slice::<[f32; 4]>(b" \n[1, 2, 3, 4]\t")
            .unwrap()
            .map(f32::to_bits),
        expected_bits
    );

    assert_eq!(
        from_str::<Point>(r#"{"coordinates":[1,2,3,4]}"#)
            .unwrap()
            .coordinates
            .map(f32::to_bits),
        expected_bits
    );

    for invalid in ["[1,2,3]", "[1,2,3,4,5]", "[1,2,3,4,]"] {
        assert!(from_str::<[f32; 4]>(invalid).is_err(), "input: {invalid}");
        assert!(
            serde_json::from_str::<[f32; 4]>(invalid).is_err(),
            "serde_json input: {invalid}"
        );
    }
}

#[test]
fn typed_integer_boundaries_match_serde_json() {
    for fixture in ["-9223372036854775808", "-1", "0", "9223372036854775807"] {
        assert_eq!(
            from_str::<i64>(fixture).unwrap(),
            serde_json::from_str::<i64>(fixture).unwrap()
        );
    }
    for fixture in ["0", "1", "18446744073709551615"] {
        assert_eq!(
            from_str::<u64>(fixture).unwrap(),
            serde_json::from_str::<u64>(fixture).unwrap()
        );
    }
    for fixture in ["-9223372036854775809", "9223372036854775808", "1.0", "1e1"] {
        assert!(from_str::<i64>(fixture).is_err());
        assert!(serde_json::from_str::<i64>(fixture).is_err());
    }
    for fixture in ["-1", "18446744073709551616", "1.0", "1e1"] {
        assert!(from_str::<u64>(fixture).is_err());
        assert!(serde_json::from_str::<u64>(fixture).is_err());
    }

    for value in [i128::MIN, -1, 0, i128::MAX] {
        assert_eq!(
            to_string(&value).unwrap(),
            serde_json::to_string(&value).unwrap()
        );
    }
    for value in [0, 1, u128::MAX] {
        assert_eq!(
            to_string(&value).unwrap(),
            serde_json::to_string(&value).unwrap()
        );
    }
}

#[test]
fn typed_mcp_round_trip_matches_reference_bytes_semantically() {
    let fixture = br#"{"jsonrpc":"2.0","id":"req-7","method":"tools/call","params":{"name":"query_graph","arguments":{"query":"entry points","limit":"20"}}}"#;
    let ours: ToolCall = from_slice(fixture).unwrap();
    let reference: ToolCall = serde_json::from_slice(fixture).unwrap();
    assert_eq!(ours, reference);

    let ours_json: serde_json::Value = serde_json::from_slice(&to_vec(&ours).unwrap()).unwrap();
    let reference_json = serde_json::to_value(&reference).unwrap();
    assert_eq!(ours_json, reference_json);
}

#[test]
fn borrowed_strings_stay_borrowed_when_unescaped() {
    #[derive(Deserialize)]
    struct Borrowed<'a> {
        name: &'a str,
    }

    let input = r#"{"name":"query_graph"}"#;
    let decoded: Borrowed<'_> = from_str(input).unwrap();
    assert_eq!(decoded.name, "query_graph");
    let start = input.as_ptr() as usize;
    let end = start + input.len();
    let pointer = decoded.name.as_ptr() as usize;
    assert!((start..end).contains(&pointer));
}

#[test]
fn value_mutation_pointer_and_index_surface_matches_consumers() {
    let mut value = json!({
        "result": {
            "items": [{"id": 1}, {"id": 2}],
            "ok": true
        }
    });
    assert_eq!(value.pointer("/result/items/1/id"), Some(&json!(2)));
    value["result"]["items"][0]["id"] = json!(9);
    assert_eq!(value["result"]["items"][0]["id"], 9);
    assert!(value["missing"].is_null());
    assert_eq!(
        value.pointer("/result/ok").and_then(Value::as_bool),
        Some(true)
    );
}

#[test]
fn direct_value_bridge_supports_structs_and_enums() {
    let event = Event::Progress {
        current: 3,
        total: 10,
    };
    let value = to_value(&event).unwrap();
    let decoded: Event = from_value(value.clone()).unwrap();
    assert_eq!(decoded, event);

    let reference = serde_json::to_value(&event).unwrap();
    let converted: serde_json::Value = serde_json::from_str(&to_string(&value).unwrap()).unwrap();
    assert_eq!(converted, reference);
}

#[test]
fn duplicate_object_keys_use_last_value() {
    let value: Value = from_str(r#"{"key":1,"key":2}"#).unwrap();
    assert_eq!(value["key"], 2);
}

#[test]
fn syntax_errors_report_a_location() {
    let error = from_str::<Value>("{\n  \"key\": ]").unwrap_err();
    assert_eq!(error.line(), 2);
    assert!(error.column() > 0);
}

#[test]
fn numeric_representation_matches_the_supported_serde_json_domain() {
    let constructed = json!(1_i64);
    let parsed: Value = from_str("1").unwrap();
    assert_eq!(constructed, parsed);
    assert!(parsed.is_i64());
    assert!(parsed.is_u64());
    assert!(!parsed.is_f64());

    let large_integer: Value = from_str("9007199254740993").unwrap();
    let rounded_float: Value = from_str("9007199254740992.0").unwrap();
    assert_ne!(large_integer, rounded_float);

    let negative_zero: Value = from_str("-0").unwrap();
    assert!(negative_zero.is_f64());
    // With arbitrary_precision the number keeps its text.
    let expected = if cfg!(feature = "arbitrary_precision") {
        "-0"
    } else {
        "-0.0"
    };
    assert_eq!(to_string(&negative_zero).unwrap(), expected);
}

#[test]
fn pretty_output_matches_serde_json_for_consumer_shapes() {
    let value = json!({
        "jsonrpc": "2.0",
        "result": {
            "items": [1, 2],
            "ok": true
        }
    });
    let ours = to_string_pretty(&value).unwrap();
    let reference_value: serde_json::Value =
        serde_json::from_str(&to_string(&value).unwrap()).unwrap();
    let reference = serde_json::to_string_pretty(&reference_value).unwrap();
    assert_eq!(ours, reference);
}

#[test]
fn non_finite_float_serialization_matches_serde_json() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            to_string(&value).unwrap(),
            serde_json::to_string(&value).unwrap()
        );
    }
}

#[test]
fn invalid_utf8_is_rejected_without_panicking() {
    let invalid = b"{\"value\":\"\xff\"}";
    assert!(from_slice::<Value>(invalid).is_err());
    assert!(serde_json::from_slice::<serde_json::Value>(invalid).is_err());
}

#[test]
fn difficult_float_round_trips_to_the_same_bits() {
    let reference = 1.018_054_596_033_137_3e179_f64;
    let encoded = serde_json::to_string(&reference).unwrap();
    let ours: Value = from_str(&encoded).unwrap();
    let decoded = ours.as_f64().unwrap();
    assert_eq!(
        decoded.to_bits(),
        reference.to_bits(),
        "input={encoded}, reencoded={}",
        to_string(&ours).unwrap()
    );
    let reencoded = to_string(&ours).unwrap();
    let final_value: Value = from_str(&reencoded).unwrap();
    assert_eq!(
        final_value.as_f64().unwrap().to_bits(),
        reference.to_bits(),
        "input={encoded}, reencoded={reencoded}"
    );
}

#[test]
fn dynamic_macro_keys_and_map_entry_match_blazingly_usage() {
    let media_type = "application/json";
    let mut value = json!({
        (media_type): {
            "schema": {"type": "object"}
        }
    });
    value
        .as_object_mut()
        .unwrap()
        .entry("x-blazingly-validators")
        .or_insert_with(|| Value::Array(Vec::new()));

    assert!(value[media_type]["schema"].is_object());
    assert!(value["x-blazingly-validators"].is_array());

    let mut standalone = Map::new();
    standalone.entry("literal-key").or_insert(Value::Null);
    assert!(standalone.contains_key("literal-key"));
}

#[test]
fn pretty_vec_and_string_are_identical() {
    let value = json!({"items": [1, 2, 3]});
    assert_eq!(
        to_vec_pretty(&value).unwrap(),
        to_string_pretty(&value).unwrap().into_bytes()
    );
}

#[test]
fn every_output_sink_writes_serde_json_bytes_for_every_escape() {
    // `to_string` writes `str` pieces into a `String`, `to_vec` into a
    // `Vec<u8>`, `to_writer` through `io::Write`: all must agree with each
    // other and with serde_json, including every byte below 0x80.
    let mut strings: Vec<String> = (0_u8..0x80)
        .map(|byte| char::from(byte).to_string())
        .collect();
    strings.push((0_u8..0x80).map(char::from).collect());
    strings.push("caf\u{e9} \u{65e5}\u{672c} \u{1f600} \"q\" \\ \n\t\r\u{8}\u{c}\u{1f}".to_owned());
    strings.push("x".repeat(40) + "\"" + &"y".repeat(9));
    let mut map = BTreeMap::new();
    for (index, text) in strings.iter().enumerate() {
        map.insert(format!("k{index}\u{1}\""), text.clone());
    }
    let reference = serde_json::to_string(&(&strings, &map)).unwrap();
    let as_string = to_string(&(&strings, &map)).unwrap();
    assert_eq!(as_string, reference);
    assert_eq!(to_vec(&(&strings, &map)).unwrap(), reference.as_bytes());
    let mut written = Vec::new();
    blazingly_json::to_writer(&mut written, &(&strings, &map)).unwrap();
    assert_eq!(written, reference.as_bytes());
    let pretty_reference = serde_json::to_string_pretty(&(&strings, &map)).unwrap();
    assert_eq!(
        to_string_pretty(&(&strings, &map)).unwrap(),
        pretty_reference
    );
    assert_eq!(
        to_vec_pretty(&(&strings, &map)).unwrap(),
        pretty_reference.as_bytes()
    );
}

#[test]
fn struct_field_names_that_need_escaping_are_escaped() {
    #[derive(Serialize)]
    struct Renamed {
        plain: u8,
        #[serde(rename = "quote\"and\\slash\n")]
        odd: u8,
        last: u8,
    }
    let value = Renamed {
        plain: 1,
        odd: 2,
        last: 3,
    };
    let reference = serde_json::to_string(&value).unwrap();
    assert_eq!(to_string(&value).unwrap(), reference);
    assert_eq!(to_vec(&value).unwrap(), reference.as_bytes());
    assert_eq!(
        to_string_pretty(&value).unwrap(),
        serde_json::to_string_pretty(&value).unwrap()
    );
}

/// Integers outside `i64`/`u64`, against `serde_json` without its
/// `arbitrary_precision` feature (this crate's feature changes the foreign
/// representation, see `tests/ap_differential`). Both accept them; this
/// crate keeps the digits where `serde_json` rounds to a float.
#[cfg(not(feature = "arbitrary_precision"))]
mod big_integers {
    use super::*;

    const TWO_POW_64: &str = "18446744073709551616";
    const TWO_POW_200: &str = "1606938044258990275541962092341162602522202993782792835301376";
    const TOKEN: &str = "$serde_json::private::Number";

    const IN_128: &[&str] = &[
        "5",
        "-9223372036854775808",
        "18446744073709551615",
        TWO_POW_64,
        "-9223372036854775809",
        "170141183460469231731687303715884105727",
        "-170141183460469231731687303715884105728",
        "340282366920938463463374607431768211455",
    ];

    #[test]
    fn both_engines_accept_every_integer_token_into_value() {
        for text in IN_128.iter().copied().chain([
            TWO_POW_200,
            "-1606938044258990275541962092341162602522202993782792835301376",
        ]) {
            assert!(from_str::<Value>(text).is_ok(), "{text}");
            assert!(
                serde_json::from_str::<serde_json::Value>(text).is_ok(),
                "{text}"
            );
        }
        // The JSONTestSuite `i_number_too_big_*` fixtures (the files are not
        // in the published package, so they are inlined here).
        for text in [
            "[-123123123123123123123123123123]",
            "[100000000000000000000]",
            "[-237462374673276894279832749832423479823246327846]",
        ] {
            assert!(from_slice::<Value>(text.as_bytes()).is_ok(), "{text}");
            assert!(
                serde_json::from_slice::<serde_json::Value>(text.as_bytes()).is_ok(),
                "{text}"
            );
        }
    }
    #[test]
    fn typed_128_bit_targets_match_serde_json() {
        for text in IN_128.iter().copied().chain([TWO_POW_200]) {
            assert_eq!(
                from_str::<u128>(text).ok(),
                serde_json::from_str::<u128>(text).ok(),
                "{text}"
            );
            assert_eq!(
                from_str::<i128>(text).ok(),
                serde_json::from_str::<i128>(text).ok(),
                "{text}"
            );
            assert_eq!(
                from_str::<u64>(text).ok(),
                serde_json::from_str::<u64>(text).ok(),
                "{text}"
            );
            assert_eq!(
                from_str::<i64>(text).ok(),
                serde_json::from_str::<i64>(text).ok(),
                "{text}"
            );
        }
    }

    #[test]
    fn values_that_fit_128_bits_serialize_identically_through_serde_json() {
        for text in IN_128 {
            let value: Value = from_str(text).unwrap();
            assert_eq!(to_string(&value).unwrap(), *text);
            assert_eq!(serde_json::to_string(&value).unwrap(), *text, "{text}");
        }
    }

    #[test]
    fn this_crate_keeps_the_digits_where_serde_json_rounds() {
        let ours: Value = from_str(TWO_POW_64).unwrap();
        let theirs: serde_json::Value = serde_json::from_str(TWO_POW_64).unwrap();
        assert!(!ours.is_f64());
        assert_eq!(ours.as_u128(), Some(1 << 64));
        assert!(theirs.is_f64());
        assert_eq!(theirs.as_f64(), Some(18_446_744_073_709_551_616.0));
        assert_eq!(to_string(&ours).unwrap(), TWO_POW_64);
    }

    #[test]
    fn this_crate_gives_a_foreign_value_the_token_object() {
        // `serde_json::Value` without its feature has no way to hold the
        // integer, so it gets the one-entry token map, which reads back.
        let ours: serde_json::Value = from_str(TWO_POW_64).unwrap();
        assert_eq!(ours, serde_json::json!({ TOKEN: TWO_POW_64 }));
        let back: Value = from_str(&ours.to_string()).unwrap();
        assert_eq!(to_string(&back).unwrap(), TWO_POW_64);
    }

    #[test]
    fn an_untagged_i64_or_f64_enum_does_not_match_a_wide_integer() {
        #[derive(Debug, Deserialize)]
        #[serde(untagged)]
        #[allow(dead_code)]
        enum Either {
            I(i64),
            F(f64),
        }
        // serde_json rounds to the float; this crate fails, as it did in
        // 0.2.0, instead of rounding without being asked.
        assert!(matches!(
            serde_json::from_str::<Either>(TWO_POW_64),
            Ok(Either::F(_))
        ));
        assert!(from_str::<Either>(TWO_POW_64).is_err());
        // In range, both agree.
        assert!(matches!(from_str::<Either>("-5"), Ok(Either::I(-5))));
    }

    #[test]
    fn foreign_to_value_is_limited_but_the_token_round_trips() {
        let fits: Value = from_str(TWO_POW_64).unwrap();
        // serde_json's own Number cannot hold 65 bits without its feature.
        assert!(serde_json::to_value(&fits).is_err());
        let huge: Value = from_str(TWO_POW_200).unwrap();
        let foreign = serde_json::to_value(&huge).unwrap();
        assert_eq!(foreign, serde_json::json!({ TOKEN: TWO_POW_200 }));
        assert_eq!(from_str::<Value>(&foreign.to_string()).unwrap(), huge);
    }

    #[test]
    fn as_f64_is_the_correctly_rounded_parse() {
        // Checked against core's parser, not serde_json's default float path.
        for text in [TWO_POW_64, "-9223372036854775809", TWO_POW_200] {
            let value: Value = from_str(text).unwrap();
            assert_eq!(value.as_f64(), Some(text.parse::<f64>().unwrap()), "{text}");
        }
    }
}
