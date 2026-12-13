//! Compile-time guarantees that the public types can cross and be shared
//! between threads. These are semver promises: removing one is a breaking
//! change. The crate has no global or thread-local state, so independent
//! parses and serializations never contend.

use blazingly_json::io::SliceWriter;
use blazingly_json::ser::{CompactFormatter, Compound, PrettyFormatter};
use blazingly_json::{
    dom::{Elements, Members},
    CanonicalBytesScanner, CanonicalScanner, Deserializer, DocValue, Document, Error,
    ErrorCategory, JsonCursor, Limits, Map, Number, RawJson, RawValue, Serializer,
    StreamDeserializer, Value,
};

fn send<T: Send + ?Sized>() {}
fn sync<T: Sync + ?Sized>() {}
fn unpin<T: Unpin + ?Sized>() {}
fn send_sync<T: Send + Sync + ?Sized>() {
    send::<T>();
    sync::<T>();
}

#[test]
fn owned_data_types_are_send_sync() {
    send_sync::<Value>();
    send_sync::<Map<String, Value>>();
    send_sync::<Number>();
    send_sync::<Error>();
    send_sync::<ErrorCategory>();
    send_sync::<Limits>();
    send_sync::<RawValue>();
    send_sync::<Box<RawValue>>();
    send_sync::<blazingly_json::value::Serializer>();
}

#[test]
fn borrowing_types_are_send_sync() {
    send_sync::<Document<'static>>();
    send_sync::<DocValue<'static>>();
    send_sync::<Elements<'static>>();
    send_sync::<Members<'static>>();
    send_sync::<RawJson<'static>>();
    send_sync::<CanonicalScanner<'static>>();
    send_sync::<CanonicalBytesScanner<'static>>();
    send_sync::<Deserializer<'static>>();
    send_sync::<JsonCursor<'static>>();
    send_sync::<StreamDeserializer<'static, Value>>();
}

// Like the other wrappers, the array stream is Send/Sync exactly when its
// reader is, whatever the item type (available without `std` too).
#[test]
fn array_stream_follows_its_reader() {
    use blazingly_json::ArrayStream;

    send_sync::<ArrayStream<&'static [u8], Value>>();
    send_sync::<ArrayStream<&'static [u8], std::rc::Rc<u8>>>();
    unpin::<ArrayStream<&'static [u8], Value>>();
}

// The writer into a caller's buffer, the layouts and the serializers built on
// them (available without `std` too).
#[test]
fn serializer_and_io_types_are_send_sync() {
    use blazingly_json::{JsonLines, ReaderStream};

    send_sync::<SliceWriter<'static>>();
    unpin::<SliceWriter<'static>>();
    send_sync::<CompactFormatter>();
    send_sync::<PrettyFormatter<'static>>();
    send_sync::<Serializer<SliceWriter<'static>>>();
    send_sync::<Serializer<Vec<u8>, PrettyFormatter<'static>>>();
    send_sync::<Compound<'static, Vec<u8>, CompactFormatter>>();
    send_sync::<JsonLines<&'static [u8], Value>>();
    send_sync::<ReaderStream<&'static [u8], Value>>();
}

#[test]
fn unpin_holds() {
    unpin::<Value>();
    unpin::<Document<'static>>();
    unpin::<Deserializer<'static>>();
    unpin::<Serializer<Vec<u8>>>();
}

// The wrappers are Send/Sync exactly when their parameters are. `T` (the
// item type) is held as `fn() -> T`, so it never restricts the stream.
#[cfg(feature = "std")]
#[test]
fn generic_wrappers_follow_their_parameters() {
    use blazingly_json::{ArrayStream, JsonLines, ReaderStream};
    use std::{fs::File, io::BufReader};

    send_sync::<JsonLines<&'static [u8], Value>>();
    send_sync::<JsonLines<Vec<u8>, Value>>();
    send_sync::<JsonLines<File, Value>>();
    send_sync::<JsonLines<BufReader<File>, Value>>();
    send_sync::<ReaderStream<&'static [u8], Value>>();
    send_sync::<ReaderStream<File, Value>>();
    send_sync::<ReaderStream<BufReader<File>, Value>>();
    send_sync::<ArrayStream<File, Value>>();
    send_sync::<ArrayStream<BufReader<File>, Value>>();
    send_sync::<Serializer<Vec<u8>>>();
    send_sync::<Serializer<File>>();
    send_sync::<Serializer<BufReader<File>>>();
    // Items need not be Send/Sync themselves.
    send_sync::<JsonLines<&'static [u8], std::rc::Rc<u8>>>();
}

#[test]
fn shared_references_work_across_threads() {
    let text = String::from(r#"{"a":[1,2,3],"b":{"c":"d"}}"#);
    let doc = Document::parse(&text).unwrap();
    let value: Value = blazingly_json::from_str(&text).unwrap();
    let limits = Limits::DEFAULT;

    std::thread::scope(|scope| {
        for _ in 0..4 {
            // &Document, &Value, and Limits (Copy) shared by all threads.
            scope.spawn(|| {
                assert_eq!(doc.root().get("a").unwrap().len(), Some(3));
                assert_eq!(value["b"]["c"], "d");
                let again: Value = blazingly_json::from_str_with(&text, limits).unwrap();
                assert_eq!(again, value);
                assert_eq!(blazingly_json::to_string(&value).unwrap(), text);
            });
        }
    });
}

#[test]
fn values_and_errors_move_between_threads() {
    let handle = std::thread::spawn(|| {
        let ok: Value = blazingly_json::from_str("[1,2,3]").unwrap();
        let err = blazingly_json::from_str::<Value>("[1,").unwrap_err();
        (ok, err)
    });
    let (ok, err) = handle.join().unwrap();
    assert_eq!(ok[2], 3);
    assert_eq!(err.category(), ErrorCategory::Eof);
}

/// Independent parses on many threads give what one thread gives: the crate
/// keeps no state between calls, so nothing can leak from one parse into
/// another.
#[test]
fn parallel_parses_match_sequential_parses() {
    let inputs: Vec<String> = (0..64)
        .map(|n: u32| {
            format!(
                r#"{{"id":{n},"name":"item {n}","tags":["a","b","\u00e9\n"],"price":{n}.25,"big":{}}}"#,
                u128::from(u64::MAX) + u128::from(n)
            )
        })
        .collect();
    let sequential: Vec<Value> = inputs
        .iter()
        .map(|text| blazingly_json::from_str(text).unwrap())
        .collect();

    std::thread::scope(|scope| {
        let handles: Vec<_> = inputs
            .chunks(8)
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|text| {
                            let value: Value = blazingly_json::from_str(text).unwrap();
                            let doc = Document::parse(text).unwrap();
                            assert_eq!(doc.to_value(), value);
                            let again = blazingly_json::to_string(&value).unwrap();
                            assert_eq!(blazingly_json::from_str::<Value>(&again).unwrap(), value);
                            value
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let parallel: Vec<Value> = handles
            .into_iter()
            .flat_map(|handle| handle.join().unwrap())
            .collect();
        assert_eq!(parallel, sequential);
    });
}

/// A JSON Lines input cut into chunks at line ends is parsed by one reader per
/// thread, and the totals are those of the whole input read by one.
#[test]
fn parallel_json_lines_chunks_match_one_reader() {
    use std::fmt::Write as _;
    let mut data = String::new();
    for n in 0..2_000 {
        writeln!(data, r#"{{"n":{n},"s":"line {n}"}}"#).unwrap();
    }
    let sum = |bytes: &[u8]| -> (usize, u64) {
        blazingly_json::json_lines::<_, Value>(bytes)
            .map(|line| line.unwrap())
            .fold((0, 0), |(count, total), value| {
                (count + 1, total + value["n"].as_u64().unwrap())
            })
    };
    let whole = sum(data.as_bytes());
    assert_eq!(whole.0, 2_000);

    let bytes = data.as_bytes();
    let parts = 7;
    let mut chunks = Vec::new();
    let mut start = 0;
    for part in 1..=parts {
        let mut end = if part == parts {
            bytes.len()
        } else {
            bytes.len() * part / parts
        };
        while end < bytes.len() && bytes[end - 1] != b'\n' {
            end += 1;
        }
        if end > start {
            chunks.push(&bytes[start..end]);
            start = end;
        }
    }
    let totals: Vec<(usize, u64)> = std::thread::scope(|scope| {
        let handles: Vec<_> = chunks
            .iter()
            .map(|chunk| scope.spawn(|| sum(chunk)))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let combined = totals
        .iter()
        .fold((0, 0), |(c, t), (count, total)| (c + count, t + total));
    assert_eq!(combined, whole);
}
