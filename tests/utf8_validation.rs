//! UTF-8 validation of whole inputs, in every build.
//!
//! The optional `simdutf8` feature swaps the validator, so these cases must
//! give the same result with and without it: the accepted inputs, the error
//! kind and the byte offset of the first bad sequence all follow
//! `core::str::from_utf8`. CI runs this file in both configurations, with and
//! without `std` (the reader cases need it).

use blazingly_json::{from_slice, Deserializer, Document, Error, ErrorCategory, Value};

/// One invalid or cut-off input per kind of failure `core` reports.
const BAD_SEQUENCES: &[&[u8]] = &[
    b"\xff",
    b"\xfe",
    b"\x80",
    b"\xbf",
    b"\xc0\x80",
    b"\xc1\xbf",
    b"\xc3(",
    b"\xe0\x80\x80",
    b"\xe0\x9f\xbf",
    b"\xe2\x28\xa1",
    b"\xe2\x82(",
    b"\xed\xa0\x80",
    b"\xed\xbf\xbf",
    b"\xf0\x80\x80\x80",
    b"\xf0\x8f\xbf\xbf",
    b"\xf4\x90\x80\x80",
    b"\xf5\x80\x80\x80",
    b"\xf8\x88\x80\x80\x80",
];

/// Valid text of every width, for the accepted side and for padding.
const GOOD_TEXT: &[&str] = &[
    "a",
    "\u{e9}",
    "\u{20ac}",
    "\u{1f680}",
    "\u{10ffff}",
    "x\u{4e2d}y",
];

/// A JSON array holding one string, with `bad` inside it after `before`
/// characters of padding made of `unit`, and `after` more of it.
fn document(unit: &str, before: usize, bad: &[u8], after: usize) -> Vec<u8> {
    let mut bytes = b"[\"".to_vec();
    for _ in 0..before {
        bytes.extend_from_slice(unit.as_bytes());
    }
    bytes.extend_from_slice(bad);
    for _ in 0..after {
        bytes.extend_from_slice(unit.as_bytes());
    }
    bytes.extend_from_slice(b"\"]");
    bytes
}

/// What `core` says about `bytes`: `None` for valid text, otherwise the
/// offset of the first bad sequence.
fn expected_offset(bytes: &[u8]) -> Option<usize> {
    core::str::from_utf8(bytes)
        .err()
        .map(|error| error.valid_up_to())
}

/// Every entry point that validates a whole input, run on `bytes`.
fn parse_all(bytes: &[u8]) -> Vec<(&'static str, Result<(), Error>)> {
    vec![
        ("from_slice", from_slice::<Value>(bytes).map(drop)),
        (
            "Document::parse_slice",
            Document::parse_slice(bytes).map(drop),
        ),
        #[cfg(feature = "std")]
        (
            "from_reader",
            blazingly_json::from_reader::<_, Value>(bytes).map(drop),
        ),
    ]
}

/// Parses `bytes` with every entry point that validates a whole input and
/// checks each against `core`.
fn check(bytes: &[u8]) {
    let expected = expected_offset(bytes);
    for (api, result) in parse_all(bytes) {
        match (expected, result) {
            (None, Ok(())) => {}
            (None, Err(error)) => panic!("{api}: valid input {bytes:?} rejected: {error}"),
            (Some(_), Ok(())) => panic!("{api}: invalid input {bytes:?} accepted"),
            (Some(offset), Err(error)) => {
                // Cut off inside a character at the very end, or a bad
                // sequence: both are reported at the first bad byte, or at
                // the end of the input for a truncated value.
                let at = error.byte_offset();
                assert!(
                    at == Some(offset) || at == Some(bytes.len()),
                    "{api}: {bytes:?}: error at {at:?}, `core` says {offset}: {error}"
                );
                assert!(
                    matches!(error.category(), ErrorCategory::Syntax | ErrorCategory::Eof),
                    "{api}: {bytes:?}: {error}"
                );
            }
        }
    }
}

#[test]
fn valid_multibyte_text_is_accepted_at_every_length() {
    for text in GOOD_TEXT {
        // Lengths that straddle the 16, 32 and 64 byte blocks of a SIMD
        // validator, and a tail shorter than a block.
        for repeat in (0..200).chain([255, 256, 257, 1000, 4096]) {
            let mut bytes = b"[\"".to_vec();
            for _ in 0..repeat {
                bytes.extend_from_slice(text.as_bytes());
            }
            bytes.extend_from_slice(b"\"]");
            check(&bytes);
            let parsed: Value = from_slice(&bytes).unwrap();
            assert_eq!(parsed[0].as_str().unwrap(), text.repeat(repeat));
        }
    }
}

#[test]
fn invalid_sequences_are_reported_where_core_reports_them() {
    for bad in BAD_SEQUENCES {
        for unit in ["a", "\u{e9}", "\u{1f680}"] {
            // The bad sequence at every position of two SIMD blocks, and past
            // them.
            for before in (0..140).chain([255, 256, 257, 1000]) {
                for after in [0, 1, 70] {
                    let bytes = document(unit, before, bad, after);
                    check(&bytes);
                }
            }
        }
    }
}

#[test]
fn invalid_utf8_is_a_syntax_error_at_the_first_bad_byte() {
    let mut bytes = document("\u{e9}", 100, b"\xff", 100);
    let bad_at = 2 + 200;
    assert_eq!(expected_offset(&bytes), Some(bad_at));
    for (api, result) in parse_all(&bytes) {
        let error = result.unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Syntax, "{api}: {error}");
        assert_eq!(error.byte_offset(), Some(bad_at), "{api}: {error}");
        assert!(
            error.to_string().starts_with("input is not valid UTF-8"),
            "{api}: {error}"
        );
    }
    // The slice stream checks each string it parses, not the whole input.
    bytes.splice(0..0, *b"1 ");
    let last = Deserializer::from_slice(&bytes)
        .into_iter::<Value>()
        .last()
        .unwrap();
    assert_eq!(last.unwrap_err().category(), ErrorCategory::Syntax);
}

#[test]
fn a_character_cut_off_at_the_end_is_a_truncated_document() {
    for tail in [&b"\xc3"[..], b"\xe2\x82", b"\xf0\x9f\x98"] {
        for before in [0, 1, 63, 64, 65, 200] {
            let mut bytes = b"[\"".to_vec();
            bytes.extend(core::iter::repeat(b'a').take(before));
            bytes.extend_from_slice(tail);
            for (api, result) in parse_all(&bytes) {
                let error = result.unwrap_err();
                assert_eq!(error.category(), ErrorCategory::Eof, "{api}: {error}");
                assert_eq!(error.byte_offset(), Some(bytes.len()), "{api}: {error}");
            }
        }
    }
}

#[cfg(feature = "std")]
#[test]
fn from_reader_validates_across_read_boundaries() {
    /// Hands out `chunk` bytes per read, so characters split between reads.
    struct Chunked<'a> {
        data: &'a [u8],
        chunk: usize,
    }
    impl std::io::Read for Chunked<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.chunk.min(buf.len()).min(self.data.len());
            buf[..n].copy_from_slice(&self.data[..n]);
            self.data = &self.data[n..];
            Ok(n)
        }
    }

    let text = "\u{e9}\u{20ac}\u{1f680}".repeat(100);
    let good = format!("[\"{text}\"]");
    let bad = document("\u{20ac}", 100, b"\xe2\x28\xa1", 100);
    for chunk in [1, 2, 3, 5, 7, 63, 64, 65, 4096] {
        let value: Value = blazingly_json::from_reader(Chunked {
            data: good.as_bytes(),
            chunk,
        })
        .unwrap();
        assert_eq!(value[0].as_str().unwrap(), text);
        let error =
            blazingly_json::from_reader::<_, Value>(Chunked { data: &bad, chunk }).unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Syntax, "chunk {chunk}");
        assert_eq!(
            error.byte_offset(),
            expected_offset(&bad),
            "chunk {chunk}: {error}"
        );
    }
}
