use blazingly_json::{array_from_reader, from_slice, from_str, Value};
use std::fs;
use std::path::{Path, PathBuf};

fn suite_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/json_test_suite/test_parsing")
}

fn fixtures(prefix: &str) -> Vec<(String, Vec<u8>)> {
    let mut files = fs::read_dir(suite_dir())
        .unwrap_or_else(|error| panic!("JSONTestSuite fixtures missing: {error}"))
        .map(|entry| entry.expect("fixture entry").path())
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(prefix))
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let bytes = fs::read(&path).unwrap_or_else(|error| panic!("{name}: {error}"));
            (name, bytes)
        })
        .collect()
}

fn parse(bytes: &[u8]) -> bool {
    from_slice::<Value>(bytes).is_ok()
}

#[test]
fn y_fixtures_are_accepted_by_slice_and_str() {
    let files = fixtures("y_");
    assert!(!files.is_empty(), "expected vendored y_ fixtures");
    for (name, bytes) in files {
        from_slice::<Value>(&bytes).unwrap_or_else(|error| {
            panic!("y_ fixture rejected {name}: {error}");
        });
        if let Ok(text) = std::str::from_utf8(&bytes) {
            from_str::<Value>(text).unwrap_or_else(|error| {
                panic!("y_ fixture rejected as str {name}: {error}");
            });
        }
    }
}

#[test]
fn n_fixtures_are_rejected() {
    let files = fixtures("n_");
    assert!(!files.is_empty(), "expected vendored n_ fixtures");
    for (name, bytes) in files {
        assert!(
            !parse(&bytes),
            "n_ fixture accepted {name}: {:?}",
            String::from_utf8_lossy(&bytes)
        );
    }
}

/// Implementation-defined fixtures this crate accepts as a finite JSON value.
///
/// These are huge negative exponents that underflow to zero, and integers
/// outside `i64`/`u64`, which are kept exactly as their digits (since 0.2.1)
/// instead of being rounded to a float. Overflowing magnitudes are rejected
/// instead of becoming infinity.
const I_ACCEPT: &[&str] = &[
    "i_number_double_huge_neg_exp.json",
    "i_number_real_underflow.json",
    "i_number_too_big_neg_int.json",
    "i_number_too_big_pos_int.json",
    "i_number_very_big_negative_int.json",
];

/// Implementation-defined fixtures this crate rejects.
///
/// Invalid UTF-8, incomplete/lone surrogates, a UTF-8 BOM, 500 nested arrays
/// (above the default depth of 128), and numbers that are not finite.
const I_REJECT: &[&str] = &[
    "i_number_huge_exp.json",
    "i_number_neg_int_huge_exp.json",
    "i_number_pos_double_huge_exp.json",
    "i_number_real_neg_overflow.json",
    "i_number_real_pos_overflow.json",
    "i_object_key_lone_2nd_surrogate.json",
    "i_string_1st_surrogate_but_2nd_missing.json",
    "i_string_1st_valid_surrogate_2nd_invalid.json",
    "i_string_incomplete_surrogates_escape_valid.json",
    "i_string_incomplete_surrogate_and_escape_valid.json",
    "i_string_incomplete_surrogate_pair.json",
    "i_string_invalid_lonely_surrogate.json",
    "i_string_invalid_surrogate.json",
    "i_string_invalid_utf-8.json",
    "i_string_inverted_surrogates_U+1D11E.json",
    "i_string_iso_latin_1.json",
    "i_string_lone_second_surrogate.json",
    "i_string_lone_utf8_continuation_byte.json",
    "i_string_not_in_unicode_range.json",
    "i_string_overlong_sequence_2_bytes.json",
    "i_string_overlong_sequence_6_bytes.json",
    "i_string_overlong_sequence_6_bytes_null.json",
    "i_string_truncated-utf-8.json",
    "i_string_UTF-16LE_with_BOM.json",
    "i_string_UTF-8_invalid_sequence.json",
    "i_string_utf16BE_no_BOM.json",
    "i_string_utf16LE_no_BOM.json",
    "i_string_UTF8_surrogate_U+D800.json",
    "i_structure_500_nested_arrays.json",
    "i_structure_UTF-8_BOM_empty_object.json",
];

/// The `I_REJECT` numbers that the `arbitrary_precision` feature accepts, as
/// `serde_json` does with its feature of that name: overflowing exponents are
/// kept as text instead of being rejected.
const I_ACCEPT_WITH_ARBITRARY_PRECISION: &[&str] = &[
    "i_number_huge_exp.json",
    "i_number_neg_int_huge_exp.json",
    "i_number_pos_double_huge_exp.json",
    "i_number_real_neg_overflow.json",
    "i_number_real_pos_overflow.json",
];

#[test]
fn i_fixtures_match_the_documented_policy() {
    let files = fixtures("i_");
    let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
    let mut listed = I_ACCEPT.iter().chain(I_REJECT).copied().collect::<Vec<_>>();
    listed.sort_unstable();
    let mut actual = names.clone();
    actual.sort_unstable();
    assert_eq!(
        listed, actual,
        "every i_ fixture must appear in exactly one policy list"
    );

    assert!(I_ACCEPT_WITH_ARBITRARY_PRECISION
        .iter()
        .all(|name| I_REJECT.contains(name)));

    for (name, bytes) in files {
        let accepted = parse(&bytes);
        if I_ACCEPT.contains(&name.as_str())
            || (cfg!(feature = "arbitrary_precision")
                && I_ACCEPT_WITH_ARBITRARY_PRECISION.contains(&name.as_str()))
        {
            assert!(accepted, "i_ fixture should be accepted: {name}");
        } else {
            assert!(!accepted, "i_ fixture should be rejected: {name}");
        }
    }
}

/// `from_reader` buffers and then parses like `from_slice`, so every fixture
/// gets the same result, error category and position, read in any chunk size.
#[cfg(feature = "std")]
#[test]
fn from_reader_matches_from_slice_on_every_fixture() {
    use blazingly_json::from_reader;

    for prefix in ["y_", "n_", "i_"] {
        for (name, bytes) in fixtures(prefix) {
            let expected = from_slice::<Value>(&bytes);
            for chunk in [1, 7, 4096] {
                let actual = from_reader::<_, Value>(ChunkedReader::new(&bytes, chunk));
                match (&expected, actual) {
                    (Ok(expected), Ok(actual)) => assert_eq!(expected, &actual, "{name}"),
                    (Err(expected), Err(actual)) => assert_eq!(
                        (
                            expected.category(),
                            expected.line(),
                            expected.column(),
                            expected.byte_offset()
                        ),
                        (
                            actual.category(),
                            actual.line(),
                            actual.column(),
                            actual.byte_offset()
                        ),
                        "{name}"
                    ),
                    (expected, actual) => panic!("{name}: slice {expected:?}, reader {actual:?}"),
                }
            }
        }
    }
}

/// A reader that hands out at most `chunk` bytes per call.
#[cfg(feature = "std")]
struct ChunkedReader<'a> {
    data: &'a [u8],
    chunk: usize,
}

#[cfg(feature = "std")]
impl<'a> ChunkedReader<'a> {
    fn new(data: &'a [u8], chunk: usize) -> Self {
        Self { data, chunk }
    }
}

#[cfg(feature = "std")]
impl std::io::Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// A stream step: a value as JSON text, or the first error's category, line,
/// column, offset and message; each with the stream's `byte_offset` after it.
#[cfg(feature = "std")]
type StreamStep = (
    Result<
        String,
        (
            blazingly_json::ErrorCategory,
            usize,
            usize,
            Option<usize>,
            String,
        ),
    >,
    usize,
);

#[cfg(feature = "std")]
trait ValueStream: Iterator<Item = blazingly_json::Result<Value>> {
    fn offset(&self) -> usize;
}

#[cfg(feature = "std")]
impl ValueStream for blazingly_json::StreamDeserializer<'_, Value> {
    fn offset(&self) -> usize {
        self.byte_offset()
    }
}

#[cfg(feature = "std")]
impl<R: std::io::Read> ValueStream for blazingly_json::ReaderStream<R, Value> {
    fn offset(&self) -> usize {
        self.byte_offset()
    }
}

/// Steps up to and including the first error.
#[cfg(feature = "std")]
fn stream_steps(mut stream: impl ValueStream) -> Vec<StreamStep> {
    let mut steps = Vec::new();
    while let Some(step) = stream.next() {
        match step {
            Ok(value) => steps.push((
                Ok(blazingly_json::to_string(&value).unwrap()),
                stream.offset(),
            )),
            Err(error) => {
                steps.push((
                    Err((
                        error.category(),
                        error.line(),
                        error.column(),
                        error.byte_offset(),
                        error.to_string(),
                    )),
                    stream.offset(),
                ));
                break;
            }
        }
    }
    steps.push((Ok(String::from("<end>")), stream.offset()));
    steps
}

/// The reader stream gives the slice stream's values, first error and
/// offsets on every fixture, and on all y_ fixtures in one stream, read in
/// any chunk size. On input that is not UTF-8 it behaves as on the valid
/// prefix, except that it ends with a UTF-8 error at the first invalid byte
/// where it needs to read past that prefix.
#[cfg(feature = "std")]
#[test]
fn reader_stream_matches_the_slice_stream_on_every_fixture() {
    use blazingly_json::{stream_from_reader, Deserializer, ErrorCategory};

    let mut inputs = Vec::new();
    let mut all_y = Vec::new();
    for prefix in ["y_", "n_", "i_"] {
        for (name, bytes) in fixtures(prefix) {
            if prefix == "y_" && std::str::from_utf8(&bytes).is_ok() {
                all_y.extend_from_slice(&bytes);
                all_y.extend_from_slice(if all_y.len() % 2 == 0 { b"\n" } else { b" \t " });
            }
            inputs.push((name, bytes));
        }
    }
    inputs.push((String::from("all y_ fixtures"), all_y));
    for (name, bytes) in inputs {
        let valid = std::str::from_utf8(&bytes).map_or_else(|error| error.valid_up_to(), str::len);
        let expected = stream_steps(Deserializer::from_slice(&bytes[..valid]).into_iter::<Value>());
        for chunk in [1, 7, 4096] {
            let actual = stream_steps(stream_from_reader::<_, Value>(ChunkedReader::new(
                &bytes, chunk,
            )));
            if valid == bytes.len() {
                assert_eq!(actual, expected, "{name}, chunk {chunk}");
                continue;
            }
            // Drop the end marker; the step before it must be an error.
            let (last, before) = actual[..actual.len() - 1].split_last().unwrap();
            assert!(last.0.is_err(), "{name}: {last:?}");
            assert_eq!(before, &expected[..before.len()], "{name}");
            let at_invalid = matches!(
                &last.0,
                Err((ErrorCategory::Syntax, _, _, Some(at), _)) if *at == valid
            );
            assert!(
                at_invalid || expected.get(before.len()) == Some(last),
                "{name}: {last:?}"
            );
        }
    }
}

/// A reader that hands out at most `chunk` bytes per call.
struct Chunked<'a> {
    data: &'a [u8],
    chunk: usize,
}

impl blazingly_json::io::Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> blazingly_json::io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// The array stream returns the elements and the first error of
/// `from_slice::<Vec<Value>>`, whatever the read sizes (UTF-8 input; for
/// other input only that it ends in an error without panicking).
fn assert_array_stream(name: &str, bytes: &[u8]) {
    let expected = from_slice::<Vec<Value>>(bytes);
    for chunk in [1, 5, usize::MAX] {
        let mut values = Vec::new();
        let mut failure = None;
        for item in array_from_reader::<_, Value>(Chunked { data: bytes, chunk }) {
            match item {
                Ok(value) => values.push(value),
                Err(error) => failure = Some(error),
            }
        }
        if std::str::from_utf8(bytes).is_err() {
            // The stream reports the first error in document order; from_slice
            // reports the bad byte first.
            assert!(failure.is_some() || expected.is_ok(), "{name}");
            continue;
        }
        match (&expected, failure) {
            (Ok(expected), None) => assert_eq!(&values, expected, "{name} chunk {chunk}"),
            (Err(expected), Some(error)) => assert_eq!(
                (
                    error.category(),
                    error.line(),
                    error.column(),
                    error.byte_offset()
                ),
                (
                    expected.category(),
                    expected.line(),
                    expected.column(),
                    expected.byte_offset()
                ),
                "{name} chunk {chunk}: {error} vs {expected}"
            ),
            (expected, failure) => {
                panic!("{name} chunk {chunk}: slice {expected:?}, array stream {failure:?}")
            }
        }
    }
}

#[test]
fn array_stream_matches_vec_on_the_suite() {
    let mut checked = 0;
    for prefix in ["y_", "n_", "i_"] {
        for (name, bytes) in fixtures(prefix) {
            // As they are: a top-level array streams, anything else is the
            // same "not an array" error as for `Vec<Value>`.
            assert_array_stream(&name, &bytes);
            // As the element of an array, and as two elements.
            let mut one = b"[".to_vec();
            one.extend_from_slice(&bytes);
            one.push(b']');
            assert_array_stream(&format!("[{name}]"), &one);
            if prefix == "y_" {
                let mut two = b"[".to_vec();
                two.extend_from_slice(&bytes);
                two.push(b',');
                two.extend_from_slice(&bytes);
                two.push(b']');
                assert_array_stream(&format!("[{name},{name}]"), &two);
            }
            checked += 1;
        }
    }
    assert!(checked > 300, "only {checked} fixtures");
}
