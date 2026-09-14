use blazingly_json::{from_str, ErrorCategory, Limits, Value};

#[test]
fn categories_distinguish_syntax_data_eof_and_limit() {
    assert_eq!(
        from_str::<Value>("[").unwrap_err().category(),
        ErrorCategory::Eof
    );
    assert_eq!(
        from_str::<Value>("[1,]").unwrap_err().category(),
        ErrorCategory::Syntax
    );
    assert_eq!(
        from_str::<bool>("1").unwrap_err().category(),
        ErrorCategory::Data
    );
    let error =
        blazingly_json::from_str_with::<Value>("{}", Limits::DEFAULT.max_depth(0)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert!(error.byte_offset().is_some());
}

#[test]
fn raw_fragment_errors_can_shift_to_the_parent_offset() {
    let error = from_str::<Value>("[").unwrap_err();
    let shifted = error.with_base_offset(10);
    assert_eq!(shifted.byte_offset(), Some(11));
}
