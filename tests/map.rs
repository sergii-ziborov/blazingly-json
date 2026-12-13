//! The object map: a randomized model check against `BTreeMap`, both tiers
//! and the moves between them, key shapes, duplicates, the entry API, order
//! guarantees, size, and large-map scaling.
use blazingly_json::map::Entry;
use blazingly_json::{from_str, from_value, json, to_string, Document, Map, Value};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// The most entries the small tier holds.
const T: usize = blazingly_json::map::__SMALL_MAX;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Keys of several shapes: short, sharing a long prefix, longer than any
/// inline buffer would be, non-ASCII, and empty.
fn key(rng: &mut Rng, space: u64) -> String {
    let k = rng.below(space);
    match k % 5 {
        0 => format!("prefix__{k}"),
        1 => format!("{k}"),
        2 => format!("prefix__{k}_a_rather_long_tail_{}", k * 7),
        3 => format!("ключ-{k}-é"),
        _ if k == 4 => String::new(),
        _ => format!("😀{k}"),
    }
}

fn assert_same(map: &Map<String, Value>, model: &BTreeMap<String, i64>, context: &str) {
    assert_eq!(map.len(), model.len(), "{context}");
    let got: Vec<(String, i64)> = map
        .iter()
        .map(|(k, v)| (k.to_owned(), v.as_i64().unwrap()))
        .collect();
    let want: Vec<(String, i64)> = model.iter().map(|(k, v)| (k.clone(), *v)).collect();
    assert_eq!(got, want, "{context}");
    let back: Vec<String> = map.iter().rev().map(|(k, _)| k.to_owned()).collect();
    let mut forward: Vec<String> = want.into_iter().map(|(k, _)| k).collect();
    forward.reverse();
    assert_eq!(back, forward, "{context}: reverse iteration");
}

/// An object in JSON text with `count` random keys (repeats included) in
/// source order, and the model of what it parses to (the last value wins).
fn random_object(rng: &mut Rng, space: u64, count: usize) -> (String, BTreeMap<String, i64>) {
    let mut text = String::from("{");
    let mut model = BTreeMap::new();
    for i in 0..count {
        let k = key(rng, space);
        if i > 0 {
            text.push(',');
        }
        write!(text, "\"{k}\":{i}").unwrap();
        model.insert(k, i64::try_from(i).unwrap());
    }
    text.push('}');
    (text, model)
}

#[test]
fn model_check() {
    for seed in 1..60u64 {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
        let space = 4 + rng.below(150);
        let mut map: Map<String, Value> = Map::new();
        let mut model: BTreeMap<String, i64> = BTreeMap::new();
        // Every third run starts from a parsed object, which stays in the
        // vector tier at any size, and changes in place a few times before
        // a structural change moves it to the tree.
        if seed % 3 == 0 {
            let count = usize::try_from(rng.below(3 * T as u64)).unwrap();
            let (text, parsed) = random_object(&mut rng, space, count);
            map = if seed % 2 == 0 {
                from_str(&text).unwrap()
            } else {
                Document::parse(&text)
                    .unwrap()
                    .to_value()
                    .as_object()
                    .unwrap()
                    .clone()
            };
            assert!(map.__is_small());
            model = parsed;
            assert_same(&map, &model, &format!("seed {seed} parsed"));
        }
        for step in 1500..3000u16 {
            let k = key(&mut rng, space);
            let v = i64::from(step);
            match rng.below(11) {
                0..=2 => {
                    let old = map.insert(k.clone(), Value::from(v));
                    assert_eq!(old, model.insert(k, v).map(Value::from));
                }
                3 => assert_eq!(map.remove(&k), model.remove(&k).map(Value::from)),
                4 => assert_eq!(
                    map.remove_entry(k.as_str()),
                    model.remove_entry(&k).map(|(k, v)| (k, Value::from(v)))
                ),
                5 => {
                    *map.entry(k.clone()).or_insert(Value::from(-1)) = Value::from(v);
                    model.insert(k, v);
                }
                6 => match map.entry(k.clone()) {
                    Entry::Occupied(entry) => {
                        assert_eq!(entry.key(), k);
                        assert_eq!(entry.remove(), Value::from(model.remove(&k).unwrap()));
                    }
                    Entry::Vacant(entry) => {
                        assert_eq!(entry.key(), k);
                        assert!(!model.contains_key(&k));
                    }
                },
                7 => {
                    if let Some(value) = map.get_mut(k.as_str()) {
                        *value = Value::from(v);
                        *model.get_mut(&k).unwrap() = v;
                    } else {
                        assert!(!model.contains_key(&k));
                    }
                }
                8 if step % 50 == 0 => {
                    let cut = i64::try_from(rng.below(4)).unwrap();
                    map.retain(|_, value| value.as_i64().unwrap() % 4 != cut);
                    model.retain(|_, value| *value % 4 != cut);
                }
                _ => {
                    assert_eq!(
                        map.get(k.as_str()),
                        model.get(&k).map(|v| Value::from(*v)).as_ref()
                    );
                    assert_eq!(map.contains_key(&k), model.contains_key(&k));
                    assert_eq!(
                        map.get_key_value(k.as_str())
                            .map(|(k, v)| (k.to_owned(), v.clone())),
                        model
                            .get_key_value(&k)
                            .map(|(k, v)| (k.clone(), Value::from(*v)))
                    );
                }
            }
            assert_eq!(map.len(), model.len());
            if step % 97 == 0 {
                assert_same(&map, &model, &format!("seed {seed} step {step}"));
            }
        }
        assert_same(&map, &model, &format!("seed {seed} end"));
        let copy = map.clone();
        assert_eq!(copy, map);
        let rebuilt: Map<String, Value> = map.clone().into_iter().collect();
        assert_eq!(rebuilt, map);
        let through_btree: BTreeMap<String, Value> = map.clone().into();
        assert_eq!(Map::from(through_btree), map);
    }
}

fn numbered(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("key{i:04}")).collect()
}

#[test]
fn moves_to_the_large_tier_and_back() {
    let total = 2 * T + 16;
    let keys = numbered(total);
    let mut map = Map::new();
    for (i, key) in keys.iter().enumerate() {
        map.insert(key.clone(), Value::from(i));
        assert_eq!(map.__is_small(), i < T, "after {} inserts", i + 1);
    }
    for (i, key) in keys.iter().enumerate() {
        assert_eq!(map[key.as_str()], i);
    }
    // Removing down to T/2 + 1 keeps the large tier (no flapping at the
    // edge); T/2 moves the map back.
    let first_kept = total - T / 2;
    for key in &keys[..first_kept - 1] {
        assert!(map.remove(key.as_str()).is_some());
    }
    assert_eq!(map.len(), T / 2 + 1);
    assert!(!map.__is_small());
    map.remove(keys[first_kept - 1].as_str());
    assert_eq!(map.len(), T / 2);
    assert!(map.__is_small());
    let left: Vec<&str> = map.keys().collect();
    let want: Vec<&str> = keys[first_kept..].iter().map(String::as_str).collect();
    assert_eq!(left, want);
    for (i, key) in keys.iter().enumerate().skip(first_kept) {
        assert_eq!(map.get(key.as_str()), Some(&Value::from(i)));
    }
    // And up again through the entry API.
    for key in &keys[..T] {
        map.entry(key.as_str()).or_insert(Value::Null);
    }
    assert!(!map.__is_small());
    assert_eq!(map.len(), T + T / 2);
    // `retain` also moves a large map back.
    map.retain(|key, _| key.ends_with('0'));
    assert!(map.__is_small());
    assert!(map.keys().all(|key| key.ends_with('0')));
}

#[test]
fn threshold_edges_on_parse() {
    for n in [0, 1, T - 1, T, T + 1, 2 * T] {
        let mut text = String::from("{");
        for i in (0..n).rev() {
            if i + 1 != n {
                text.push(',');
            }
            write!(text, "\"k{i:03}\":{i}").unwrap();
        }
        text.push('}');
        let value: Value = from_str(&text).unwrap();
        let map = value.as_object().unwrap();
        assert_eq!(map.len(), n);
        // A parse keeps every object in the vector tier.
        assert!(map.__is_small(), "n = {n}");
        let keys: Vec<&str> = map.keys().collect();
        let mut sorted = keys.clone();
        sorted.sort_unstable();
        assert_eq!(keys, sorted);
        for i in 0..n {
            assert_eq!(map[format!("k{i:03}").as_str()], i);
        }
        assert!(map.get("k").is_none() && map.get("zz").is_none());
        let doc = Document::parse(&text).unwrap().to_value();
        assert_eq!(doc, value);
        assert!(doc.as_object().unwrap().__is_small());
        assert_eq!(to_string(&value).unwrap(), to_string(&doc).unwrap());
        // Replacing a value keeps the tier; a missing key changes nothing.
        let mut map = map.clone();
        if n > 0 {
            map.insert("k000".to_owned(), Value::Null);
        }
        assert!(map.remove("missing").is_none());
        assert!(map.__is_small());
        // A parsed map of more than T entries changes in place a few times
        // (see `parsed_large_map_changes_in_place_then_moves`), so one remove
        // keeps it in the vector tier at any size.
        if n > 0 {
            assert_eq!(map.remove("k001").is_some(), n > 1);
            assert!(map.__is_small(), "n = {n} after a remove");
            assert_eq!(map.len(), if n > 1 { n - 1 } else { n });
        }
    }
}

#[test]
fn key_shapes() {
    let long = "a key that is much longer than twenty-two bytes, and then some".to_owned();
    let mut map = Map::new();
    for key in [
        "",
        "a",
        "é",
        "😀",
        "\u{0}",
        "z",
        long.as_str(),
        "ключ",
        "a\"b\\c\n",
    ] {
        map.insert(key.to_owned(), json!(key));
    }
    for (key, value) in &map {
        assert_eq!(value.as_str(), Some(key));
    }
    let text = to_string(&map).unwrap();
    let back: Map<String, Value> = from_str(&text).unwrap();
    assert_eq!(back, map);
    let doc = Document::parse(&text).unwrap().to_value();
    assert_eq!(doc.as_object(), Some(&map));
    // Byte order: ASCII before multi-byte, "" first.
    let keys: Vec<&str> = map.keys().collect();
    assert_eq!(keys[0], "");
    assert_eq!(keys.last().copied(), Some("😀"));
    assert!(keys
        .windows(2)
        .all(|pair| pair[0].as_bytes() < pair[1].as_bytes()));
}

#[test]
fn duplicates_keep_the_last_value() {
    let text = r#"{"b":1,"a":2,"b":3,"c":4,"b":5}"#;
    let value: Value = from_str(text).unwrap();
    assert_eq!(to_string(&value).unwrap(), r#"{"a":2,"b":5,"c":4}"#);
    assert_eq!(Document::parse(text).unwrap().to_value(), value);
    let map: Map<String, Value> = from_str(text).unwrap();
    assert_eq!(map.len(), 3);
    assert_eq!(map["b"], 5);
    // Large objects with repeats, and repeats that bring a large object back
    // under the threshold.
    for (distinct, total) in [
        (T + 28, 3 * T),
        (20, 3 * T),
        (T + 1, 2 * T + 2),
        (T - 1, 3 * T),
        // Crosses the size at which a parse turns its tree into pairs.
        (700, 1500),
    ] {
        let mut text = String::from("{");
        for i in 0..total {
            write!(text, "\"k{}\":{i},", i % distinct).unwrap();
        }
        text.push_str("\"end\":0}");
        let value: Value = from_str(&text).unwrap();
        let map = value.as_object().unwrap();
        assert_eq!(map.len(), distinct + 1);
        for d in 0..distinct {
            let last = (0..total).filter(|i| i % distinct == d).max().unwrap();
            assert_eq!(map[format!("k{d}").as_str()], last);
        }
        assert_eq!(Document::parse(&text).unwrap().to_value(), value);
        let collected: Map<String, Value> = (0..total)
            .map(|i| (format!("k{}", i % distinct), Value::from(i)))
            .chain([("end".to_owned(), Value::from(0))])
            .collect();
        assert_eq!(&collected, map);
    }
}

#[test]
fn entry_api() {
    let mut map = Map::new();
    assert_eq!(map.entry("a").key(), "a");
    *map.entry("a").or_insert(json!(1)) = json!(2);
    assert_eq!(map["a"], 2);
    map.entry("a")
        .and_modify(|v| *v = json!(3))
        .or_insert(json!(0));
    assert_eq!(map["a"], 3);
    map.entry("b").and_modify(|v| *v = json!(9)).or_default();
    assert_eq!(map["b"], Value::Null);
    map.entry(String::from("c")).or_insert_with(|| json!([1]));
    match map.entry("c") {
        Entry::Occupied(mut entry) => {
            assert_eq!(entry.get(), &json!([1]));
            assert_eq!(entry.insert(json!(4)), json!([1]));
            entry.get_mut().as_i64().unwrap();
            assert_eq!(entry.remove_entry(), ("c".to_owned(), json!(4)));
        }
        Entry::Vacant(_) => panic!("c is present"),
    }
    match map.entry("d") {
        Entry::Vacant(entry) => assert_eq!(entry.into_key(), "d"),
        Entry::Occupied(_) => panic!("d is absent"),
    }
    assert_eq!(map.len(), 2);
    // The same on a large map, and a vacant insert that moves the map up.
    let mut map: Map<String, Value> = numbered(T).into_iter().map(|k| (k, Value::Null)).collect();
    assert!(map.__is_small());
    match map.entry("zzz") {
        Entry::Vacant(entry) => *entry.insert(json!(1)) = json!(2),
        Entry::Occupied(_) => panic!("zzz is absent"),
    }
    assert!(!map.__is_small());
    assert_eq!(map["zzz"], 2);
    // A collected map of more than T entries is a tree from the start.
    let mut big: Map<String, Value> = numbered(2 * T)
        .into_iter()
        .map(|k| (k, Value::Null))
        .collect();
    assert!(!big.__is_small());
    match big.entry("key0003") {
        Entry::Occupied(entry) => assert_eq!(entry.remove(), Value::Null),
        Entry::Vacant(_) => panic!("key0003 is present"),
    }
    assert_eq!(big.len(), 2 * T - 1);
    match map.entry("key0005") {
        Entry::Occupied(entry) => {
            assert_eq!(entry.key(), "key0005");
            *entry.into_mut() = json!(5);
        }
        Entry::Vacant(_) => panic!("key0005 is present"),
    }
    assert_eq!(map["key0005"], 5);
    // Indexing a value inserts through the entry API.
    let mut value = json!({});
    value["x"]["y"] = json!(1);
    assert_eq!(to_string(&value).unwrap(), r#"{"x":{"y":1}}"#);
}

#[test]
fn order_is_by_key_everywhere() {
    let text = r#"{"zeta":1,"alpha":{"y":1,"x":2},"mid":[{"b":1,"a":2}],"Alpha":0}"#;
    let want = r#"{"Alpha":0,"alpha":{"x":2,"y":1},"mid":[{"a":2,"b":1}],"zeta":1}"#;
    let parsed: Value = from_str(text).unwrap();
    assert_eq!(to_string(&parsed).unwrap(), want);
    assert_eq!(
        to_string(&Document::parse(text).unwrap().to_value()).unwrap(),
        want
    );
    let built =
        json!({"zeta": 1, "alpha": {"y": 1, "x": 2}, "mid": [{"b": 1, "a": 2}], "Alpha": 0});
    assert_eq!(to_string(&built).unwrap(), want);
    let mut inserted = Map::new();
    for (key, value) in parsed.as_object().unwrap().iter().rev() {
        inserted.insert(key.to_owned(), value.clone());
    }
    assert_eq!(to_string(&inserted).unwrap(), want);
    // Same text as serde_json's default (BTreeMap) map.
    let theirs: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(serde_json::to_string(&theirs).unwrap(), want);
    assert_eq!(serde_json::to_string(&parsed).unwrap(), want);
    // Equality does not depend on how the map was built.
    assert_eq!(parsed, built);
    assert_ne!(parsed, json!({"zeta": 1}));
    // Debug shows key order too.
    let debug = format!("{:?}", json!({"b": 1, "a": 2}).as_object().unwrap());
    assert!(
        debug.starts_with(r#"{"a": "#) && debug.contains(r#", "b": "#),
        "{debug}"
    );
}

#[test]
fn deserialize_from_a_map_value() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Point {
        x: i32,
        y: i32,
    }
    let point: Point = from_value(json!({"y": 2, "x": 1})).unwrap();
    assert_eq!(point, Point { x: 1, y: 2 });
    let numbers: std::collections::HashMap<u32, bool> =
        from_value(json!({"1": true, "20": false})).unwrap();
    assert!(!numbers[&20]);
    let large: BTreeMap<String, usize> = from_value(Value::Object(
        numbered(50)
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k, Value::from(i)))
            .collect(),
    ))
    .unwrap();
    assert_eq!(large.len(), 50);
    assert_eq!(large["key0049"], 49);
}

/// `Value` keeps its 0.2 size: 32 bytes on 64-bit targets (the map's tier tag
/// lives in a byte that `Value`'s own tag shares) and 16 bytes on 32-bit ones
/// (the tree tier is boxed there, so the map is three words). The library
/// also asserts both at compile time, so a 32-bit build checks its own.
#[test]
fn value_keeps_its_size() {
    let word = std::mem::size_of::<usize>();
    assert!(std::mem::size_of::<Map<String, Value>>() <= 4 * word);
    #[cfg(target_pointer_width = "64")]
    assert_eq!(std::mem::size_of::<Value>(), 32);
    #[cfg(target_pointer_width = "32")]
    assert_eq!(std::mem::size_of::<Value>(), 16);
    #[cfg(target_pointer_width = "32")]
    assert_eq!(std::mem::size_of::<Map<String, Value>>(), 12);
    assert_eq!(
        std::mem::size_of::<Option<Value>>(),
        std::mem::size_of::<Value>()
    );
}

/// The best of five timings of each, taken alternately, so a busy machine
/// (other tests run in parallel) slows both sides alike.
fn time_both<A: FnMut(), B: FnMut()>(mut a: A, mut b: B) -> (Duration, Duration) {
    let mut best = (Duration::MAX, Duration::MAX);
    for _ in 0..5 {
        let start = Instant::now();
        a();
        best.0 = best.0.min(start.elapsed());
        let start = Instant::now();
        b();
        best.1 = best.1.min(start.elapsed());
    }
    best
}

/// 100k and 300k inserts and removals finish within twice what `BTreeMap`
/// takes for the same work (plus a fixed allowance for a busy machine).
#[test]
fn large_maps_scale_like_btreemap() {
    for n in [100_000usize, 300_000] {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ n as u64);
        let keys: Vec<String> = (0..n).map(|_| format!("k{:016x}", rng.next())).collect();
        let (ours, theirs) = time_both(
            || {
                let mut map = Map::new();
                for key in &keys {
                    map.insert(key.clone(), Value::Null);
                }
                for key in keys.iter().step_by(2) {
                    map.remove(key.as_str());
                }
                for key in keys.iter().step_by(2) {
                    map.insert(key.clone(), Value::Null);
                }
                for key in &keys {
                    map.remove(key.as_str());
                }
                assert!(map.is_empty());
            },
            || {
                let mut map = BTreeMap::new();
                for key in &keys {
                    map.insert(key.clone(), Value::Null);
                }
                for key in keys.iter().step_by(2) {
                    map.remove(key.as_str());
                }
                for key in keys.iter().step_by(2) {
                    map.insert(key.clone(), Value::Null);
                }
                for key in &keys {
                    map.remove(key.as_str());
                }
                assert!(map.is_empty());
            },
        );
        assert!(
            ours <= theirs * 2 + Duration::from_millis(100),
            "n = {n}: map {ours:?}, BTreeMap {theirs:?}"
        );
    }
}

/// Keys that share their first 8 bytes, keys with zero bytes that match the
/// comparison's zero padding, and keys around the 8-byte edge: the order is
/// still byte order and every key is found, in both tiers.
#[test]
fn shared_prefixes_and_zero_bytes() {
    let base = [
        "",
        "\u{0}",
        "a",
        "a\u{0}",
        "a\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}",
        "a\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}",
        "a\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}x",
        "abcdefg",
        "abcdefgh",
        "abcdefgh\u{0}",
        "abcdefghi",
        "abcdefghij",
        "abcdefgha",
        "abcdefgh\u{7f}",
        "abcdefgh\u{e9}",
        "abcdefg\u{e9}",
        "\u{e9}",
        "\u{ff}\u{ff}",
    ];
    for pad in [0, T] {
        let mut keys: Vec<String> = base.iter().map(|&k| k.to_owned()).collect();
        keys.extend((0..pad).map(|i| format!("abcdefgh{i:04}")));
        // Reverse source order, so the parse has to sort everything.
        let mut text = String::from("{");
        for (i, key) in keys.iter().enumerate().rev() {
            write!(text, "{}:{i},", to_string(key).unwrap()).unwrap();
        }
        text.pop();
        text.push('}');
        let mut want = keys.clone();
        want.sort();
        for map in [
            from_str::<Map<String, Value>>(&text).unwrap(),
            Document::parse(&text)
                .unwrap()
                .to_value()
                .as_object()
                .unwrap()
                .clone(),
            keys.iter().map(|k| (k.clone(), Value::Null)).collect(),
            {
                let mut map = Map::new();
                for key in keys.iter().rev() {
                    map.insert(key.clone(), Value::Null);
                }
                map
            },
        ] {
            assert_eq!(map.len(), keys.len());
            let got: Vec<&str> = map.keys().collect();
            assert_eq!(got, want.iter().map(String::as_str).collect::<Vec<_>>());
            for key in &keys {
                assert!(map.contains_key(key.as_str()), "{key:?} missing");
            }
            for absent in ["abcdefgh\u{1}", "a\u{0}\u{0}", "abcdefghk", "\u{0}\u{0}"] {
                assert!(!map.contains_key(absent), "{absent:?} found");
            }
        }
    }
}

/// Value-level helper: the entries of a map as owned pairs.
fn pairs_of(map: &Map<String, Value>) -> Vec<(String, Value)> {
    map.iter().map(|(k, v)| (k.to_owned(), v.clone())).collect()
}

/// An object in JSON text from `keys` in the given order, with value `i` for
/// the key at position `i` of `keys`.
fn object_text(keys: &[String], order: &[usize]) -> String {
    let mut text = String::from("{");
    for &i in order {
        write!(text, "{}:{i},", to_string(&keys[i]).unwrap()).unwrap();
    }
    if !order.is_empty() {
        text.pop();
    }
    text.push('}');
    text
}

/// The orders a test feeds keys in: ascending, descending, and shuffled.
fn orders(n: usize, seed: u64) -> Vec<Vec<usize>> {
    let mut shuffled: Vec<usize> = (0..n).collect();
    let mut rng = Rng(seed | 1);
    for i in (1..n).rev() {
        let j = usize::try_from(rng.below(i as u64 + 1)).unwrap();
        shuffled.swap(i, j);
    }
    vec![(0..n).collect(), (0..n).rev().collect(), shuffled]
}

/// Keys that share their first 8 bytes or more (`customer_id`,
/// `customer_name`; `x-amz-meta-*`; a long common prefix) in every tier, size
/// and source order: found, missed, sorted, deduplicated and removed as a
/// `BTreeMap` does it. The cached 8-byte prefix is the same for all of them, so
/// every lookup and sort goes through the tail comparison.
#[test]
fn shared_prefix_keys_match_a_btreemap() {
    type Shape = fn(usize) -> String;
    let shapes: [(&str, Shape); 5] = [
        ("customer", |i| format!("customer_{}", i * 7919 % 100_003)),
        ("amz", |i| format!("x-amz-meta-{}", i * 31 % 9973)),
        ("long", |i| {
            format!(
                "a_rather_long_shared_prefix_for_every_key_{:05}",
                i * 17 % 90_001
            )
        }),
        ("word", |i| format!("abcdefgh{}{i}", "z".repeat(i % 4))),
        ("equal8", |i| format!("prefix00{i}")),
    ];
    for (name, shape) in shapes {
        for n in [1usize, 2, 12, 20, T - 1, T, T + 1, 100, 700] {
            let mut keys: Vec<String> = (0..n).map(shape).collect();
            keys.sort();
            keys.dedup();
            let n = keys.len();
            for (o, order) in orders(n, 5 + n as u64).iter().enumerate() {
                let ctx = format!("{name} n={n} order={o}");
                let model: BTreeMap<String, i64> = keys
                    .iter()
                    .enumerate()
                    .map(|(i, k)| (k.clone(), i64::try_from(i).unwrap()))
                    .collect();
                let text = object_text(&keys, order);
                let mut maps = vec![
                    from_str::<Map<String, Value>>(&text).unwrap(),
                    Document::parse(&text)
                        .unwrap()
                        .to_value()
                        .as_object()
                        .unwrap()
                        .clone(),
                    order
                        .iter()
                        .map(|&i| (keys[i].clone(), Value::from(i)))
                        .collect(),
                ];
                let mut inserted = Map::new();
                for &i in order {
                    inserted.insert(keys[i].clone(), Value::from(i));
                }
                maps.push(inserted);
                for mut map in maps {
                    assert_same(&map, &model, &ctx);
                    for key in &keys {
                        assert_eq!(
                            map.get(key.as_str()),
                            model.get(key).map(|&v| Value::from(v)).as_ref(),
                            "{ctx}: {key}"
                        );
                        // Neighbours of a key that are not keys.
                        assert!(map.get(format!("{key}x").as_str()).is_none(), "{ctx}");
                        assert!(
                            map.get(&key[..key.len() - 1]).is_none()
                                || model.contains_key(&key[..key.len() - 1]),
                            "{ctx}"
                        );
                    }
                    // Churn: remove and re-insert every key, then remove all.
                    for &i in order {
                        assert_eq!(map.remove(keys[i].as_str()), Some(Value::from(i)), "{ctx}");
                        assert!(map.get(keys[i].as_str()).is_none(), "{ctx}");
                        map.insert(keys[i].clone(), Value::from(i));
                    }
                    assert_same(&map, &model, &ctx);
                    for &i in order.iter().rev() {
                        assert!(map.remove(keys[i].as_str()).is_some(), "{ctx}");
                    }
                    assert!(map.is_empty(), "{ctx}");
                }
            }
        }
    }
}

/// A parsed object of more than T entries lives in the vector tier. Reading it
/// or changing a value (`get_mut`, `value[key] = x`, an occupied entry) never
/// moves it; the first eight inserts and removes happen in place, and the
/// ninth moves it to the tree.
#[test]
fn parsed_large_map_changes_in_place_then_moves() {
    for n in [T + 1, 300, 3000] {
        for removals in [false, true] {
            let keys = numbered(n);
            let order: Vec<usize> = (0..n).rev().collect();
            let mut value: Value = from_str(&object_text(&keys, &order)).unwrap();
            let mut model: BTreeMap<String, Value> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), Value::from(i)))
                .collect();
            let check = |value: &Value, model: &BTreeMap<String, Value>, small: bool, ctx: &str| {
                let map = value.as_object().unwrap();
                assert_eq!(map.__is_small(), small, "{ctx}");
                assert_eq!(
                    pairs_of(map),
                    model
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect::<Vec<_>>(),
                    "{ctx}"
                );
            };
            // Changes of a value never move the map.
            value["key0003"] = json!("x");
            model.insert("key0003".to_owned(), json!("x"));
            *value.get_mut("key0004").unwrap() = json!("y");
            model.insert("key0004".to_owned(), json!("y"));
            match value.as_object_mut().unwrap().entry("key0005") {
                Entry::Occupied(entry) => *entry.into_mut() = json!("z"),
                Entry::Vacant(_) => panic!("key0005 is present"),
            }
            model.insert("key0005".to_owned(), json!("z"));
            value
                .as_object_mut()
                .unwrap()
                .entry("key0006")
                .and_modify(|v| *v = json!("w"))
                .or_default();
            model.insert("key0006".to_owned(), json!("w"));
            check(&value, &model, true, &format!("n={n} value changes"));
            // Eight structural changes in place.
            for i in 0..8usize {
                let map = value.as_object_mut().unwrap();
                if removals {
                    let key = keys[20 + i].clone();
                    if i % 2 == 0 {
                        assert!(map.remove(key.as_str()).is_some());
                    } else {
                        match map.entry(key.as_str()) {
                            Entry::Occupied(entry) => assert_eq!(entry.remove_entry().0, key),
                            Entry::Vacant(_) => panic!("{key} is present"),
                        }
                    }
                    model.remove(&key);
                } else {
                    let key = format!("new{i}");
                    if i % 2 == 0 {
                        map.insert(key.clone(), Value::from(i));
                    } else {
                        value[key.as_str()] = Value::from(i);
                    }
                    model.insert(key, Value::from(i));
                }
                check(&value, &model, true, &format!("n={n} in place {i}"));
            }
            // The next change moves it, once; the map stays right.
            let map = value.as_object_mut().unwrap();
            if removals {
                assert!(map.remove(keys[40].as_str()).is_some());
                model.remove(&keys[40]);
            } else {
                map.insert("new9".to_owned(), Value::from(9));
                model.insert("new9".to_owned(), Value::from(9));
            }
            // At T + 1 entries a removal cannot move it: it is at T or fewer.
            let moved = !(removals && n == T + 1);
            let small_after = !moved || value.as_object().unwrap().len() <= T;
            check(&value, &model, small_after, &format!("n={n} ninth change"));
        }
    }
}

/// A collected map of up to T entries is in the vector tier, of more in a
/// tree (which keeps the `String`s, as `BTreeMap::from_iter` does); the last
/// value of a repeated key wins and the order is by key, whatever the source
/// order.
#[test]
fn collect_tiers_order_and_repeats() {
    for n in [0usize, 1, 2, T - 1, T, T + 1, 1000] {
        let keys = numbered(n);
        for (o, order) in orders(n, 11 + n as u64).into_iter().enumerate() {
            // Every key twice, or once: the first copy with a stale value.
            let twice = o % 2 == 0;
            let stale = if twice { order.clone() } else { Vec::new() };
            let pairs: Vec<(String, Value)> = stale
                .iter()
                .map(|&i| (keys[i].clone(), Value::from(-1)))
                .chain(order.iter().map(|&i| (keys[i].clone(), Value::from(i))))
                .collect();
            let count = pairs.len();
            let map: Map<String, Value> = pairs.into_iter().collect();
            // The tier is chosen by the number of pairs given.
            assert_eq!(map.__is_small(), count <= T, "n = {n}, {count} pairs");
            let model: BTreeMap<String, i64> = keys
                .iter()
                .enumerate()
                .map(|(i, k)| (k.clone(), i64::try_from(i).unwrap()))
                .collect();
            assert_same(&map, &model, &format!("collect n = {n}"));
        }
    }
    // `Map::from([...])` and `extend` agree.
    let mut map = Map::from([("b".to_owned(), json!(1)), ("a".to_owned(), json!(2))]);
    map.extend([("c".to_owned(), json!(3)), ("a".to_owned(), json!(4))]);
    assert_eq!(to_string(&map).unwrap(), r#"{"a":4,"b":1,"c":3}"#);
}

/// A tree that `entry().remove()` empties down to T/2 entries moves back to
/// the vector tier at the next `entry`, and keeps working there.
#[test]
fn entry_removals_move_a_tree_back() {
    let keys = numbered(2 * T);
    let mut map: Map<String, Value> = Map::new();
    for (i, key) in keys.iter().enumerate() {
        map.insert(key.clone(), Value::from(i));
    }
    assert!(!map.__is_small());
    let mut model: BTreeMap<String, i64> = keys
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), i64::try_from(i).unwrap()))
        .collect();
    for (removed, key) in keys
        .iter()
        .enumerate()
        .step_by(2)
        .chain(keys.iter().enumerate().skip(1).step_by(2))
    {
        let Entry::Occupied(entry) = map.entry(key.as_str()) else {
            panic!("{key} is in the map");
        };
        assert_eq!(entry.remove(), Value::from(removed));
        model.remove(key);
        // The move happens at the entry after the one that brought the map
        // to T/2 entries.
        if map.len() < T / 2 {
            assert!(map.__is_small(), "{} entries", map.len());
        }
        if map.len() > T / 2 {
            assert!(!map.__is_small(), "{} entries", map.len());
        }
        let model_i64 = model.clone();
        assert_same(&map, &model_i64, &format!("after removing {key}"));
    }
    assert!(map.is_empty() && map.__is_small());
    // A vacant entry of a small tree is inserted into the vector tier.
    map.entry("x").or_insert(json!(1));
    assert!(map.__is_small());
    assert_eq!(to_string(&map).unwrap(), r#"{"x":1}"#);
}

/// `json!` makes each object with room for exactly its entries and key text:
/// the result equals the same map built by inserts, keys given as text or as
/// expressions, repeated, nested, with a trailing comma, and past T entries.
#[test]
fn json_objects_of_every_shape() {
    let name = String::from("dyn");
    let value = json!({
        "b": 1,
        "a": [1, {"z": null, "y": {}}],
        (name.clone()): "x",
        "a": {"k": true},
        "c": null,
    });
    let mut want = Map::new();
    want.insert("b".to_owned(), Value::from(1));
    let mut inner = Map::new();
    inner.insert("k".to_owned(), Value::Bool(true));
    want.insert("a".to_owned(), Value::Object(inner));
    want.insert("dyn".to_owned(), Value::from("x"));
    want.insert("c".to_owned(), Value::Null);
    assert_eq!(value, Value::Object(want));
    assert_eq!(
        to_string(&value).unwrap(),
        r#"{"a":{"k":true},"b":1,"c":null,"dyn":"x"}"#
    );
    assert_eq!(json!({}), Value::Object(Map::new()));
    // More literal keys than the vector tier holds: built in the tree.
    let wide = json!({
        "k00": 0, "k01": 1, "k02": 2, "k03": 3, "k04": 4, "k05": 5, "k06": 6, "k07": 7,
        "k08": 8, "k09": 9, "k10": 10, "k11": 11, "k12": 12, "k13": 13, "k14": 14, "k15": 15,
        "k16": 16, "k17": 17, "k18": 18, "k19": 19, "k20": 20, "k21": 21, "k22": 22, "k23": 23,
        "k24": 24, "k25": 25, "k26": 26, "k27": 27, "k28": 28, "k29": 29, "k30": 30, "k31": 31,
        "k32": 32, "k33": 33, "k34": 34, "k35": 35, "k36": 36, "k37": 37, "k38": 38, "k39": 39,
        "k40": 40, "k41": 41, "k42": 42, "k43": 43, "k44": 44, "k45": 45, "k46": 46, "k47": 47,
        "k48": 48, "k49": 49, "k50": 50, "k51": 51, "k52": 52, "k53": 53, "k54": 54, "k55": 55,
        "k56": 56, "k57": 57, "k58": 58, "k59": 59, "k60": 60, "k61": 61, "k62": 62, "k63": 63,
        "k64": 64, "k65": 65
    });
    let wide = wide.as_object().unwrap();
    assert_eq!(wide.len(), T + 2);
    assert!(!wide.__is_small());
    for (i, (key, value)) in wide.iter().enumerate() {
        assert_eq!(key, format!("k{i:02}"));
        assert_eq!(*value, Value::from(i));
    }
}

/// `with_capacity` reserves room for up to T entries, and a larger map still
/// starts in the vector tier and grows into the tree as it fills.
#[test]
fn with_capacity_starts_small() {
    for capacity in [0usize, 1, 12, T, T + 1, 1_000_000_000] {
        let mut map = Map::with_capacity(capacity);
        assert!(map.is_empty() && map.__is_small(), "capacity {capacity}");
        for key in numbered(3) {
            map.insert(key, Value::Null);
        }
        assert!(map.__is_small(), "capacity {capacity}");
        assert_eq!(map.len(), 3);
    }
}

/// `to_value` of a struct, an enum struct variant and a map builds the same
/// map as `json!` and keeps its fields in key order.
#[test]
fn to_value_of_structs() {
    #[derive(serde::Serialize)]
    struct Record<'a> {
        zeta: u8,
        alpha: &'a str,
        mid: Option<u8>,
        list: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    enum Shape {
        Rect { w: u8, h: u8 },
    }
    let value = blazingly_json::to_value(&Record {
        zeta: 1,
        alpha: "a",
        mid: None,
        list: vec![1, 2],
    })
    .unwrap();
    assert_eq!(
        value,
        json!({"zeta": 1, "alpha": "a", "mid": null, "list": [1, 2]})
    );
    assert_eq!(
        to_string(&value).unwrap(),
        r#"{"alpha":"a","list":[1,2],"mid":null,"zeta":1}"#
    );
    let value = blazingly_json::to_value(&Shape::Rect { w: 2, h: 3 }).unwrap();
    assert_eq!(value, json!({"Rect": {"w": 2, "h": 3}}));
    let big: BTreeMap<String, usize> = numbered(200).into_iter().zip(0..).collect();
    let value = blazingly_json::to_value(&big).unwrap();
    assert_eq!(value.as_object().unwrap().len(), 200);
    assert_eq!(value["key0199"], 199);
}

/// Deserializing a `Map` from other formats: byte-string keys (CBOR,
/// `MessagePack`) that are UTF-8, a unit as an empty map, and the same error
/// text for a key that is not a string as 0.2 gave.
#[test]
fn deserializes_from_generic_formats() {
    use serde::de::value::{Error, MapDeserializer, UnitDeserializer};
    use serde::Deserialize;
    let pairs: Vec<(&[u8], i32)> = vec![(&b"k1"[..], 1), (&b"k0"[..], 2)];
    let map = Map::<String, Value>::deserialize(MapDeserializer::<_, Error>::new(
        pairs.clone().into_iter(),
    ))
    .unwrap();
    assert_eq!(to_string(&map).unwrap(), r#"{"k0":2,"k1":1}"#);
    let value = Value::deserialize(MapDeserializer::<_, Error>::new(pairs.into_iter())).unwrap();
    assert_eq!(to_string(&value).unwrap(), r#"{"k0":2,"k1":1}"#);
    let bad: Vec<(&[u8], i32)> = vec![(&[0xff, 0xfe][..], 1)];
    assert!(
        Map::<String, Value>::deserialize(MapDeserializer::<_, Error>::new(bad.into_iter()))
            .is_err()
    );
    let unit = Map::<String, Value>::deserialize(UnitDeserializer::<Error>::new()).unwrap();
    assert!(unit.is_empty());
    let error = Map::<String, Value>::deserialize(MapDeserializer::<_, Error>::new(
        vec![(1i32, 2i32)].into_iter(),
    ))
    .unwrap_err()
    .to_string();
    assert!(error.ends_with("expected a string"), "{error}");
}

/// A key type whose visitor takes only `visit_string` still deserializes from a
/// `Value`, whatever the tier of the map (0.2 handed keys over as `String`s).
#[test]
fn keys_reach_visit_string() {
    use serde::de::{Deserializer, Visitor};
    use serde::Deserialize;
    #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct OnlyString(String);
    impl<'de> Deserialize<'de> for OnlyString {
        fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            struct Only;
            // The point of the test: a visitor with only 'visit_string'.
            #[allow(clippy::serde_api_misuse)]
            impl Visitor<'_> for Only {
                type Value = OnlyString;
                fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    formatter.write_str("an owned string")
                }
                fn visit_string<E>(self, key: String) -> Result<OnlyString, E> {
                    Ok(OnlyString(key))
                }
            }
            deserializer.deserialize_string(Only)
        }
    }
    let small: BTreeMap<OnlyString, i32> = from_value(json!({"a": 1, "b": 2})).unwrap();
    assert_eq!(small.len(), 2);
    let mut object = Map::new();
    for (i, key) in numbered(2 * T).into_iter().enumerate() {
        object.insert(key, Value::from(i));
    }
    let large: BTreeMap<OnlyString, usize> = from_value(Value::Object(object)).unwrap();
    assert_eq!(large.len(), 2 * T);
}
/// Maps whose keys all share a head of a random length (so the vector tier
/// skips it in its prefixes): inserts and removals at the ends of the key
/// order shorten, lengthen and lose that head, and every lookup and the order
/// still match a `BTreeMap`, from a parsed start and from an empty one.
#[test]
fn common_head_changes_match_a_btreemap() {
    for seed in 1..80u64 {
        let mut rng = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
        let head_len = usize::try_from(rng.below(24)).unwrap();
        let head: String = "tenant/acme/users/profile_"
            .chars()
            .cycle()
            .take(head_len)
            .collect();
        let tail = |rng: &mut Rng| -> String {
            let len = usize::try_from(rng.below(13)).unwrap();
            (0..len)
                .map(|_| match rng.below(8) {
                    0 => '\0',
                    n => char::from(b'a' + u8::try_from(n).unwrap()),
                })
                .collect()
        };
        let make = |rng: &mut Rng| -> String {
            match rng.below(40) {
                // A key that shares only part of the head, or none of it.
                0 => {
                    let keep = usize::try_from(rng.below(head_len as u64 + 1)).unwrap();
                    format!("{}{}", &head[..keep], tail(rng))
                }
                // A key before or after every other: a shorter or longer head.
                1 => format!("{}~", &head[..head_len / 2]),
                2 => format!("{head}\u{1}"),
                _ => format!("{head}{}", tail(rng)),
            }
        };
        let mut map: Map<String, Value> = Map::new();
        let mut model: BTreeMap<String, i64> = BTreeMap::new();
        if seed % 2 == 0 {
            let count = usize::try_from(rng.below(200)).unwrap();
            let mut text = String::from("{");
            for i in 0..count {
                let k = make(&mut rng);
                if i > 0 {
                    text.push(',');
                }
                write!(text, "{}:{i}", to_string(&k).unwrap()).unwrap();
                model.insert(k, i64::try_from(i).unwrap());
            }
            text.push('}');
            map = if seed % 4 == 0 {
                from_str(&text).unwrap()
            } else {
                Document::parse(&text)
                    .unwrap()
                    .to_value()
                    .as_object()
                    .unwrap()
                    .clone()
            };
            assert_same(&map, &model, &format!("seed {seed} parsed"));
        }
        for step in 0..1500i64 {
            let k = make(&mut rng);
            match rng.below(6) {
                0..=2 => {
                    assert_eq!(
                        map.insert(k.clone(), Value::from(step)),
                        model.insert(k, step).map(Value::from)
                    );
                }
                3 => assert_eq!(map.remove(k.as_str()), model.remove(&k).map(Value::from)),
                4 => {
                    // The smallest or the largest key: the ends move the head.
                    let end = if step % 2 == 0 {
                        model.keys().next()
                    } else {
                        model.keys().next_back()
                    }
                    .cloned();
                    if let Some(end) = end {
                        assert_eq!(
                            map.remove(end.as_str()),
                            model.remove(&end).map(Value::from)
                        );
                    }
                }
                _ => assert_eq!(
                    map.get(k.as_str()),
                    model.get(&k).map(|&v| Value::from(v)).as_ref()
                ),
            }
            assert_eq!(map.len(), model.len());
            if step % 40 == 0 {
                assert_same(&map, &model, &format!("seed {seed} step {step}"));
                for key in model.keys() {
                    assert!(map.contains_key(key.as_str()), "seed {seed}: {key:?}");
                }
            }
        }
        assert_same(&map, &model, &format!("seed {seed} end"));
    }
}
/// A head of 9 to 16 bytes shared by every key (`x-amz-meta-`) is checked as
/// two overlapping words. A key that differs from it at any one byte, or that
/// is shorter than it, is a miss and goes before or after the entries; one that
/// has it is found, in a parsed map and in one built by `insert`.
#[test]
fn heads_between_one_and_two_words() {
    for head_len in 9..=16usize {
        let head: String = "x-amz-meta-abcdef".chars().take(head_len).collect();
        let tails = ["id", "name", "email", "zone", "a", "ab", "abcdefghijklmnop"];
        let keys: Vec<String> = tails.iter().map(|t| format!("{head}{t}")).collect();
        let order: Vec<usize> = (0..keys.len()).collect();
        let parsed: Map<String, Value> = from_str(&object_text(&keys, &order)).unwrap();
        let mut inserted = Map::new();
        for (i, key) in keys.iter().enumerate() {
            inserted.insert(key.clone(), Value::from(i as u64));
        }
        for (name, map) in [("parsed", &parsed), ("inserted", &inserted)] {
            for (i, key) in keys.iter().enumerate() {
                assert_eq!(
                    map.get(key.as_str()),
                    Some(&Value::from(i as u64)),
                    "{name}: head {head_len}, key {key:?}"
                );
                // The same key with one byte of the head changed, or cut short.
                for at in 0..head_len {
                    let mut bytes = key.clone().into_bytes();
                    bytes[at] = b'#';
                    let other = String::from_utf8(bytes).unwrap();
                    assert!(
                        map.get(other.as_str()).is_none(),
                        "{name}: head {head_len}, key {other:?}"
                    );
                    assert!(!map.contains_key(&key[..at]), "{name}: cut at {at}");
                }
            }
            assert!(map.get(format!("{head}zzz").as_str()).is_none());
            assert!(map.get(head.as_str()).is_none());
        }
        assert_eq!(parsed, inserted);
    }
}
