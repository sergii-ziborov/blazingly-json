//! `Error::is_eof`, `is_syntax`, `is_data`, `is_limit`, `classify` and
//! `io_error_kind`, checked against `serde_json`'s predicates.

use blazingly_json::{
    from_slice, from_str, from_str_with, to_slice, Error, ErrorCategory, Limits, Value,
};

fn exactly_one(error: &Error) -> usize {
    [
        error.is_syntax(),
        error.is_data(),
        error.is_eof(),
        error.is_limit(),
        error.is_io(),
    ]
    .into_iter()
    .filter(|&flag| flag)
    .count()
}

#[test]
fn predicates_follow_the_category() {
    let cases: [(&str, ErrorCategory); 4] = [
        ("{]", ErrorCategory::Syntax),
        ("[1, 2", ErrorCategory::Eof),
        ("\"unterminated", ErrorCategory::Eof),
        ("1 2", ErrorCategory::Syntax),
    ];
    for (text, category) in cases {
        let error = from_str::<Value>(text).unwrap_err();
        assert_eq!(error.category(), category, "{text}");
        assert_eq!(error.classify(), error.category(), "{text}");
        assert_eq!(exactly_one(&error), 1, "{text}");
        assert_eq!(error.is_syntax(), category == ErrorCategory::Syntax);
        assert_eq!(error.is_eof(), category == ErrorCategory::Eof);
        assert!(!error.is_data() && !error.is_io() && !error.is_limit());
        assert_eq!(error.io_error_kind(), None);
    }
}

#[test]
fn data_limit_and_io() {
    let data = from_str::<u8>("300").unwrap_err();
    assert!(data.is_data());
    assert_eq!(data.classify(), ErrorCategory::Data);
    assert_eq!(exactly_one(&data), 1);

    let wrong_type = from_str::<Vec<u8>>("{}").unwrap_err();
    assert!(wrong_type.is_data());

    let limit = from_str_with::<Value>("[[[1]]]", Limits::DEFAULT.max_depth(2)).unwrap_err();
    assert!(limit.is_limit());
    assert_eq!(limit.classify(), ErrorCategory::Limit);
    assert!(!limit.is_syntax());
    assert_eq!(exactly_one(&limit), 1);

    let io = to_slice(&[1, 2, 3], &mut [0_u8; 2]).unwrap_err();
    assert!(io.is_io());
    assert_eq!(io.classify(), ErrorCategory::Io);
    assert_eq!(exactly_one(&io), 1);
    assert_eq!(
        io.io_error_kind(),
        Some(blazingly_json::io::ErrorKind::WriteZero)
    );
}

/// The same input classifies like `serde_json` (its `Category` has no limit
/// class, so a limit error is only compared where `serde_json` also reports one).
#[test]
fn agrees_with_serde_json() {
    let inputs: &[&[u8]] = &[
        b"",
        b"   ",
        b"{",
        b"[1,",
        b"{\"a\"",
        b"{\"a\":",
        b"tru",
        b"nul",
        b"\"abc",
        b"\"\\",
        b"\"\\u00",
        b"-",
        b"1.",
        b"1e",
        b"[1 2]",
        b"{,}",
        b"[,]",
        b"]",
        b"}",
        b"\xff",
        b"{\"a\":1}x",
        b"nulll",
        b"01",
        b"+1",
        b"'a'",
        b"[1,]",
        b"{\"a\":1,}",
        b"\"\x01\"",
    ];
    for &input in inputs {
        let ours = from_slice::<Value>(input).unwrap_err();
        let theirs = serde_json::from_slice::<serde_json::Value>(input).unwrap_err();
        assert_eq!(ours.is_eof(), theirs.is_eof(), "{input:?}");
        assert_eq!(ours.is_syntax(), theirs.is_syntax(), "{input:?}");
        assert_eq!(ours.is_data(), theirs.is_data(), "{input:?}");
        assert_eq!(ours.is_io(), theirs.is_io(), "{input:?}");
    }
    // Typed mismatches.
    let typed: &[&str] = &["\"a\"", "1.5", "-1", "[1]", "{\"a\":1}", "null", "256"];
    for &input in typed {
        let ours = from_str::<u8>(input).unwrap_err();
        let theirs = serde_json::from_str::<u8>(input).unwrap_err();
        assert_eq!(ours.is_data(), theirs.is_data(), "{input}");
        assert_eq!(ours.is_syntax(), theirs.is_syntax(), "{input}");
        assert_eq!(ours.is_eof(), theirs.is_eof(), "{input}");
    }
}

#[test]
fn eof_drives_a_framing_loop() {
    // The use the predicates are for: retry with more input while the error
    // is `is_eof`, stop on a real syntax error.
    let document = br#"{"id": 1, "items": [1, 2, {"deep": "x"}]}"#;
    let mut taken = 0;
    let value = loop {
        taken += 1;
        match from_slice::<Value>(&document[..taken]) {
            Ok(value) => break value,
            Err(error) if error.is_eof() => {}
            Err(error) => panic!("unexpected {error}"),
        }
    };
    assert_eq!(taken, document.len());
    assert_eq!(value["id"], 1);
}
