//! The memory a parsed or collected map keeps: an object that repeats a key
//! holds the entries that remain, not the text and slots of every repeat.
//! The counting allocator below needs `unsafe`, which the library itself
//! never uses.
#![allow(unsafe_code, clippy::cast_possible_wrap)]

use blazingly_json::{from_str, Document, Map, Value};
use std::alloc::{GlobalAlloc, Layout, System};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};

struct Counting;
static LIVE: AtomicIsize = AtomicIsize::new(0);

// SAFETY: every call is forwarded unchanged to the system allocator; the
// counter only records sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LIVE.fetch_add(layout.size() as isize, Relaxed);
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size() as isize, Relaxed);
        System.dealloc(ptr, layout);
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        LIVE.fetch_add(new_size as isize - layout.size() as isize, Relaxed);
        System.realloc(ptr, layout, new_size)
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Bytes still allocated after `f` returns its result, which is kept alive
/// until the count is read.
fn retained<T>(f: impl FnOnce() -> T) -> (isize, T) {
    let before = LIVE.load(Relaxed);
    let kept = f();
    (LIVE.load(Relaxed) - before, kept)
}

fn object_with(repeats: usize, key: &str) -> String {
    let mut text = String::from("{");
    for i in 0..repeats {
        if i > 0 {
            text.push(',');
        }
        write!(text, "\"{key}\":{i}").unwrap();
    }
    text.push('}');
    text
}

// One test: the counter is global, so parallel tests would count each other.
#[test]
fn repeated_keys_do_not_keep_their_text() {
    let long = "k".repeat(100);
    let text = object_with(10_000, &long);
    let (live, value) = retained(|| from_str::<Value>(&text).unwrap());
    assert_eq!(value.as_object().unwrap().len(), 1);
    assert!(live < 2_000, "from_str keeps {live} bytes for one entry");
    drop(value);
    let (live, value) = retained(|| Document::parse(&text).unwrap().to_value());
    assert_eq!(value.as_object().unwrap().len(), 1);
    assert!(
        live < 2_000,
        "Document::to_value keeps {live} bytes for one entry"
    );
    drop(value);

    // The same key again and again, in short form.
    let text = object_with(100_000, "a");
    let (live, value) = retained(|| from_str::<Value>(&text).unwrap());
    assert_eq!(value.as_object().unwrap().len(), 1);
    assert!(live < 2_000, "100k repeats of one key keep {live} bytes");
    drop(value);

    // Two keys that alternate: the repeats are not next to each other, so
    // they reach the sort, which gives their text back.
    let mut text = String::from("{");
    for i in 0..20_000 {
        if i > 0 {
            text.push(',');
        }
        write!(text, "\"{long}{}\":{i}", i % 2).unwrap();
    }
    text.push('}');
    let (live, value) = retained(|| from_str::<Value>(&text).unwrap());
    assert_eq!(value.as_object().unwrap().len(), 2);
    assert!(live < 4_000, "alternating repeats keep {live} bytes");
    drop(value);

    // Many small objects, each repeating a key.
    let mut text = String::from("[");
    for i in 0..1000 {
        if i > 0 {
            text.push(',');
        }
        text.push_str(&object_with(
            50,
            "a_key_of_about_forty_bytes_in_length_____",
        ));
    }
    text.push(']');
    let (live, value) = retained(|| from_str::<Value>(&text).unwrap());
    // 1000 objects of one entry: well under what 50 repeats each would hold.
    assert!(live < 600_000, "1000 objects keep {live} bytes");
    drop(value);

    // Collected pairs that repeat a key.
    let (live, map) = retained(|| {
        (0..10_000)
            .map(|i| (long.clone(), Value::from(i)))
            .collect::<Map<String, Value>>()
    });
    assert_eq!(map.len(), 1);
    assert!(live < 2_000, "collect keeps {live} bytes for one entry");
}
