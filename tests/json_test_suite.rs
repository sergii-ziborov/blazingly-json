use blazingly_json::{from_str, Value};

// Representative JSONTestSuite cases. y_ must accept, n_ must reject.
// i_ cases are implementation-defined; this crate documents the choice.

const MUST_ACCEPT: &[&str] = &[
    "[]",
    "{}",
    "null",
    "true",
    "false",
    "0",
    "-0",
    "123",
    "1.5",
    "1e2",
    r#""\u0020""#,
    r#"{"a":[]}"#,
    "[null,true,false]",
];

const MUST_REJECT: &[&str] = &[
    "",
    "[",
    "{",
    "01",
    "-01",
    "1.",
    "1e",
    "[1,]",
    r#"{"a":1,}"#,
    r#""\uD800""#,
    "True",
    "+1",
    "[1 2]",
];

#[test]
fn json_test_suite_accept_and_reject_samples() {
    for fixture in MUST_ACCEPT {
        from_str::<Value>(fixture).unwrap_or_else(|error| {
            panic!("y_ sample rejected {fixture:?}: {error}");
        });
    }
    for fixture in MUST_REJECT {
        assert!(
            from_str::<Value>(fixture).is_err(),
            "n_ sample accepted {fixture:?}"
        );
    }
}

#[test]
fn implementation_defined_surrogate_and_huge_exponent_are_rejected() {
    for fixture in [r#""\uDFFF""#, "1e9999"] {
        assert!(
            from_str::<Value>(fixture).is_err(),
            "i_ sample should be rejected here: {fixture:?}"
        );
    }
}
