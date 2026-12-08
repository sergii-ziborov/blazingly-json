//! `Document` must accept exactly what `Value` accepts and build the same tree.

use blazingly_json::{from_slice, from_slice_with, Document, ErrorCategory, Limits, Value};
use std::fs;
use std::path::Path;

fn check(name: &str, bytes: &[u8]) {
    let expected = from_slice::<Value>(bytes);
    let actual = Document::parse_slice(bytes);
    match (expected, actual) {
        (Ok(value), Ok(doc)) => {
            assert_eq!(value, doc.to_value(), "{name}: tree differs");
            // Serializing the document and reparsing gives the same value.
            let text = blazingly_json::to_string(&doc).unwrap();
            assert_eq!(
                value,
                blazingly_json::from_str::<Value>(&text).unwrap(),
                "{name}"
            );
        }
        (Err(expected), Err(actual)) => {
            assert_eq!(
                (expected.category(), expected.byte_offset()),
                (actual.category(), actual.byte_offset()),
                "{name}: error differs ({expected} vs {actual})"
            );
        }
        (expected, actual) => {
            panic!(
                "{name}: Value {:?} vs Document {:?}",
                expected.is_ok(),
                actual.is_ok()
            )
        }
    }
}

#[test]
fn json_test_suite_matches_value() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/json_test_suite/test_parsing");
    let Ok(entries) = fs::read_dir(&dir) else {
        return; // fixtures are not packaged
    };
    let mut count = 0;
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        check(&name, &fs::read(&path).unwrap());
        count += 1;
    }
    assert!(count > 300);
}

#[test]
fn truncations_and_mutations_match_value() {
    let base = r#"{"id":1000000000000,"text":"caf\u00e9 \"q\" \ud83d\ude80 \n end","f":-12.5e-3,"a":[true,false,null,{"k":[]}],"n":-0}"#;
    let bytes = base.as_bytes();
    for end in 0..=bytes.len() {
        check(&format!("prefix {end}"), &bytes[..end]);
    }
    let replacements = [
        b' ', b'"', b'\\', b',', b':', b'[', b']', b'{', b'}', b'0', b'-', b'e', b'.', b'u', 0x01,
    ];
    for at in 0..bytes.len() {
        for &byte in &replacements {
            let mut mutated = bytes.to_vec();
            mutated[at] = byte;
            check(&format!("mutate {at} -> {byte:#x}"), &mutated);
        }
    }
}

#[test]
fn limit_errors_are_limit_category() {
    let limits = Limits::DEFAULT.max_collection(2);
    let error = Document::parse_with("[1,2,3]", limits).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert_eq!(
        from_slice_with::<Value>(b"[1,2,3]", limits)
            .unwrap_err()
            .category(),
        ErrorCategory::Limit
    );
}

#[test]
fn floats_are_correctly_rounded() {
    // Fast path (Clinger) and fallback (std) must both give the correctly
    // rounded value, which is what `str::parse::<f64>` returns.
    let mut state = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let mut texts = Vec::new();
    for _ in 0..20_000 {
        let bits = next();
        let value = f64::from_bits(bits);
        if value.is_finite() {
            texts.push(format!("{value:?}"));
            texts.push(format!("{value:e}"));
        }
        let mantissa = next() % 10_000_000_000_000_000_000;
        let exponent = (next() % 60) as i32 - 30;
        texts.push(format!("{mantissa}e{exponent}"));
        let digits = (next() % 20) as usize;
        let text = format!("{mantissa}");
        let text = format!("{text}0");
        let cut = digits.clamp(1, text.len() - 1);
        texts.push(format!(
            "-{}.{}",
            &text[..text.len() - cut],
            &text[text.len() - cut..]
        ));
        texts.push(format!(
            "0.{:0>width$}",
            mantissa % 1_000_000,
            width = digits
        ));
    }
    for text in texts {
        let doc = Document::parse(&text).unwrap_or_else(|e| panic!("{text}: {e}"));
        let got = doc.root().as_f64().unwrap();
        let want: f64 = text.parse().unwrap();
        assert_eq!(got.to_bits(), want.to_bits(), "{text}");
    }
}

#[test]
fn escapes_at_every_offset_match_value() {
    let pieces = [
        "\\n",
        "\\\"",
        "\\\\",
        "\\u00e9",
        "\\ud83d\\ude80",
        "\u{e9}",
        "\u{65e5}",
        "\u{1}",
        "\\x",
        "\\ud800",
    ];
    for len in 0..70 {
        for at in 0..=len {
            for piece in pieces {
                let body = format!("{}{piece}{}", "a".repeat(at), "b".repeat(len - at));
                check("string", format!("\"{body}\"").as_bytes());
                check(
                    "member",
                    format!("{{\"{body}\":[\"{body}\",1]}}").as_bytes(),
                );
                check("unterminated", format!("[\"{body}").as_bytes());
            }
        }
    }
}

/// The same error (category and position) as `Value` under every limit, so
/// the documented promise holds whichever limit trips first.
fn check_limits(name: &str, bytes: &[u8], limits: Limits) {
    let expected = from_slice_with::<Value>(bytes, limits);
    let actual = Document::parse_slice_with(bytes, limits);
    match (expected, actual) {
        (Ok(value), Ok(doc)) => assert_eq!(value, doc.to_value(), "{name}"),
        (Err(expected), Err(actual)) => assert_eq!(
            (
                expected.category(),
                expected.line(),
                expected.column(),
                expected.byte_offset()
            ),
            (
                actual.category(),
                actual.line(),
                actual.column(),
                actual.byte_offset()
            ),
            "{name}: Value {expected} vs Document {actual}"
        ),
        (expected, actual) => panic!(
            "{name}: Value ok {} vs Document ok {}",
            expected.is_ok(),
            actual.is_ok()
        ),
    }
}

#[test]
fn limit_errors_match_value() {
    let limit_sets = [
        Limits::DEFAULT,
        Limits::DEFAULT.max_depth(0),
        Limits::DEFAULT.max_depth(1),
        Limits::DEFAULT.max_depth(2),
        Limits::DEFAULT.max_string(0),
        Limits::DEFAULT.max_string(3),
        Limits::DEFAULT.max_number(4),
        Limits::DEFAULT.max_collection(0),
        Limits::DEFAULT.max_collection(2),
        Limits::DEFAULT.max_input(30),
        Limits::DEFAULT
            .max_depth(1)
            .max_string(5)
            .max_number(6)
            .max_collection(3),
    ];
    // The review's minimal cases, one per limit.
    for (text, limits) in [
        ("[1,2,]", Limits::DEFAULT.max_collection(2)),
        ("[1,2,3]", Limits::DEFAULT.max_collection(2)),
        ("[1,2,\n 3]", Limits::DEFAULT.max_collection(2)),
        ("[1]", Limits::DEFAULT.max_collection(0)),
        ("\"a\\u", Limits::DEFAULT.max_string(0)),
        ("\"ab\\x\"", Limits::DEFAULT.max_string(1)),
        ("{\"ab\\n\":1}", Limits::DEFAULT.max_string(3)),
        ("[12345]", Limits::DEFAULT.max_number(4)),
        ("[1.2345]", Limits::DEFAULT.max_number(4)),
        ("[[1]]", Limits::DEFAULT.max_depth(1)),
        ("\"\\x\"", Limits::DEFAULT),
    ] {
        check_limits(text, text.as_bytes(), limits);
    }
    let base = r#"{"id":12345,"text":"caf\u00e9 \"q\" \ud83d\ude80 \n end","f":-12.5e-3,"a":[true,false,null,{"k":[1,22,333]}],"n":-0, "s":"plain"}"#;
    let bytes = base.as_bytes();
    let replacements = [
        b' ', b'"', b'\\', b',', b':', b'[', b']', b'{', b'}', b'0', b'-', b'e', b'.', b'u', b'x',
        0x01,
    ];
    for limits in limit_sets {
        for end in 0..=bytes.len() {
            check_limits(&format!("prefix {end} {limits:?}"), &bytes[..end], limits);
        }
        for at in 0..bytes.len() {
            for &byte in &replacements {
                let mut mutated = bytes.to_vec();
                mutated[at] = byte;
                check_limits(
                    &format!("mutate {at} -> {byte:#x} {limits:?}"),
                    &mutated,
                    limits,
                );
            }
        }
    }
}
