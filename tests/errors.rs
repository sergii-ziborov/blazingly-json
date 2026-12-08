use blazingly_json::{
    from_slice, from_str, from_str_with, from_value, json, Deserializer, ErrorCategory, Limits,
    Value,
};
use serde::de::Visitor;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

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

    // A located Data error shifts the same way as a syntax error.
    let error = from_str::<Vec<u8>>("[300]").unwrap_err();
    let offset = error.byte_offset().expect("located");
    assert_eq!(error.with_base_offset(10).byte_offset(), Some(offset + 10));
}

// ---------------------------------------------------------------------------
// Helpers: every case runs through blazingly-json and serde_json.
// ---------------------------------------------------------------------------

fn serde_category(error: &serde_json::Error) -> ErrorCategory {
    match error.classify() {
        serde_json::error::Category::Syntax => ErrorCategory::Syntax,
        serde_json::error::Category::Data => ErrorCategory::Data,
        serde_json::error::Category::Eof => ErrorCategory::Eof,
        serde_json::error::Category::Io => ErrorCategory::Io,
    }
}

// The error category must equal serde_json's on `from_str`, `from_slice` and
// the public `Deserializer`.
fn same_category<T>(input: &str)
where
    T: for<'de> Deserialize<'de> + fmt::Debug,
{
    let expected = serde_category(&serde_json::from_str::<T>(input).unwrap_err());
    let ours = from_str::<T>(input).unwrap_err();
    assert_eq!(
        ours.category(),
        expected,
        "{} <- {input}: {ours}",
        std::any::type_name::<T>()
    );
    let ours = from_slice::<T>(input.as_bytes()).unwrap_err();
    assert_eq!(ours.category(), expected, "from_slice {input}: {ours}");
    let mut deserializer = Deserializer::from_str(input);
    let ours = T::deserialize(&mut deserializer)
        .and_then(|value| deserializer.end().map(|()| value))
        .unwrap_err();
    assert_eq!(ours.category(), expected, "Deserializer {input}: {ours}");
}

// Line and column must equal serde_json's.
fn same_position<T>(input: &str)
where
    T: for<'de> Deserialize<'de> + fmt::Debug,
{
    let theirs = serde_json::from_str::<T>(input).unwrap_err();
    let ours = from_str::<T>(input).unwrap_err();
    assert_eq!(ours.category(), serde_category(&theirs), "{input}: {ours}");
    assert_ne!(ours.line(), 0, "{input} is unlocated: {ours}");
    assert_eq!(
        (ours.line(), ours.column()),
        (theirs.line(), theirs.column()),
        "{input}\n  ours:   {ours}\n  theirs: {theirs}"
    );
    assert!(ours.byte_offset().is_some(), "{input}: {ours}");
    let from_slice = from_slice::<T>(input.as_bytes()).unwrap_err();
    assert_eq!(
        (from_slice.line(), from_slice.column()),
        (ours.line(), ours.column())
    );
}

#[derive(Debug, Deserialize)]
struct One {
    #[allow(dead_code)]
    a: u8,
}

#[derive(Debug, Deserialize)]
struct Two {
    #[allow(dead_code)]
    a: u8,
    #[allow(dead_code)]
    b: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Strict {
    #[allow(dead_code)]
    a: u8,
}

#[derive(Debug, Deserialize)]
struct Outer {
    #[allow(dead_code)]
    inner: Two,
}

#[derive(Debug, Deserialize)]
enum Choice {
    A,
    #[allow(dead_code)]
    B(u8),
}

// Fails with `Error::custom` from inside the visitor.
#[derive(Debug)]
struct Positive;

impl<'de> Deserialize<'de> for Positive {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PositiveVisitor;
        impl Visitor<'_> for PositiveVisitor {
            type Value = Positive;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a positive integer")
            }
            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<Positive, E> {
                if value == 0 {
                    Err(E::custom("zero is not positive"))
                } else {
                    Ok(Positive)
                }
            }
        }
        deserializer.deserialize_u32(PositiveVisitor)
    }
}

// ---------------------------------------------------------------------------
// (A) Well-formed JSON of the wrong type is Data, not Syntax.
// ---------------------------------------------------------------------------

#[test]
fn wrong_type_is_data_like_serde_json() {
    same_category::<String>("1");
    same_category::<u64>("true");
    same_category::<u64>("-1");
    same_category::<u8>("300");
    same_category::<i32>("1.5");
    same_category::<Vec<u8>>("{}");
    same_category::<()>("1");
    same_category::<f64>("\"x\"");
    same_category::<bool>("1");
    same_category::<Option<u8>>("\"x\"");
    same_category::<One>("1");
    same_category::<One>("{\"a\":\"x\"}");
    same_category::<Vec<String>>("[1]");
    same_category::<HashMap<String, u8>>("[1]");
    same_category::<Option<Vec<u8>>>("5");
}

#[test]
fn wrong_type_covers_every_target_and_source() {
    // One scalar target against every other JSON type.
    for value in ["\"x\"", "true", "null", "[]", "{}", "-1", "1.5", "1e2"] {
        same_category::<u64>(value);
        same_category::<u8>(value);
    }
    for value in ["\"x\"", "true", "null", "[]", "{}", "1.5", "1e2", "-1.5"] {
        same_category::<i64>(value);
        same_category::<i32>(value);
        same_category::<i8>(value);
    }
    for value in ["\"x\"", "true", "null", "[]", "{}"] {
        same_category::<f64>(value);
        same_category::<f32>(value);

        same_category::<i16>(value);
        same_category::<u16>(value);
        same_category::<u32>(value);
    }
    for value in ["1", "true", "null", "[]", "{}", "1.5"] {
        same_category::<String>(value);
        same_category::<char>(value);
        same_category::<One>(value);
        same_category::<(u8, u8)>(value);
    }
    for value in ["1", "true", "null", "{}", "1.5", "\"x\""] {
        same_category::<Vec<u8>>(value);
    }
    for value in ["1", "true", "null", "[]", "1.5", "\"x\""] {
        same_category::<BTreeMap<String, u8>>(value);
    }
    for value in ["1", "true", "[]", "{}", "\"x\""] {
        same_category::<()>(value);
    }
    for value in ["\"x\"", "[]", "{}", "1"] {
        same_category::<bool>(value);
    }
    // Out-of-range and wrong-shape numbers.
    same_category::<u8>("256");
    same_category::<i8>("-129");
    same_category::<u16>("70000");
    same_category::<u32>("4294967296");
    same_category::<i64>("9223372036854775808");
    same_category::<i64>("-9223372036854775809");
    same_category::<u64>("18446744073709551616");
    same_category::<i64>("99999999999999999999");
    // Leading whitespace is skipped before the value.
    same_category::<String>("  \n 1");
    same_category::<Vec<u8>>("\t{ }");
    // Nested positions.
    same_category::<Vec<Vec<u8>>>("[[1],{}]");
    same_category::<Outer>("{\"inner\":[]}");
    same_category::<Outer>("{\"inner\":{\"a\":\"x\",\"b\":\"\"}}");
    same_category::<Choice>("{\"B\":\"x\"}");
}

#[test]
fn enums_report_wrong_types_as_data() {
    // serde_json answers `Syntax` for an enum given a number, array or `true`;
    // a well-formed value of another type is `Data` here.
    for input in ["1", "[]", "true", "null", "1.5"] {
        let error = from_str::<Choice>(input).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Data, "{input}");
        assert_eq!(error.byte_offset(), Some(0), "{input}");
    }
}

#[test]
fn out_of_range_floats_are_data() {
    // serde_json answers `Syntax` for an f64 overflow and `Ok(inf)` for an f32
    // one; blazingly-json rejects both as well-formed numbers the type cannot
    // hold, which is what `ErrorCategory::Data` documents.
    for (input, is_f32) in [("1e400", false), ("-1e400", false), ("1e39", true)] {
        let error = if is_f32 {
            from_str::<f32>(input).unwrap_err()
        } else {
            from_str::<f64>(input).unwrap_err()
        };
        assert_eq!(error.category(), ErrorCategory::Data, "{input}: {error}");
        assert_eq!(error.line(), 1, "{input}: {error}");
        assert_eq!(error.column(), input.len(), "{input}: {error}");
    }
}

#[test]
fn wrong_type_is_located_at_the_start_of_the_value() {
    // Unlike a visitor error (see below), a value of the wrong JSON type is
    // reported where that value starts.
    let error = from_str::<Vec<String>>("[\n  1]").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!((error.line(), error.column()), (2, 3));
    assert_eq!(error.byte_offset(), Some(4));

    let error = from_str::<One>("  [1]").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!((error.line(), error.column()), (1, 3));
    assert_eq!(error.byte_offset(), Some(2));

    let error = from_str::<One>("{\"a\": \"x\"}").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(error.byte_offset(), Some(6));
}

#[test]
fn malformed_input_stays_syntax_and_early_end_stays_eof() {
    for input in ["x", "{1:2}", "[1,]", "[1 2]", "01"] {
        let ours = from_str::<Value>(input).unwrap_err().category();
        assert_eq!(ours, ErrorCategory::Syntax, "{input}");
    }
    // Input that ends early is Eof, wherever it ends (see tests/truncation.rs).
    for input in ["tru", "-", "\"a", "[1 ", "{\"a\"", "1.", "1e+", "\"\\u12"] {
        let ours = from_str::<Value>(input).unwrap_err().category();
        assert_eq!(ours, ErrorCategory::Eof, "{input}");
    }
    // A scalar that is malformed is never reported as a type mismatch.
    for input in [
        "tru", "nul", "-x", "01", "-01", "\"\\q\"", "\"a\nb\"", "1.", "1e",
    ] {
        for category in [
            from_str::<u64>(input).unwrap_err().category(),
            from_str::<String>(input).unwrap_err().category(),
            from_str::<bool>(input).unwrap_err().category(),
            from_str::<f64>(input).unwrap_err().category(),
            from_str::<i32>(input).unwrap_err().category(),
            from_str::<()>(input).unwrap_err().category(),
        ] {
            assert_ne!(category, ErrorCategory::Data, "{input}");
        }
    }
    same_category::<String>("x");
    same_category::<u64>("x");
    same_category::<u64>("-x");
    same_category::<u64>("01");
    same_category::<String>("[1,]");
    same_category::<Vec<u8>>("[1,]");
    same_category::<Vec<u8>>("[");
    same_category::<Vec<u8>>("[1,");
    same_category::<Vec<u8>>("[1");
    same_category::<Vec<u8>>("[1 ");
    same_category::<Vec<u8>>("[1.");
    same_category::<String>("\"a");
    same_category::<String>("\"a\\");
    same_category::<String>("\"\\u12");
    same_category::<bool>("tru");
    same_category::<()>("nul");
    same_category::<f64>("1e");
    same_category::<f64>("-");
    same_category::<One>("{");
    same_category::<One>("{\"a\"");
    same_category::<One>("{\"a\":1");
    same_category::<One>("{\"a\":");
    same_category::<String>("");
    same_category::<u64>("");
    same_category::<One>("");
    for input in ["", "[", "[1,"] {
        assert_eq!(
            from_str::<Vec<u8>>(input).unwrap_err().category(),
            ErrorCategory::Eof,
            "{input:?}"
        );
    }
    // A trailing value is not a type mismatch.
    same_category::<u64>("1 2");
    same_category::<One>("{\"a\":1} x");
}

#[test]
fn limits_stay_limit_errors() {
    let error = from_str_with::<Vec<u8>>("[1,2]", Limits::DEFAULT.max_collection(1)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    let error = from_str_with::<Vec<u8>>("[]", Limits::DEFAULT.max_depth(0)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    let error = from_str_with::<String>("\"abc\"", Limits::DEFAULT.max_string(1)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    let error = from_str_with::<u64>("12345", Limits::DEFAULT.max_number(2)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    let error = from_str_with::<u64>("1 ", Limits::DEFAULT.max_input(1)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    // A wrong-typed value that also breaks a limit is still a limit error.
    let error = from_str_with::<u64>("\"abc\"", Limits::DEFAULT.max_string(1)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
}

// ---------------------------------------------------------------------------
// (B) Errors raised through serde::de::Error carry the reader position.
// ---------------------------------------------------------------------------

#[test]
fn missing_field_is_located_like_serde_json() {
    same_position::<Two>("{\n  \"a\": 1\n}");
    same_position::<Two>("{}");
    same_position::<Two>("{ \"a\" : 1 , \"c\" : 2 }");
    same_position::<Two>("{\"b\":\"\"}\n");
    same_position::<Outer>("{\n \"inner\": {\n  \"a\": 1\n }\n}");
    same_position::<Vec<Two>>("[{\"a\":1},\n {\"a\":1}]");
    same_position::<HashMap<String, Two>>("{\"k\": {\"b\": \"\"}}");
}

#[test]
fn unknown_field_is_located_like_serde_json() {
    same_position::<Strict>("{\"z\":1}");
    same_position::<Strict>("{ \"z\" : 1 }");
    same_position::<Strict>("{\"a\":1,\n \"z\":1}");
    same_position::<Strict>("{\"a\":1,\"zz\\u0041\":{\"deep\":[1]}}");
}

#[test]
fn duplicate_field_is_located_like_serde_json() {
    same_position::<Two>("{\n \"a\": 1, \"a\": 2, \"b\":\"\"}");
    same_position::<Two>("{\"a\":1,\"b\":\"\",\"b\" : \"\"}");
    same_position::<Two>("{\"a\":1,\"\\u0061\":1}");
}

#[test]
fn unknown_variant_is_located_like_serde_json() {
    same_position::<Choice>("\"C\"");
    same_position::<Choice>("  \"C\"");
    same_position::<Choice>("{\"C\":null}");
    same_position::<Choice>("{\n \"C\" : 1}");
    same_position::<Vec<Choice>>("[\"A\",\n \"Z\"]");
}

#[test]
fn out_of_range_integer_is_located_like_serde_json() {
    same_position::<u8>("300");
    same_position::<Vec<u8>>("[1,\n 300]");
    same_position::<One>("{\"a\": 300}");
    same_position::<i8>("-129");
    same_position::<Vec<u16>>("[1,70000 ]");
    same_position::<Vec<u32>>("[4294967296]");
}

#[test]
fn visitor_errors_are_located_like_serde_json() {
    same_position::<Positive>("0");
    same_position::<Positive>("  0 ");
    same_position::<Vec<Positive>>("[1,\n 0]");
    same_position::<One>("{\"a\":1,\"a\":2}");
}

// A field value rejected by `try_from` or `deserialize_with` raises an
// unlocated error from inside the visitor. The container must not let its own
// look-ahead over the following `,` and whitespace move the position: like
// serde_json it is the end of the value, plus whitespace and a closing `}`.
#[derive(Debug, Deserialize)]
#[serde(try_from = "u32")]
struct NonZero(#[allow(dead_code)] u32);

impl TryFrom<u32> for NonZero {
    type Error = String;
    fn try_from(value: u32) -> Result<Self, String> {
        if value == 0 {
            Err("zero".to_string())
        } else {
            Ok(NonZero(value))
        }
    }
}

fn parse_port<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u16, D::Error> {
    let text = String::deserialize(deserializer)?;
    text.parse().map_err(serde::de::Error::custom)
}

#[derive(Debug, Deserialize)]
struct Guarded {
    #[allow(dead_code)]
    p: NonZero,
    #[allow(dead_code)]
    #[serde(deserialize_with = "parse_port")]
    port: u16,
    #[allow(dead_code)]
    q: Vec<u8>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictTwo {
    #[allow(dead_code)]
    a: u8,
    #[allow(dead_code)]
    b: u8,
}

#[test]
fn map_value_errors_are_located_before_the_separator_like_serde_json() {
    // Rejected value followed by a comma: the next key must not be reached.
    same_position::<Guarded>(r#"{"p":0,"port":"1","q":[]}"#);
    same_position::<Guarded>("{\"p\": 0,\n  \"port\": \"1\",\n  \"q\": []}");
    same_position::<Guarded>("{\"p\": 0 ,\n \"port\": \"1\", \"q\": []}");
    same_position::<Guarded>("{\"p\":1,\"port\":\"x\" ,\n   \"q\":[]}");
    same_position::<Guarded>("{\"p\":1,\"port\":\"x\"\n}");
    // Last field: the closing brace is stepped over, as in serde_json.
    same_position::<Guarded>("{\"q\":[],\"p\":1,\"port\":\"x\"}");
    same_position::<Guarded>("{\"q\":[],\"p\":1,\"port\":\"x\" \n }");
    // Nested in a map and a sequence.
    same_position::<Vec<Guarded>>("[{\"p\":1,\"port\":\"x\",\n\"q\":[]},\n{}]");
    same_position::<HashMap<String, NonZero>>("{\"a\": 0,\n \"b\": 1}");
    // Malformed separator after the rejected value.
    same_position::<StrictTwo>("{\"z\", 5}");
}

#[derive(Debug)]
struct Late;
impl<'de> Deserialize<'de> for Late {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u8::deserialize(deserializer)?;
        Err(serde::de::Error::custom("rejected after reading"))
    }
}

// Where the position differs from serde_json, on purpose.
//
// * A well-formed value of the wrong type (part A) is reported where that
//   value starts. serde_json reports the reader position after reading it,
//   so a multi-byte value has a later column there.
// * `from_str` also locates a visitor error that no nested call located, such
//   as a custom error raised by a `Deserialize` impl after it read its value;
//   serde_json leaves that one without a position.
//
// Every other case in this file (missing, unknown and duplicate fields,
// unknown variants, out-of-range integers, visitor errors) has the same line
// and column as serde_json.
#[test]
fn documented_position_differences() {
    let ours = from_str::<String>("123").unwrap_err();
    let theirs = serde_json::from_str::<String>("123").unwrap_err();
    assert_eq!(ours.category(), ErrorCategory::Data);
    assert_eq!((ours.column(), ours.byte_offset()), (1, Some(0)));
    assert_eq!(theirs.column(), 3);

    let ours = from_str::<Late>("12").unwrap_err();
    let theirs = serde_json::from_str::<Late>("12").unwrap_err();
    assert_eq!((ours.line(), ours.column()), (1, 2));
    assert_eq!(theirs.line(), 0);
}
#[test]
fn top_level_visitor_error_after_the_value_is_located() {
    // `from_str` locates a visitor error that no nested call located.
    let error = from_str::<Positive>("\n 0").unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!((error.line(), error.column()), (2, 2));
    assert_eq!(error.byte_offset(), Some(3));
}

#[test]
fn located_data_errors_display_their_position() {
    let error = from_str::<Two>("{\n  \"a\": 1\n}").unwrap_err();
    assert_eq!(error.to_string(), "missing field `b` at line 3 column 1");
    let error = from_str::<Vec<u8>>("[1,\n 300]").unwrap_err();
    assert_eq!(
        error.to_string(),
        "integer is out of range at line 2 column 4"
    );
}

#[test]
fn from_value_errors_stay_unlocated_like_serde_json() {
    let ours = from_value::<Two>(json!({"a": 1})).unwrap_err();
    assert_eq!(ours.category(), ErrorCategory::Data);
    assert_eq!((ours.line(), ours.column()), (0, 0));
    assert_eq!(ours.byte_offset(), None);
    let theirs = serde_json::from_value::<Two>(serde_json::json!({"a": 1})).unwrap_err();
    assert_eq!((theirs.line(), theirs.column()), (0, 0));

    let ours = from_value::<Vec<u8>>(json!([300])).unwrap_err();
    assert_eq!(ours.category(), ErrorCategory::Data);
    assert_eq!(ours.byte_offset(), None);
    let ours = from_value::<String>(json!(1)).unwrap_err();
    assert_eq!(ours.category(), ErrorCategory::Data);
    assert_eq!(ours.byte_offset(), None);
}

#[test]
fn custom_errors_can_be_built_without_a_position() {
    // `Error::custom` itself stays unlocated: only the text decoder adds a position.
    let error = <blazingly_json::Error as serde::de::Error>::custom("boom");
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!((error.line(), error.column()), (0, 0));
    assert_eq!(error.byte_offset(), None);
}

#[test]
fn invalid_escape_is_located_at_the_escaped_character_like_serde_json() {
    #[derive(Deserialize, Debug)]
    #[allow(dead_code)]
    struct Keyed {
        a: String,
    }
    for input in ["\"\\x\"", "\"ab\\0\"", "[\"\\q\"]", "{\"a\\x\":1}"] {
        same_position::<Value>(input);
    }
    same_position::<String>("\"ab\\0\"");
    // The skip path (an ignored field) locates it the same way.
    same_position::<Keyed>("{\"a\":\"\",\"b\":\"\\x\"}");
}

#[test]
#[allow(clippy::float_cmp)] // exact: the values are representable
fn from_value_f32_rejects_values_outside_the_f32_range_like_from_str() {
    let error = from_value::<f32>(json!(3.5e38)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert_eq!(
        from_str::<f32>("3.5e38").unwrap_err().category(),
        ErrorCategory::Data
    );
    assert_eq!(from_value::<f32>(json!(3.4e38)).unwrap(), 3.4e38_f32);
    assert_eq!(from_value::<f32>(json!(1)).unwrap(), 1.0);
}
