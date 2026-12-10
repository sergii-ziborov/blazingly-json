//! Map keys of every serializable kind, compact and pretty, against `serde_json`
//! byte for byte: the compact writer emits `,"key":` in one piece.

use blazingly_json::{to_string, to_string_pretty, to_vec, to_writer};
use serde::ser::{Error as _, SerializeMap, Serializer};
use serde::Serialize;
use std::collections::BTreeMap;

fn same<T: Serialize>(value: &T) {
    assert_eq!(
        to_string(value).unwrap(),
        serde_json::to_string(value).unwrap()
    );
    assert_eq!(
        to_string_pretty(value).unwrap(),
        serde_json::to_string_pretty(value).unwrap()
    );
    assert_eq!(
        String::from_utf8(to_vec(value).unwrap()).unwrap(),
        serde_json::to_string(value).unwrap()
    );
    let mut written = Vec::new();
    to_writer(&mut written, value).unwrap();
    assert_eq!(
        String::from_utf8(written).unwrap(),
        serde_json::to_string(value).unwrap()
    );
}

#[test]
fn string_keys_with_and_without_escapes_match_serde_json() {
    let keys = [
        "",
        "a",
        "id",
        "a longer key, more than eight bytes",
        "say \"hi\"",
        "tab\there",
        "back\\slash",
        "line\nbreak",
        "\u{1}control",
        "caf\u{e9}",
        "\u{1f600}",
        "\"",
        "\\",
        "\u{1f}",
    ];
    let mut map = BTreeMap::new();
    for (index, key) in keys.iter().enumerate() {
        map.insert((*key).to_owned(), index);
    }
    same(&map);
    // Each key alone, so the escaped one is both first and last.
    for key in keys {
        let mut one = BTreeMap::new();
        one.insert(key.to_owned(), key.len());
        same(&one);
    }
}

#[test]
fn empty_single_and_large_maps_match_serde_json() {
    same(&BTreeMap::<String, u8>::new());
    let mut one = BTreeMap::new();
    one.insert("only".to_owned(), true);
    same(&one);
    let large: BTreeMap<String, u32> = (0..1000_u32).map(|n| (format!("key{n}"), n)).collect();
    same(&large);
}

#[test]
fn integer_bool_and_char_keys_match_serde_json() {
    same(&BTreeMap::from([(1_u8, "a"), (2, "b"), (255, "c")]));
    same(&BTreeMap::from([(-5_i64, 1), (0, 2), (i64::MAX, 3)]));
    same(&BTreeMap::from([(0_u64, 1), (u64::MAX, 2)]));
    same(&BTreeMap::from([(i128::MIN, 1), (i128::MAX, 2)]));
    same(&BTreeMap::from([(0_u128, 1), (u128::MAX, 2)]));
    same(&BTreeMap::from([(false, 1), (true, 2)]));
    same(&BTreeMap::from([
        ('a', 1),
        ('"', 2),
        ('\\', 3),
        ('\n', 4),
        ('\u{e9}', 5),
    ]));
}

#[test]
fn nested_maps_and_options_match_serde_json() {
    let mut inner = BTreeMap::new();
    inner.insert("x".to_owned(), vec![1, 2, 3]);
    inner.insert("y\"".to_owned(), vec![]);
    let mut outer = BTreeMap::new();
    outer.insert("first".to_owned(), inner.clone());
    outer.insert("second".to_owned(), BTreeMap::new());
    outer.insert("third".to_owned(), inner);
    same(&outer);
    let maybe: BTreeMap<Option<String>, u8> = BTreeMap::from([(Some("k".to_owned()), 1)]);
    same(&maybe);
}

/// A float that is `Ord` so it can key a map.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct FloatKey(i64);

impl Serialize for FloatKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        #[allow(clippy::cast_precision_loss)]
        serializer.serialize_f64(self.0 as f64)
    }
}

#[test]
fn unsupported_key_kinds_are_errors_after_a_valid_key() {
    let mut floats = BTreeMap::new();
    floats.insert(FloatKey(1), 1);
    assert!(to_string(&floats)
        .unwrap_err()
        .to_string()
        .contains("floating-point map keys"));
    // A bad key after a good one fails the same way.
    let mut after = BTreeMap::new();
    after.insert(FloatKey(1), 1);
    after.insert(FloatKey(2), 2);
    assert!(to_string(&after).is_err());

    let bytes = BTreeMap::from([(vec![1_u8], 1)]);
    assert!(to_string(&bytes).is_err());
    let unit = BTreeMap::from([((), 1)]);
    assert!(to_string(&unit).is_err());
}

struct Pairs(Vec<(&'static str, u8)>);

impl Serialize for Pairs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            // The split form, key then value, rather than `serialize_entry`.
            map.serialize_key(key)?;
            map.serialize_value(value)?;
        }
        map.end()
    }
}

#[test]
fn split_key_and_value_calls_match_serde_json() {
    same(&Pairs(vec![("a", 1), ("b\"", 2), ("", 3)]));
    same(&Pairs(vec![]));
}

struct KeyOnly;

impl Serialize for KeyOnly {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_key("first")?;
        map.serialize_value(&1)?;
        map.serialize_key("second")?;
        map.end()
    }
}

struct ValueOnly;

impl Serialize for ValueOnly {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_value(&1)?;
        map.end()
    }
}

struct Failing;

impl Serialize for Failing {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("kept", &1)?;
        Err(S::Error::custom("stop"))
    }
}

#[test]
fn a_key_without_a_value_and_a_value_without_a_key_are_errors() {
    assert!(to_string(&KeyOnly)
        .unwrap_err()
        .to_string()
        .contains("map key has no value"));
    assert!(to_string(&ValueOnly)
        .unwrap_err()
        .to_string()
        .contains("map value has no key"));
    assert!(to_string(&Failing).is_err());
}
