//! The slice `StreamDeserializer` against `serde_json::StreamDeserializer`.

use blazingly_json::{Deserializer, ErrorCategory, Limits, Value};

/// One step of a stream: a value (as JSON text) or an error, with the
/// stream's `byte_offset` after it.
#[derive(Debug, PartialEq)]
enum Step {
    Value(String, usize),
    Error(ErrorCategory, usize, usize, usize),
    End(usize),
}

fn category(error: &serde_json::Error) -> ErrorCategory {
    match error.classify() {
        serde_json::error::Category::Io => ErrorCategory::Io,
        serde_json::error::Category::Syntax => ErrorCategory::Syntax,
        serde_json::error::Category::Data => ErrorCategory::Data,
        serde_json::error::Category::Eof => ErrorCategory::Eof,
    }
}

/// The value as JSON text. With `arbitrary_precision` a float keeps its text
/// (`-0.5e3`), where `serde_json` without that feature writes `-500.0`, so it
/// is respelled the way `serde_json` writes it.
fn in_serde_json_spelling(value: &Value) -> String {
    let text = blazingly_json::to_string(value).unwrap();
    if !cfg!(feature = "arbitrary_precision") {
        return text;
    }
    let value: serde_json::Value = serde_json::from_str(&text).unwrap();
    blazingly_json::to_string(&value).unwrap()
}

fn ours(input: &str) -> Vec<Step> {
    let mut stream = Deserializer::from_str(input).into_iter::<Value>();
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(
                in_serde_json_spelling(&value),
                stream.byte_offset(),
            )),
            Some(Err(error)) => {
                steps.push(Step::Error(
                    error.category(),
                    error.line(),
                    error.column(),
                    stream.byte_offset(),
                ));
                // Fused after the first error.
                assert!(stream.next().is_none(), "{input:?} not fused");
                assert!(stream.next().is_none(), "{input:?} not fused");
                return steps;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                assert!(stream.next().is_none());
                return steps;
            }
        }
    }
}

/// `serde_json`'s steps up to and including the first error.
fn theirs(input: &str) -> Vec<Step> {
    let mut stream = serde_json::Deserializer::from_str(input).into_iter::<serde_json::Value>();
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(
                blazingly_json::to_string(&value).unwrap(),
                stream.byte_offset(),
            )),
            Some(Err(error)) => {
                steps.push(Step::Error(
                    category(&error),
                    error.line(),
                    error.column(),
                    stream.byte_offset(),
                ));
                return steps;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                return steps;
            }
        }
    }
}

#[test]
fn probe_table_matches_serde_json() {
    for input in [
        "1 2",
        "{}{}",
        "[1][2]",
        "12a",
        "1[2]",
        "1,2",
        "\"a\"\"b\"",
        "truefalse",
        "true false",
        " ",
        "",
        "1 x 2",
        "[1,2]\n  {\"b\":[true,null]}\r\n\t\"s\"  -0.5e3 ",
        "1}",
        "[1]]",
        "null:",
        "\"x\" , 1",
        "{\"a\":1}\n\n  [1,]",
        "1 2 3\n4 5 6\n7 8 x",
    ] {
        assert_eq!(ours(input), theirs(input), "{input:?}");
    }
}

/// Truncated input is `Eof` like in `serde_json`; an end-of-input error's
/// column is one past `serde_json`'s. The values before the error, the error's
/// line and the stream offset match.
#[test]
fn truncated_values_differ_only_in_the_column() {
    for input in [
        "nul",
        "1 tru",
        "{\"a\":1}\n{\"a\":",
        "{\"a\":1}\n\"ab",
        "[1] 1.",
    ] {
        let ours = ours(input);
        let theirs = theirs(input);
        assert_eq!(ours.len(), theirs.len(), "{input:?}");
        assert_eq!(
            ours[..ours.len() - 1],
            theirs[..theirs.len() - 1],
            "{input:?}"
        );
        match (ours.last().unwrap(), theirs.last().unwrap()) {
            (
                Step::Error(category, line, _, offset),
                Step::Error(their_category, their_line, _, their_offset),
            ) => {
                assert_eq!(*category, ErrorCategory::Eof, "{input:?}");
                assert_eq!(*their_category, ErrorCategory::Eof, "{input:?}");
                assert_eq!(line, their_line, "{input:?}");
                assert_eq!(offset, their_offset, "{input:?}");
            }
            other => panic!("{input:?}: {other:?}"),
        }
    }
}

#[test]
fn positions_are_relative_to_the_whole_input() {
    let input = "{\"a\":1}\n[2]\n  {\"b\" 3}";
    let mut stream = Deserializer::from_str(input).into_iter::<Value>();
    assert!(stream.next().unwrap().is_ok());
    assert!(stream.next().unwrap().is_ok());
    let error = stream.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Syntax);
    assert_eq!((error.line(), error.column()), (3, 8));
    assert_eq!(error.byte_offset(), Some(19));
    assert!(stream.next().is_none());
}

#[test]
fn slice_and_str_streams_agree() {
    let input = "1 \"two\" [3] {\"four\":4} null";
    let from_slice: Vec<Value> = Deserializer::from_slice(input.as_bytes())
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    let from_str: Vec<Value> = Deserializer::from_str(input)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(from_slice, from_str);
    assert_eq!(from_slice.len(), 5);
}

#[test]
fn borrowed_values_borrow_from_the_input() {
    let input = r#""a" "b" "c""#;
    let values: Vec<&str> = Deserializer::from_str(input)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(values, ["a", "b", "c"]);
}

#[test]
fn typed_errors_are_data_and_fuse() {
    let mut stream = Deserializer::from_str("1 2 \"x\" 4").into_iter::<u32>();
    assert_eq!(stream.next().unwrap().unwrap(), 1);
    assert_eq!(stream.next().unwrap().unwrap(), 2);
    let error = stream.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(stream.byte_offset(), 4);
    assert!(stream.next().is_none());
}

#[test]
fn max_input_applies_to_the_whole_input() {
    let input = "1 2 3";
    let mut stream =
        Deserializer::from_str_with(input, Limits::DEFAULT.max_input(4)).into_iter::<Value>();
    let error = stream.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert!(stream.next().is_none());

    let all: Vec<Value> = Deserializer::from_str_with(input, Limits::DEFAULT.max_input(5))
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(all.len(), 3);
}

#[test]
fn other_limits_apply_per_value() {
    let limits = Limits::DEFAULT.max_depth(2);
    let mut stream = Deserializer::from_str_with("[[1]] [[[1]]]", limits).into_iter::<Value>();
    assert!(stream.next().unwrap().is_ok());
    assert_eq!(
        stream.next().unwrap().unwrap_err().category(),
        ErrorCategory::Limit
    );
}

/// Many values with errors near the end must not be quadratic: the
/// end-of-input check never builds an `Error`.
#[test]
fn many_values_stream_in_linear_time() {
    let mut input = String::new();
    for index in 0..200_000 {
        input.push_str(&index.to_string());
        input.push('\n');
    }
    let count = Deserializer::from_str(&input)
        .into_iter::<u64>()
        .map(Result::unwrap)
        .count();
    assert_eq!(count, 200_000);
}
