use blazingly_json::{
    from_str, from_str_with, from_value, json, to_string, to_value,
    Deserializer as JsonDeserializer, JsonCursor, Limits, RawJson,
};
use serde::de::{self, Deserialize, Deserializer, MapAccess, Visitor};
use serde::Deserialize as DeserializeDerive;
use std::fmt;

#[derive(Debug, DeserializeDerive, PartialEq)]
enum Wrapper {
    Point([u64; 2]),
}

#[derive(Debug, DeserializeDerive, Eq, Ord, PartialEq, PartialOrd)]
struct UserId(u64);

struct OnePair {
    key: String,
    value: u64,
}

impl<'de> Deserialize<'de> for OnePair {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct OnePairVisitor;

        impl<'de> Visitor<'de> for OnePairVisitor {
            type Value = OnePair;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object with at least one pair")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (key, value) = map
                    .next_entry()?
                    .ok_or_else(|| de::Error::custom("expected one pair"))?;
                Ok(OnePair { key, value })
            }
        }

        deserializer.deserialize_map(OnePairVisitor)
    }
}

struct KeyOnly;

impl<'de> Deserialize<'de> for KeyOnly {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct KeyOnlyVisitor;

        impl<'de> Visitor<'de> for KeyOnlyVisitor {
            type Value = KeyOnly;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let _key = map.next_key::<String>()?;
                Ok(KeyOnly)
            }
        }

        deserializer.deserialize_map(KeyOnlyVisitor)
    }
}

fn wrap_in_objects(inner: &str, depth: usize) -> String {
    let mut out = String::from(inner);
    for _ in 0..depth {
        out = format!(r#"{{"k":{out}}}"#);
    }
    out
}

fn capture_raw_at_object_depth(input: &str, depth: usize) -> blazingly_json::Result<RawJson<'_>> {
    fn descend<'de>(
        object: &mut blazingly_json::Object<'_, 'de>,
        remaining: usize,
    ) -> blazingly_json::Result<RawJson<'de>> {
        let field = object.next_field()?.expect("wrapped field");
        if remaining == 0 {
            field.raw()
        } else {
            field.object(|nested| descend(nested, remaining - 1))
        }
    }

    let mut cursor = JsonCursor::from_str(input);
    let raw = cursor.object(|object| descend(object, depth.saturating_sub(1)))?;
    cursor.end()?;
    Ok(raw)
}

#[test]
fn from_value_rejects_leftover_array_elements() {
    assert_eq!(from_value::<[u64; 0]>(json!([])).unwrap(), [] as [u64; 0]);
    assert_eq!(from_value::<[u64; 2]>(json!([1, 2])).unwrap(), [1, 2]);
    assert!(from_value::<[u64; 0]>(json!([1])).is_err());
    assert!(from_value::<[u64; 2]>(json!([1, 2, 3])).is_err());
    assert!(from_value::<(u64, u64)>(json!([1, 2, 3])).is_err());
    assert_eq!(from_value::<(u64, u64)>(json!([1, 2])).unwrap(), (1, 2));
    assert!(from_value::<[[u64; 2]; 1]>(json!([[1, 2, 3]])).is_err());
    assert_eq!(
        from_value::<[[u64; 2]; 1]>(json!([[1, 2]])).unwrap(),
        [[1, 2]]
    );
    assert!(from_value::<Wrapper>(json!({"Point": [1, 2, 3]})).is_err());
    assert_eq!(
        from_value::<Wrapper>(json!({"Point": [1, 2]})).unwrap(),
        Wrapper::Point([1, 2])
    );
}

#[test]
fn text_map_finalizes_closing_brace_for_custom_visitors() {
    let closed = from_str::<OnePair>(r#"{"a":1}"#).unwrap();
    assert_eq!(closed.key, "a");
    assert_eq!(closed.value, 1);
    assert!(from_str::<OnePair>(r#"{"a":1"#).is_err());
    assert!(from_str::<OnePair>(r#"{"a":1,"b":2}"#).is_err());
    assert!(from_str::<KeyOnly>(r#"{"a":1}"#).is_err());
    assert!(from_str::<KeyOnly>(r#"{"a":}"#).is_err());
    assert_eq!(
        from_str::<Vec<OnePair>>(r#"[{"a":1},{"b":2}]"#)
            .unwrap()
            .into_iter()
            .map(|pair| (pair.key, pair.value))
            .collect::<Vec<_>>(),
        vec![("a".into(), 1), ("b".into(), 2)]
    );
}

#[test]
fn cursor_rejects_unread_field_instead_of_accepting_missing_value() {
    let mut missing_value = JsonCursor::from_str(r#"{"a":}"#);
    assert!(missing_value
        .object(|object| {
            let _ = object.next_field()?;
            Ok(())
        })
        .is_err());

    let mut unread = JsonCursor::from_str(r#"{"a":1}"#);
    assert!(unread
        .object(|object| {
            let _ = object.next_field()?;
            Ok(())
        })
        .is_err());
}

#[test]
fn f32_is_written_without_widening_to_f64() {
    assert_eq!(to_string(&0.1_f32).unwrap(), "0.1");
    assert_eq!(
        to_string(&0.1_f32).unwrap(),
        serde_json::to_string(&0.1_f32).unwrap()
    );
    assert_ne!(
        to_string(&0.1_f32).unwrap(),
        to_string(&f64::from(0.1_f32)).unwrap()
    );

    for value in [0.0_f32, -0.0, 0.5, -0.25, f32::MIN_POSITIVE, f32::MAX] {
        assert_eq!(
            to_string(&value).unwrap(),
            serde_json::to_string(&value).unwrap(),
            "f32={value:?}"
        );
    }

    let subnormal = f32::from_bits(1);
    assert_eq!(
        to_string(&subnormal).unwrap(),
        serde_json::to_string(&subnormal).unwrap()
    );
    assert_eq!(
        to_string(&[0.1_f32, -0.0, f32::MAX]).unwrap(),
        serde_json::to_string(&[0.1_f32, -0.0, f32::MAX]).unwrap()
    );
}

#[test]
fn raw_fast_path_honors_the_same_depth_budget_as_the_general_parser() {
    assert_eq!(from_str::<RawJson<'_>>("[]").unwrap().get(), "[]");
    assert_eq!(from_str::<RawJson<'_>>("[ ]").unwrap().get(), "[ ]");
    assert_eq!(from_str::<RawJson<'_>>("[{}]").unwrap().get(), "[{}]");

    for inner in ["[]", "[ ]", "[{}]", "[ {} ]"] {
        assert!(
            capture_raw_at_object_depth(&wrap_in_objects(inner, 126), 126).is_ok(),
            "accepted at depth 126: {inner}"
        );
    }

    for inner in ["[]", "[ ]"] {
        assert!(
            capture_raw_at_object_depth(&wrap_in_objects(inner, 127), 127).is_ok(),
            "array should fit at depth 127: {inner}"
        );
    }
    for inner in ["[{}]", "[ {} ]"] {
        assert!(
            capture_raw_at_object_depth(&wrap_in_objects(inner, 127), 127).is_err(),
            "object array should exceed depth 127: {inner}"
        );
    }

    for inner in ["[]", "[ ]", "[{}]", "[ {} ]"] {
        assert!(
            capture_raw_at_object_depth(&wrap_in_objects(inner, 128), 128).is_err(),
            "rejected at depth 128: {inner}"
        );
        assert!(
            capture_raw_at_object_depth(&wrap_in_objects(inner, 129), 129).is_err(),
            "rejected at depth 129: {inner}"
        );
    }
}

#[test]
fn integer_paths_agree_for_values_that_fit_i128_but_not_i64() {
    let text = u64::MAX.to_string();
    let expected = i128::from(u64::MAX);

    assert_eq!(from_str::<i128>(&text).unwrap(), expected);
    assert_eq!(
        from_value::<i128>(from_str(&text).unwrap()).unwrap(),
        expected
    );
    assert_eq!(from_value::<i128>(json!(u64::MAX)).unwrap(), expected);
    assert_eq!(
        from_value::<i128>(to_value(expected).unwrap()).unwrap(),
        expected
    );

    for value in [i128::from(i64::MIN), -1, 0, i128::from(i64::MAX), expected] {
        let encoded = to_string(&value).unwrap();
        assert_eq!(from_str::<i128>(&encoded).unwrap(), value, "text {encoded}");
        assert_eq!(
            from_value::<i128>(from_str(&encoded).unwrap()).unwrap(),
            value,
            "value {encoded}"
        );
        assert_eq!(
            from_value::<i128>(to_value(value).unwrap()).unwrap(),
            value,
            "typed {value}"
        );
    }

    assert!(from_value::<i64>(json!(u64::MAX)).is_err());
    assert!(from_value::<i128>(json!(1.0)).is_err());
}

#[test]
fn raw_compact_paths_honor_collection_number_and_string_limits() {
    let tight_collection = Limits::DEFAULT.max_collection(1);
    assert!(from_str_with::<RawJson<'_>>("[1,2]", tight_collection).is_err());
    assert!(from_str_with::<RawJson<'_>>("[1, 2]", tight_collection).is_err());
    assert!(from_str_with::<RawJson<'_>>("[1]", tight_collection).is_ok());

    let tight_number = Limits::DEFAULT.max_number(1);
    assert!(from_str_with::<RawJson<'_>>("[123]", tight_number).is_err());
    assert!(from_str_with::<RawJson<'_>>("[1]", tight_number).is_ok());

    let tight_string = Limits::DEFAULT.max_string(2);
    assert!(from_str_with::<RawJson<'_>>(r#"[{"x":"long"}]"#, tight_string).is_err());
    assert!(from_str_with::<RawJson<'_>>(r#"[{"x":"ab"}]"#, tight_string).is_ok());
}

#[test]
fn string_limit_is_the_source_payload_before_allocation() {
    let one = Limits::DEFAULT.max_string(1);
    assert!(from_str_with::<String>(r#""\u0061""#, one).is_err());
    assert!(from_str_with::<RawJson<'_>>(r#""\u0061""#, one).is_err());
    assert!(from_str_with::<String>(r#""a""#, one).is_ok());
    assert_eq!(from_str_with::<String>(r#""a""#, one).unwrap(), "a");
}

#[test]
fn struct_keys_use_the_identifier_path_and_maps_keep_numeric_keys() {
    #[derive(Debug, DeserializeDerive, PartialEq)]
    struct Named {
        method: String,
        limit: u64,
    }

    assert_eq!(
        from_str::<Named>(r#"{ "method" : "ping" , "limit" : 7 }"#).unwrap(),
        Named {
            method: "ping".into(),
            limit: 7,
        }
    );
    assert_eq!(
        from_str::<std::collections::HashMap<u64, bool>>(r#"{"1":true,"2":false}"#).unwrap(),
        [(1, true), (2, false)].into_iter().collect()
    );

    let numbers = r#"{"42":"answer"}"#;
    let direct = from_str::<std::collections::BTreeMap<u64, String>>(numbers).unwrap();
    let via_value = from_value(from_str(numbers).unwrap()).unwrap();
    assert_eq!(direct, via_value);

    let flags = r#"{"true":1,"false":0}"#;
    let direct = from_str::<std::collections::BTreeMap<bool, u64>>(flags).unwrap();
    let via_value = from_value(from_str(flags).unwrap()).unwrap();
    assert_eq!(direct, via_value);

    let ids = r#"{"7":"ok"}"#;
    let direct = from_str::<std::collections::BTreeMap<UserId, String>>(ids).unwrap();
    let via_value = from_value(from_str(ids).unwrap()).unwrap();
    assert_eq!(direct, via_value);
}

#[test]
fn deserializer_constructor_enforces_max_input() {
    let mut deserializer = JsonDeserializer::from_str_with("{}", Limits::DEFAULT.max_input(1));
    assert!(blazingly_json::Value::deserialize(&mut deserializer).is_err());
}
