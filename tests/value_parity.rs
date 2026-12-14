//! `Value` construction and conversion APIs added for `serde_json` parity
//! (0.2.1), each checked against `serde_json` doing the same thing.

use blazingly_json as bj;
use proptest::prelude::*;
use std::borrow::Cow;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

/// The text `serde_json` writes for its value, and this crate for its own: the
/// two must be the same document.
#[track_caller]
fn same(ours: &bj::Value, theirs: &serde_json::Value) {
    assert_eq!(
        bj::to_string(ours).unwrap(),
        serde_json::to_string(theirs).unwrap()
    );
}

/// Documents both crates read the same way: no float whose shortest text the
/// two float printers might spell differently, no number outside 64 bits.
const DOCUMENTS: &[&str] = &[
    "null",
    "true",
    "false",
    "0",
    "-1",
    "18446744073709551615",
    "-9223372036854775808",
    "1.5",
    "-0.25",
    r#""""#,
    r#""text with \"quotes\", a \\ and a \n""#,
    r#""\u00e9\u2764\ud83d\ude00 and é""#,
    "[]",
    "{}",
    "[[]]",
    "[{}]",
    r#"{"":{}}"#,
    "[1,2,3]",
    r#"{"b":1,"a":[true,null,{"c":"d"}],"e":{}}"#,
    r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"q","arguments":{"limit":20,"tags":["a","b"]}}}"#,
    r#"  { "spaced" : [ 1 , { "x" : [ ] } ] }  "#,
];

const MALFORMED: &[&str] = &[
    "", " ", "[", "[1,", "[1,]", "{\"a\"}", "{\"a\":}", "nul", "01", "1.", "\"\\x\"", "[1] x",
];

#[test]
fn from_str_parses_as_serde_json_does() {
    for text in DOCUMENTS {
        let ours: bj::Value = text.parse().unwrap();
        let theirs: serde_json::Value = text.parse().unwrap();
        same(&ours, &theirs);
        assert_eq!(ours, bj::from_str::<bj::Value>(text).unwrap());
    }
    for text in MALFORMED {
        assert!(text.parse::<bj::Value>().is_err(), "{text:?}");
        assert!(text.parse::<serde_json::Value>().is_err(), "{text:?}");
    }
}

#[test]
fn pretty_display_writes_what_serde_json_writes() {
    for text in DOCUMENTS {
        let ours: bj::Value = text.parse().unwrap();
        let theirs: serde_json::Value = text.parse().unwrap();
        assert_eq!(format!("{ours:#}"), format!("{theirs:#}"), "{text}");
        assert_eq!(format!("{ours}"), format!("{theirs}"), "{text}");
        assert_eq!(format!("{ours:#}"), bj::to_string_pretty(&ours).unwrap());
        // Through `write!` into another sink, and nested in other formatting.
        let mut out = String::from(">");
        std::fmt::Write::write_fmt(&mut out, format_args!("{ours:#}<")).unwrap();
        assert_eq!(out, format!(">{theirs:#}<"));
    }
}

/// `{:#}` streams into the formatter: a writer that fails is reported as a
/// formatting error, not a panic.
#[test]
fn pretty_display_reports_a_failing_writer() {
    struct Full(usize);
    impl std::fmt::Write for Full {
        fn write_str(&mut self, text: &str) -> std::fmt::Result {
            if self.0 < text.len() {
                return Err(std::fmt::Error);
            }
            self.0 -= text.len();
            Ok(())
        }
    }
    let value = bj::json!({"a": [1, 2, 3], "b": "text"});
    let full = bj::to_string_pretty(&value).unwrap().len();
    for room in 0..full {
        assert!(std::fmt::write(&mut Full(room), format_args!("{value:#}")).is_err());
    }
    assert!(std::fmt::write(&mut Full(full), format_args!("{value:#}")).is_ok());
}

#[test]
fn conversions_build_what_serde_json_builds() {
    // From<Map>
    let mut ours = bj::Map::new();
    ours.insert("b".to_owned(), bj::Value::from(1));
    ours.insert("a".to_owned(), bj::Value::from("x"));
    let mut theirs = serde_json::Map::new();
    theirs.insert("b".to_owned(), serde_json::Value::from(1));
    theirs.insert("a".to_owned(), serde_json::Value::from("x"));
    same(&bj::Value::from(ours), &serde_json::Value::from(theirs));

    // From<Cow<str>>
    for cow in [Cow::Borrowed("borrowed"), Cow::Owned("owned\n".to_owned())] {
        same(&bj::Value::from(cow.clone()), &serde_json::Value::from(cow));
    }

    // From<&[T]> and From<[T; N]>
    let numbers: &[i64] = &[1, -2, 3];
    same(&bj::Value::from(numbers), &serde_json::Value::from(numbers));
    let strings: &[&str] = &["a", "b"];
    same(&bj::Value::from(strings), &serde_json::Value::from(strings));
    let empty: &[bool] = &[];
    same(&bj::Value::from(empty), &serde_json::Value::from(empty));
    same(
        &bj::Value::from([1.5, 2.5]),
        &serde_json::Value::from([1.5, 2.5]),
    );
    same(
        &bj::Value::from(["x"; 3]),
        &serde_json::Value::from(["x"; 3]),
    );
    same(
        &bj::Value::from([Some(1), None]),
        &serde_json::Value::from([Some(1), None]),
    );
    let nested = [vec![1_u8], vec![]];
    same(
        &bj::Value::from(nested.clone()),
        &serde_json::Value::from(nested),
    );
    let none: [u8; 0] = [];
    same(&bj::Value::from(none), &serde_json::Value::from(none));

    // FromIterator<T>
    let ours: bj::Value = (0..5).map(|n| n * n).collect();
    let theirs: serde_json::Value = (0..5).map(|n| n * n).collect();
    same(&ours, &theirs);
    let ours: bj::Value = ["a", "b"].iter().copied().collect();
    let theirs: serde_json::Value = ["a", "b"].iter().copied().collect();
    same(&ours, &theirs);
    let ours: bj::Value = std::iter::empty::<bool>().collect();
    let theirs: serde_json::Value = std::iter::empty::<bool>().collect();
    same(&ours, &theirs);

    // FromIterator<(K, V)>, duplicate keys included: the last one wins.
    let pairs = [("b", 2), ("a", 1), ("b", 3), ("c", 0)];
    let ours: bj::Value = pairs.iter().copied().collect();
    let theirs: serde_json::Value = pairs.iter().copied().collect();
    same(&ours, &theirs);
    let owned = vec![("k".to_owned(), "v".to_owned())];
    let ours: bj::Value = owned.clone().into_iter().collect();
    let theirs: serde_json::Value = owned.into_iter().collect();
    same(&ours, &theirs);
    let ours: bj::Value = std::iter::empty::<(String, i32)>().collect();
    let theirs: serde_json::Value = std::iter::empty::<(String, i32)>().collect();
    same(&ours, &theirs);
}

#[test]
fn accessors_agree_with_serde_json() {
    for text in DOCUMENTS {
        let ours: bj::Value = text.parse().unwrap();
        let theirs: serde_json::Value = text.parse().unwrap();
        assert_eq!(ours.as_null(), theirs.as_null(), "{text}");

        // `serde_json` has no `into_*`; they move out what `as_*` borrows.
        assert_eq!(
            ours.clone().into_string(),
            theirs.as_str().map(str::to_owned)
        );
        match ours.clone().into_array() {
            Some(items) => same(&bj::Value::Array(items), &theirs),
            None => assert!(!theirs.is_array()),
        }
        match ours.clone().into_object() {
            Some(map) => same(&bj::Value::Object(map), &theirs),
            None => assert!(!theirs.is_object()),
        }

        for candidate in ["", "text", "1", "null"] {
            let string = candidate.to_owned();
            assert_eq!(ours == string, theirs == string, "{text} {candidate}");
            assert_eq!(string == ours, string == theirs, "{text} {candidate}");
        }

        let mut ours_sorted = ours.clone();
        let mut theirs_sorted = theirs.clone();
        ours_sorted.sort_all_objects();
        theirs_sorted.sort_all_objects();
        same(&ours_sorted, &theirs_sorted);
        assert_eq!(ours_sorted, ours);
    }
}

#[test]
fn string_keys_index_as_serde_json_does() {
    let text = r#"{"a":{"b":[10,20]},"c":null}"#;
    let ours: bj::Value = text.parse().unwrap();
    let theirs: serde_json::Value = text.parse().unwrap();
    for key in ["a", "c", "missing", ""] {
        let owned = key.to_owned();
        same(&ours[&owned], &theirs[&owned]);
        same(&ours[owned.clone()], &theirs[owned.clone()]);
        same(&ours[&owned]["b"], &theirs[&owned]["b"]);
    }
    // A non-object indexed by a string is null in both.
    let number = bj::Value::from(1);
    assert!(number[String::from("a")].is_null());
    assert!(number[&String::from("a")].is_null());

    let mut ours = ours;
    let mut theirs = theirs;
    for key in ["a", "new", "c"] {
        ours[key.to_owned()] = bj::Value::from(key);
        theirs[key.to_owned()] = serde_json::Value::from(key);
        ours[&format!("{key}2")] = bj::json!([key]);
        theirs[&format!("{key}2")] = serde_json::json!([key]);
    }
    same(&ours, &theirs);

    // `null` becomes an object, as with `&str`.
    let mut ours = bj::Value::Null;
    let mut theirs = serde_json::Value::Null;
    ours[String::from("x")][&String::from("y")] = bj::Value::from(true);
    theirs[String::from("x")][&String::from("y")] = serde_json::Value::from(true);
    same(&ours, &theirs);
}

#[test]
#[should_panic(expected = "cannot access a non-object JSON value with a string")]
fn string_key_index_mut_on_a_non_object_panics() {
    let mut value = bj::Value::from(1);
    value[String::from("a")] = bj::Value::Null;
}

macro_rules! both {
    ($($json:tt)+) => {
        same(&bj::json!($($json)+), &serde_json::json!($($json)+))
    };
}

const KEY: &str = "constant";

#[test]
fn json_macro_takes_any_expression_as_a_key() {
    let features = ["serde", "json"];
    let prefix = String::from("id");
    let code = 200;
    let index = 1;
    both!({ features[0]: features[1] });
    both!({ KEY: 1, "literal": 2 });
    both!({ prefix.clone() + "_x": code });
    both!({ prefix.as_str(): [1, 2], (KEY): null });
    both!({ features[index]: { features[0]: [features[1]] }, });
    both!({ &*prefix: { "nested": true } });
    both!({ format!("{prefix}-{code}"): code == 200, KEY: null, });
    both!({ String::from("a"): "b" });
    both!({ "code": code, "success": code == 200, "payload": { features[0]: features[1] } });
    both!([{ KEY: [] }, { features[1]: {} }]);
    // Paths and method chains as keys.
    both!({ std::primitive::str::trim("  k  "): 1 });
    both!({ KEY.to_uppercase(): KEY.len() });
}

/// Values built at random by `serde_json` and read back.
fn json_value() -> impl Strategy<Value = serde_json::Value> {
    let leaf = prop_oneof![
        Just(serde_json::Value::Null),
        any::<bool>().prop_map(serde_json::Value::Bool),
        any::<i64>().prop_map(serde_json::Value::from),
        any::<u64>().prop_map(serde_json::Value::from),
        (-4_i32..4).prop_map(|n| serde_json::Value::from(f64::from(n) / 4.0 + 0.125)),
        "[a-c]{0,2}".prop_map(serde_json::Value::String),
    ];
    leaf.prop_recursive(4, 64, 5, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(serde_json::Value::Array),
            prop::collection::btree_map("[a-c]{0,2}", inner, 0..4)
                .prop_map(|map| serde_json::Value::Object(map.into_iter().collect())),
        ]
    })
}

fn hash_of<T: Hash>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn ours(value: &serde_json::Value) -> bj::Value {
    bj::from_str(&serde_json::to_string(value).unwrap()).unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    /// Equality agrees with `serde_json`'s, and equal values hash the same.
    #[test]
    fn value_eq_and_hash_agree_with_serde_json(a in json_value(), b in json_value()) {
        let (x, y) = (ours(&a), ours(&b));
        prop_assert_eq!(x == y, a == b);
        if x == y {
            prop_assert_eq!(hash_of(&x), hash_of(&y));
        }
        let copy = x.clone();
        prop_assert_eq!(&copy, &x);
        prop_assert_eq!(hash_of(&copy), hash_of(&x));
        let printed: bj::Value = x.to_string().parse().unwrap();
        prop_assert_eq!(&printed, &x);
        prop_assert_eq!(hash_of(&printed), hash_of(&x));
        let pretty: bj::Value = format!("{x:#}").parse().unwrap();
        prop_assert_eq!(&pretty, &x);
        prop_assert_eq!(format!("{x:#}"), format!("{a:#}"));
    }

    /// A set of values has as many members as `serde_json` counts distinct
    /// values.
    #[test]
    fn hash_sets_dedupe_as_serde_json_equality_does(items in prop::collection::vec(json_value(), 0..12)) {
        let set: HashSet<bj::Value> = items.iter().map(ours).collect();
        let mut distinct: Vec<&serde_json::Value> = Vec::new();
        for item in &items {
            if !distinct.contains(&item) {
                distinct.push(item);
            }
        }
        prop_assert_eq!(set.len(), distinct.len());
    }
}
