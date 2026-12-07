//! Reader entry points: `from_reader`, and the reader streams.
#![cfg(feature = "std")]

use std::io::{self, Read};

use blazingly_json::{from_reader, from_reader_with, from_slice, ErrorCategory, Limits, Value};

/// Error fields compared between entry points.
fn position(error: &blazingly_json::Error) -> (ErrorCategory, usize, usize, Option<usize>) {
    (
        error.category(),
        error.line(),
        error.column(),
        error.byte_offset(),
    )
}

/// A reader that hands out at most `chunk` bytes per call and counts them.
struct Chunked<'a> {
    data: &'a [u8],
    chunk: usize,
    handed_out: usize,
}

impl<'a> Chunked<'a> {
    fn new(data: &'a [u8], chunk: usize) -> Self {
        Self {
            data,
            chunk,
            handed_out: 0,
        }
    }
}

impl Read for Chunked<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        self.handed_out += n;
        Ok(n)
    }
}

/// An endless reader of spaces.
struct Spaces {
    handed_out: usize,
}

impl Read for Spaces {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        buf.fill(b' ');
        self.handed_out += buf.len();
        Ok(buf.len())
    }
}

/// Fails with `Interrupted` before every successful read.
struct Interrupting<'a> {
    data: &'a [u8],
    interrupt: bool,
}

impl Read for Interrupting<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.interrupt = !self.interrupt;
        if self.interrupt {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let n = 3.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Returns its data, then fails.
struct Failing<'a> {
    data: &'a [u8],
}

impl Read for Failing<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.data.is_empty() {
            return Err(io::Error::other("disk on fire"));
        }
        let n = buf.len().min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

const CORPUS: &[&str] = &[
    "",
    " ",
    "null",
    "true",
    "nul",
    "01",
    "1.",
    "-",
    "[1,]",
    "[1,",
    "[",
    "{\"a\" 1}",
    "{\"a\":1,}",
    "\"unterminated",
    "\"control\ncharacter\"",
    "\"\\x\"",
    "\"\\ud800\"",
    "null true",
    "1 2",
    "{}{}",
    "[1,2,3]\n\n  ",
    "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\",\"params\":{}}",
    "{\"a\":[null,true,false,1,-2,3.5,\"x\"],\"b\":{\"c\":\"d\"}}",
    "\"surrogate \\ud83d\\ude80 \u{20ac}\"",
    "[1,\n2,\n3 x]",
];

fn medium() -> Vec<u8> {
    std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/data/medium.json"
    ))
    .unwrap()
}

fn assert_reader_matches_slice(input: &[u8], chunk: usize) {
    let expected = from_slice::<Value>(input);
    let actual = from_reader::<_, Value>(Chunked::new(input, chunk));
    match (expected, actual) {
        (Ok(expected), Ok(actual)) => assert_eq!(expected, actual),
        (Err(expected), Err(actual)) => {
            assert_eq!(position(&expected), position(&actual), "{input:?}");
            assert_eq!(expected.to_string(), actual.to_string());
        }
        (expected, actual) => panic!("{input:?}: slice {expected:?}, reader {actual:?}"),
    }
}

#[test]
fn from_reader_matches_from_slice() {
    for input in CORPUS {
        for chunk in [1, 3, 4096] {
            assert_reader_matches_slice(input.as_bytes(), chunk);
        }
    }
    for input in [&b"\"\xff\""[..], b"[1, \"\xc3\"]", b"\xef\xbb\xbf{}"] {
        assert_reader_matches_slice(input, 1);
    }
    let medium = medium();
    for chunk in [1, 7, 65536] {
        assert_reader_matches_slice(&medium, chunk);
    }
}

#[test]
fn from_reader_matches_serde_json_categories() {
    for input in CORPUS {
        let ours = from_reader::<_, Value>(input.as_bytes());
        let theirs = serde_json::from_reader::<_, serde_json::Value>(input.as_bytes());
        match (ours, theirs) {
            (Ok(ours), Ok(theirs)) => assert_eq!(ours, blazingly_json::to_value(&theirs).unwrap()),
            (Err(ours), Err(theirs)) => {
                let theirs = match theirs.classify() {
                    serde_json::error::Category::Syntax => ErrorCategory::Syntax,
                    serde_json::error::Category::Eof => ErrorCategory::Eof,
                    serde_json::error::Category::Data => ErrorCategory::Data,
                    serde_json::error::Category::Io => ErrorCategory::Io,
                };
                // Truncated scalars and strings are Syntax here, Eof in
                // serde_json (design finding 0.1).
                let known_gap =
                    ours.category() == ErrorCategory::Syntax && theirs == ErrorCategory::Eof;
                assert!(
                    ours.category() == theirs || known_gap,
                    "{input:?}: {ours} vs {theirs:?}"
                );
            }
            (ours, theirs) => panic!("{input:?}: ours {ours:?}, serde_json {theirs:?}"),
        }
    }
}

#[test]
fn from_reader_bounds_reading_by_max_input() {
    let mut spaces = Spaces { handed_out: 0 };
    let error =
        from_reader_with::<_, Value>(&mut spaces, Limits::DEFAULT.max_input(100)).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert_eq!(
        (error.line(), error.column(), error.byte_offset()),
        (1, 1, Some(0))
    );
    assert!(spaces.handed_out <= 101, "{}", spaces.handed_out);

    // The same limit as from_slice_with: exactly max_input bytes pass.
    let input = b"[1, 2, 3]";
    let mut reader = Chunked::new(input, 2);
    let value: Value =
        from_reader_with(&mut reader, Limits::DEFAULT.max_input(input.len())).unwrap();
    assert_eq!(value, blazingly_json::json!([1, 2, 3]));
    let error = from_reader_with::<_, Value>(
        Chunked::new(input, 2),
        Limits::DEFAULT.max_input(input.len() - 1),
    )
    .unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
}

#[test]
fn from_reader_retries_interrupted_and_reports_io_errors() {
    let value: Value = from_reader(Interrupting {
        data: b"{\"a\":[1,2,3]}",
        interrupt: false,
    })
    .unwrap();
    assert_eq!(value, blazingly_json::json!({"a": [1, 2, 3]}));

    let error = from_reader::<_, Value>(Failing { data: b"[1," }).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Io);
    assert!(error.is_io());
    assert_eq!(error.to_string(), "disk on fire");
}

#[test]
fn from_reader_deserializes_owned_types() {
    #[derive(serde::Deserialize, Debug, PartialEq)]
    struct Call {
        method: String,
        id: u64,
    }
    let call: Call = from_reader(&b"{\"method\":\"ping\",\"id\":7}"[..]).unwrap();
    assert_eq!(
        call,
        Call {
            method: "ping".into(),
            id: 7
        }
    );
    let error = from_reader::<_, Call>(&b"{\"method\":\"ping\"}"[..]).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
}
