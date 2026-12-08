use blazingly_json::{from_slice, from_str, from_value, ErrorCategory, RawJson, Value};

fn exercise(data: &[u8]) {
    let slice = from_slice::<Value>(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let text = from_str::<Value>(text);
        match (text, slice.as_ref()) {
            (Ok(left), Ok(right)) => assert_eq!(&left, right),
            (Err(_), Err(_)) => {}
            (left, right) => panic!("from_str/from_slice disagree: {left:?} vs {right:?}"),
        }
    }

    if let Ok(value) = slice.as_ref() {
        let again = from_value::<Value>(value.clone()).unwrap();
        assert_eq!(&again, value);
    }

    match (from_slice::<RawJson<'_>>(data), slice) {
        (Ok(raw), Ok(value)) => {
            assert_eq!(raw.deserialize::<Value>().unwrap(), value);
        }
        (Err(_), Err(_)) => {}
        // Valid JSON that a `Value` cannot hold (as in fuzz/raw_paths).
        (Ok(_), Err(error)) if error.category() == ErrorCategory::Data => {}
        (left, right) => panic!("raw/value disagree: {left:?} vs {right:?}"),
    }

    let swar = blazingly_json::__find_string_special(data);
    let scalar = data
        .iter()
        .position(|&byte| byte < 0x20 || matches!(byte, b'"' | b'\\'));
    assert_eq!(swar, scalar);
}

#[test]
fn public_paths_agree_on_a_small_malformed_and_valid_corpus() {
    for data in [
        &b""[..],
        b"{",
        b"[]",
        b"null",
        b"{\"method\":\"ping\"}",
        b"{\"method\":\"ping\",\"method\":\"tools/call\"}",
        br#"{"met\u0068od":"ping"}"#,
        b"\"\xff\"",
        // Inputs the fuzz targets first failed on.
        b"-0",
        b"18446744073709551616",
        b"-9223372036854775809",
        // 2^200 and its negation: wider than 128 bits.
        b"1606938044258990275541962092341162602522202993782792835301376",
        b"-1606938044258990275541962092341162602522202993782792835301376",
        b"[1606938044258990275541962092341162602522202993782792835301376,2]",
        b"1e400",
        &[0xff, 0xfe, b'{', b'}'],
        br#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true}}"#,
    ] {
        exercise(data);
    }
}
