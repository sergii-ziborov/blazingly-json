use blazingly_json::{from_slice, from_str, Value};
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
/// These are huge negative exponents that underflow to zero. Oversized integers
/// and overflowing magnitudes are rejected instead of becoming infinity.
const I_ACCEPT: &[&str] = &[
    "i_number_double_huge_neg_exp.json",
    "i_number_real_underflow.json",
];

/// Implementation-defined fixtures this crate rejects.
///
/// Invalid UTF-8, incomplete/lone surrogates, a UTF-8 BOM, 500 nested arrays
/// (above the default depth of 128), and numbers that are not finite.
const I_REJECT: &[&str] = &[
    "i_number_huge_exp.json",
    "i_number_too_big_neg_int.json",
    "i_number_too_big_pos_int.json",
    "i_number_very_big_negative_int.json",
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

    for (name, bytes) in files {
        let accepted = parse(&bytes);
        if I_ACCEPT.contains(&name.as_str()) {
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
