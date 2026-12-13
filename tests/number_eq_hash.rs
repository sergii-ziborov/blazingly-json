//! `Number` and `Value` equality is an equivalence relation and `Hash` agrees
//! with it, in every build (run with and without `arbitrary_precision`).
//!
//! Before 0.2.1, with `arbitrary_precision`, `0.0 == -0.0` (two floats, by
//! value) and `-0.0 == "-0.0"` (a float against a number kept as text, by the
//! text the float prints as), but `0.0 != "-0.0"`: equality was not transitive,
//! so no `Hash` could agree with it.

use blazingly_json::{from_str, json, to_string, Number, Value};
use proptest::prelude::*;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};

fn hash_of<T: Hash + ?Sized>(value: &T) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn text(text: &str) -> Number {
    text.parse()
        .unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn float(value: f64) -> Number {
    Number::from_f64(value).unwrap()
}

const FLOATS: &[f64] = &[
    0.0,
    -0.0,
    0.5,
    -0.5,
    1.0,
    -1.0,
    0.1,
    100.0,
    1e20,
    1e21,
    1e-7,
    5e-324,
    -5e-324,
    f64::MAX,
    9_007_199_254_740_992.0,
    18_446_744_073_709_551_616.0,
];

const TEXTS: &[&str] = &[
    "0",
    "-0",
    "0.0",
    "-0.0",
    "0e0",
    "-0e0",
    "0.5",
    "0.50",
    "-0.5",
    "1",
    "-1",
    "1.0",
    "1.00",
    "1e0",
    "1E0",
    "1e2",
    "1E2",
    "1e+2",
    "100",
    "100.0",
    "0.1",
    "1e20",
    "100000000000000000000",
    "100000000000000000000.0",
    "1e-7",
    "5e-324",
    "1.7976931348623157e308",
    "9007199254740992",
    "9007199254740993",
    "18446744073709551615",
    "18446744073709551616",
    "-9223372036854775808",
    "-9223372036854775809",
    "1329227995784915872903807060280344575",
    "1329227995784915872903807060280344576",
    "1234567890123456789012345678901234567890",
    "-1234567890123456789012345678901234567890",
];

/// Numbers built every way there is: parsed, from floats, from integers of
/// every width, from a float's own printed text, and through serde from
/// `serde_json`.
fn pool() -> Vec<Number> {
    let mut pool: Vec<Number> = TEXTS.iter().map(|t| text(t)).collect();
    for &value in FLOATS {
        let number = float(value);
        // The text the float prints as, parsed back: with
        // `arbitrary_precision` a number kept as text equal to the float.
        pool.push(text(&number.to_string()));
        pool.push(number);
        pool.push(serde_json::from_str::<Number>(&serde_json::to_string(&value).unwrap()).unwrap());
    }
    for value in [
        0_i128,
        1,
        -1,
        100,
        i128::from(i64::MIN),
        i128::from(u64::MAX),
    ] {
        pool.push(Number::from(value));
    }
    for value in [
        u128::from(u64::MAX) + 1,
        u128::MAX,
        (1_u128 << 120) - 1,
        1_u128 << 120,
    ] {
        pool.push(Number::from(value));
        pool.push(Number::from_u128(value).unwrap());
    }
    pool.push(Number::from(i128::MIN));
    pool.push(Number::from(i64::MIN));
    pool.push(Number::from(u64::MAX));
    pool.push(Number::from(0_u8));
    pool.push(Number::from(-1_i8));
    for decimal in ["0", "1", "100", "0.5", "1.00"] {
        if let Some(number) = Number::from_decimal(decimal.parse().unwrap()) {
            pool.push(number);
        }
    }
    pool
}

/// Checks the laws over every pair of `items`: reflexive, symmetric,
/// transitive (two equal items are equal to exactly the same items), and
/// equal items hash the same.
fn check_laws<T: PartialEq + Hash + std::fmt::Debug>(items: &[T]) {
    let equal: Vec<Vec<bool>> = items
        .iter()
        .map(|a| items.iter().map(|b| a == b).collect())
        .collect();
    for (i, a) in items.iter().enumerate() {
        assert!(equal[i][i], "not reflexive: {a:?}");
        for (j, b) in items.iter().enumerate() {
            assert_eq!(equal[i][j], equal[j][i], "not symmetric: {a:?} {b:?}");
            if equal[i][j] {
                assert_eq!(hash_of(a), hash_of(b), "equal, hash differs: {a:?} {b:?}");
                if let Some(k) = (0..items.len()).find(|&k| equal[i][k] != equal[j][k]) {
                    panic!(
                        "not transitive: {a:?} == {b:?}, but only one of them equals {:?}",
                        items[k]
                    );
                }
            }
        }
    }
}

#[test]
fn number_equality_is_an_equivalence_and_hash_agrees() {
    check_laws(&pool());
}

#[test]
fn value_equality_is_an_equivalence_and_hash_agrees() {
    let mut values: Vec<Value> = pool().into_iter().map(Value::Number).collect();
    values.extend([
        json!(null),
        json!(true),
        json!(false),
        json!(""),
        json!("0"),
        json!("-0.0"),
        json!([]),
        json!({}),
        json!([0]),
        json!([0.0]),
        json!([-0.0]),
        json!({"a": 0}),
        json!({"a": -0.0}),
        json!({"a": 1, "b": [1, 2]}),
        json!({"b": [1, 2], "a": 1}),
        json!([[], {}]),
    ]);
    for text in TEXTS {
        values.push(from_str(&format!("[{text}]")).unwrap());
        values.push(from_str(&format!(r#"{{"n":{text}}}"#)).unwrap());
    }
    check_laws(&values);
}

/// The one definition, spelled out for the zeros.
#[test]
fn zeros_compare_as_documented() {
    let zero = float(0.0);
    let negative_zero = float(-0.0);
    #[cfg(not(feature = "arbitrary_precision"))]
    {
        // Floats compare by value, so the zeros are equal, as in `serde_json`;
        // every parsed float is an `f64`.
        assert_eq!(zero, negative_zero);
        assert_eq!(text("-0.0"), zero);
        assert_eq!(text("-0"), zero);
        assert_eq!(text("0e0"), zero);
        assert_eq!(hash_of(&zero), hash_of(&negative_zero));
        assert_eq!(json!(0.0), json!(-0.0));
    }
    #[cfg(feature = "arbitrary_precision")]
    {
        // A number is its JSON text, as in `serde_json` with the feature.
        assert_ne!(zero, negative_zero);
        assert_eq!(negative_zero, text("-0.0"));
        assert_eq!(zero, text("0.0"));
        assert_ne!(zero, text("-0.0"));
        assert_ne!(negative_zero, text("-0"));
        assert_ne!(text("0.0"), text("0e0"));
        assert_eq!(hash_of(&negative_zero), hash_of(&text("-0.0")));
        assert_ne!(json!(0.0), json!(-0.0));
        // What `to_string` writes reads back equal, the zeros included.
        for value in [&zero, &negative_zero] {
            let back: Number = text(&to_string(value).unwrap());
            assert_eq!(&back, value);
        }
    }
    // Never equal across kinds: an integer is not a float.
    assert_ne!(text("0"), zero);
    assert_ne!(Number::from(1_u8), float(1.0));
}

#[test]
fn wide_integers_stay_distinct_in_a_hash_set() {
    let set: HashSet<Value> = [
        "18446744073709551617",
        "18446744073709551618",
        "18446744073709551617",
        "-18446744073709551617",
        "123456789012345678901234567890123456789012",
        "123456789012345678901234567890123456789013",
    ]
    .iter()
    .map(|text| from_str::<Value>(text).unwrap())
    .collect();
    assert_eq!(set.len(), 5);
    assert!(set.contains(&Value::from(u128::from(u64::MAX) + 2)));
}

/// A number from a small set of floats, texts and integers, so that random
/// triples are often equal.
fn number() -> impl Strategy<Value = Number> {
    prop_oneof![
        prop::sample::select(FLOATS).prop_map(float),
        prop::sample::select(FLOATS).prop_map(|value| text(&float(value).to_string())),
        prop::sample::select(TEXTS).prop_map(text),
        any::<f64>()
            .prop_filter("finite", |value| value.is_finite())
            .prop_map(float),
        any::<i64>().prop_map(Number::from),
        any::<u128>().prop_map(Number::from),
        any::<i128>().prop_map(Number::from),
        (-3_i8..=3).prop_map(Number::from),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    #[test]
    fn random_number_triples_are_transitive(a in number(), b in number(), c in number()) {
        prop_assert_eq!(a == b, b == a);
        if a == b {
            prop_assert_eq!(hash_of(&a), hash_of(&b));
            prop_assert_eq!(a == c, b == c);
        }
        if a == b && b == c {
            prop_assert_eq!(&a, &c);
        }
        let (va, vb) = (Value::Number(a.clone()), Value::Number(b.clone()));
        prop_assert_eq!(va == vb, a == b);
        if va == vb {
            prop_assert_eq!(hash_of(&va), hash_of(&vb));
        }
    }

    /// What `to_string` writes reads back as an equal number with the same
    /// hash (the zeros included).
    #[test]
    fn printed_numbers_read_back_equal(a in number()) {
        let back: Number = text(&to_string(&a).unwrap());
        prop_assert_eq!(&back, &a);
        prop_assert_eq!(hash_of(&back), hash_of(&a));
    }
}

#[test]
fn maps_with_different_storage_tiers_hash_the_same() {
    let fields = (0..100_u64).map(|i| (format!("field{i}"), Value::from(i)));
    let grown: blazingly_json::Map = fields.collect();
    let parsed: blazingly_json::Map = from_str(&to_string(&grown).unwrap()).unwrap();
    assert_eq!(grown, parsed);
    assert_eq!(HashSet::from([grown, parsed]).len(), 1);
}
