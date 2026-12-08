//! Reader entry points: `from_reader`, and the reader streams.
#![cfg(feature = "std")]

use std::io::{self, Read};

use blazingly_json::{
    from_reader, from_reader_with, from_slice, json_lines, json_lines_with, ErrorCategory, Limits,
    Value,
};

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

/// Returns `WouldBlock` before every successful read of at most `chunk` bytes.
struct Blocking<'a> {
    data: &'a [u8],
    chunk: usize,
    block: bool,
}

impl Read for Blocking<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.block = !self.block;
        if self.block {
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// One JSON Lines step: a value as JSON text, or an error's category, line,
/// column and byte offset.
#[derive(Debug, PartialEq)]
enum Line {
    Value(String),
    Error(ErrorCategory, usize, usize, Option<usize>),
}

fn collect_lines<R: Read>(reader: R, limits: Limits) -> Vec<Line> {
    let mut lines = json_lines_with::<_, Value>(reader, limits);
    let mut steps = Vec::new();
    loop {
        match lines.next() {
            Some(Ok(value)) => steps.push(Line::Value(blazingly_json::to_string(&value).unwrap())),
            Some(Err(error)) => {
                let (category, line, column, offset) = position(&error);
                steps.push(Line::Error(category, line, column, offset));
            }
            None => break,
        }
    }
    assert!(lines.next().is_none(), "not fused after None");
    steps
}

/// The expected JSON Lines steps, computed line by line with `from_str`.
fn expected_lines(input: &str) -> Vec<Line> {
    let mut steps = Vec::new();
    let mut offset = 0;
    let pieces: Vec<&str> = input.split('\n').collect();
    for (index, piece) in pieces.iter().enumerate() {
        let terminated = index + 1 < pieces.len();
        let line = if terminated {
            piece.strip_suffix('\r').unwrap_or(piece)
        } else {
            piece
        };
        if !line
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        {
            steps.push(match blazingly_json::from_str::<Value>(line) {
                Ok(value) => Line::Value(blazingly_json::to_string(&value).unwrap()),
                Err(error) => {
                    assert_eq!(error.line(), 1);
                    Line::Error(
                        error.category(),
                        index + 1,
                        error.column(),
                        error.byte_offset().map(|at| at + offset),
                    )
                }
            });
        }
        offset += piece.len() + 1;
    }
    steps
}

const LINES: &str = "{\"id\":1,\"name\":\"caf\u{e9} \u{1f680}\"}\r\n\n   \n[1,2,3]\nnot json\n\t{\"a\":}\n\"x\" \"y\"\n{\"deep\":{\"er\":[null,true,false,-1.5e3]}}\r\n  42  \r\n\"tail without newline\"";

#[test]
fn json_lines_parse_each_line_and_continue_after_bad_lines() {
    let expected = expected_lines(LINES);
    assert_eq!(expected.len(), 8);
    assert!(matches!(
        expected[2],
        Line::Error(ErrorCategory::Syntax, 5, _, _)
    ));
    for chunk in [1, 2, 3, 7, 64, 4096, 65536] {
        let actual = collect_lines(Chunked::new(LINES.as_bytes(), chunk), Limits::DEFAULT);
        assert_eq!(actual, expected, "chunk {chunk}");
    }
}

#[test]
fn json_lines_handle_crlf_blank_lines_and_a_last_line_without_newline() {
    let values: Vec<Value> = json_lines(&b"1\r\n\r\n \t\n[2]\r\n{\"three\":3}"[..])
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        values,
        [
            blazingly_json::json!(1),
            blazingly_json::json!([2]),
            blazingly_json::json!({"three": 3})
        ]
    );
    let none: Vec<Value> = json_lines(&b"\n\r\n  \n"[..])
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(none.is_empty());
    let mut lines = json_lines::<_, Value>(&b"1 2\n3\n"[..]);
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Syntax);
    assert_eq!(error.to_string(), "trailing characters at line 1 column 3");
    assert_eq!(lines.line_number(), 1);
    assert_eq!(lines.next().unwrap().unwrap(), blazingly_json::json!(3));
    assert_eq!(lines.line_number(), 2);
    assert!(lines.next().is_none());
}

#[test]
fn json_lines_data_errors_continue() {
    let mut lines = json_lines::<_, u8>(&b"1\n300\n\"x\"\n4\n"[..]);
    assert_eq!(lines.next().unwrap().unwrap(), 1);
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!((error.category(), error.line()), (ErrorCategory::Data, 2));
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!((error.category(), error.line()), (ErrorCategory::Data, 3));
    assert_eq!(lines.next().unwrap().unwrap(), 4);
    assert!(lines.next().is_none());
}

#[test]
fn json_lines_too_long_line_is_a_limit_error_and_fuses() {
    let limits = Limits::DEFAULT.max_input(8);
    // A complete line that is too long.
    let mut lines = json_lines_with::<_, Value>(&b"[1]\n[1,2,3,4,5]\n[6]\n"[..], limits);
    assert!(lines.next().unwrap().is_ok());
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert_eq!(
        (error.line(), error.column(), error.byte_offset()),
        (2, 1, Some(4))
    );
    assert!(lines.next().is_none());

    // A line that never ends is not buffered past the limit.
    let mut spaces = Spaces { handed_out: 0 };
    let mut lines = json_lines_with::<_, Value>(&mut spaces, limits);
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert!(lines.next().is_none());
    drop(lines);
    assert!(spaces.handed_out <= 64 * 1024, "{}", spaces.handed_out);

    // Exactly max_input bytes pass, with or without a CR.
    let ok: Vec<Value> = json_lines_with(&b"[1,2,33]\n[1,2,33]\r\n[1,2,33]"[..], limits)
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ok.len(), 3);
}

#[test]
fn json_lines_resume_after_would_block_and_retry_interrupted() {
    let input = LINES.as_bytes();
    let expected = expected_lines(LINES);
    let lines = json_lines::<_, Value>(Blocking {
        data: input,
        chunk: 5,
        block: false,
    });
    let mut actual = Vec::new();
    let mut blocked = 0;
    for step in lines {
        match step {
            Ok(value) => actual.push(Line::Value(blazingly_json::to_string(&value).unwrap())),
            Err(error) if error.is_io() => blocked += 1,
            Err(error) => {
                let (category, line, column, offset) = position(&error);
                actual.push(Line::Error(category, line, column, offset));
            }
        }
    }
    assert!(blocked > 10);
    assert_eq!(actual, expected);

    let values: Vec<Value> = json_lines(Interrupting {
        data: b"{\"a\":1}\n{\"b\":2}\n",
        interrupt: false,
    })
    .collect::<Result<_, _>>()
    .unwrap();
    assert_eq!(values.len(), 2);

    let mut lines = json_lines::<_, Value>(Failing { data: b"1\n2" });
    assert!(lines.next().unwrap().is_ok());
    let error = lines.next().unwrap().unwrap_err();
    assert!(error.is_io());
    assert!(lines.next().is_none());
}

#[test]
fn json_lines_stop_at_invalid_utf8() {
    let input = b"\"\xc3\xa9\"\n[1]\n\"bad \xff\"\n[2]\n";
    for chunk in [1, 2, 3, 4096] {
        let mut lines = json_lines::<_, Value>(Chunked::new(input, chunk));
        assert_eq!(
            lines.next().unwrap().unwrap(),
            blazingly_json::json!("\u{e9}")
        );
        assert_eq!(lines.next().unwrap().unwrap(), blazingly_json::json!([1]));
        let error = lines.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Syntax);
        assert_eq!(
            error.to_string(),
            "input is not valid UTF-8 at line 3 column 6"
        );
        assert_eq!(error.byte_offset(), Some(14));
        assert!(lines.next().is_none());
    }
    // A sequence cut off by the end of input.
    let mut lines = json_lines::<_, Value>(Chunked::new(b"1\n\"\xe2\x82", 1));
    assert!(lines.next().unwrap().is_ok());
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!((error.line(), error.column()), (2, 2));
}

#[test]
fn json_lines_into_inner_returns_the_unread_rest() {
    let input = b"1\n2\n3\n";
    let mut lines = json_lines::<_, Value>(&input[..]);
    assert!(lines.next().unwrap().is_ok());
    let (reader, rest) = lines.into_inner();
    assert_eq!(rest, b"2\n3\n");
    assert!(reader.is_empty());
}
