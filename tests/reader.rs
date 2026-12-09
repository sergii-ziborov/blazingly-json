//! Reader entry points: `from_reader`, and the reader streams.
#![cfg(feature = "std")]

use std::io::{self, Read};

use blazingly_json::{
    from_reader, from_reader_with, from_slice, json_lines, json_lines_with, stream_from_reader,
    stream_from_reader_with, Deserializer, ErrorCategory, Limits, Value,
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
                assert_eq!(ours.category(), theirs, "{input:?}: {ours} vs {theirs:?}");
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
    assert_eq!(none.len(), 0);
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
    // A sequence cut off by the end of input ends the last line inside a
    // string: a truncated value, located at the end of the input.
    let mut lines = json_lines::<_, Value>(Chunked::new(b"1\n\"\xe2\x82", 1));
    assert!(lines.next().unwrap().is_ok());
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Eof);
    assert_eq!((error.line(), error.column()), (2, 4));
    assert_eq!(error.byte_offset(), Some(5));
    assert!(lines.next().is_none());
    // After a complete value it is still invalid UTF-8.
    let mut lines = json_lines::<_, Value>(Chunked::new(b"1\n\"x\" \xe2\x82", 1));
    assert!(lines.next().unwrap().is_ok());
    let error = lines.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Syntax);
    assert_eq!((error.line(), error.column()), (2, 5));
}

#[test]
fn json_lines_into_inner_returns_the_unread_rest() {
    let input = b"1\n2\n3\n";
    let mut lines = json_lines::<_, Value>(&input[..]);
    assert!(lines.next().unwrap().is_ok());
    let (reader, rest) = lines.into_inner();
    assert_eq!(rest, b"2\n3\n");
    assert_eq!(reader.len(), 0);
}

// ---------------------------------------------------------------------------
// ReaderStream

/// One step of a value stream: a value as JSON text with the stream's
/// `byte_offset` after it, the first error (category, line, column, offset,
/// message) with the stream's `byte_offset`, or the end.
#[derive(Debug, PartialEq)]
enum Step {
    Value(String, usize),
    Error(ErrorCategory, usize, usize, Option<usize>, String, usize),
    End(usize),
}

fn error_step(error: &blazingly_json::Error, offset: usize) -> Step {
    Step::Error(
        error.category(),
        error.line(),
        error.column(),
        error.byte_offset(),
        error.to_string(),
        offset,
    )
}

/// The slice stream's steps, which the reader stream must reproduce.
fn slice_steps(input: &[u8]) -> Vec<Step> {
    let mut stream = Deserializer::from_slice(input).into_iter::<Value>();
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(
                blazingly_json::to_string(&value).unwrap(),
                stream.byte_offset(),
            )),
            Some(Err(error)) => {
                steps.push(error_step(&error, stream.byte_offset()));
                assert!(stream.next().is_none());
                return steps;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                return steps;
            }
        }
    }
}

fn reader_steps_with<R: Read>(reader: R, limits: Limits) -> Vec<Step> {
    let mut stream = stream_from_reader_with::<_, Value>(reader, limits);
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(
                blazingly_json::to_string(&value).unwrap(),
                stream.byte_offset(),
            )),
            Some(Err(error)) if error.is_io() => {
                assert_eq!(
                    error.to_string(),
                    io::Error::from(io::ErrorKind::WouldBlock).to_string()
                );
            }
            Some(Err(error)) => {
                steps.push(error_step(&error, stream.byte_offset()));
                assert!(stream.next().is_none(), "not fused after an error");
                assert!(stream.next().is_none(), "not fused after an error");
                return steps;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                assert!(stream.next().is_none(), "not fused after None");
                return steps;
            }
        }
    }
}

fn reader_steps<R: Read>(reader: R) -> Vec<Step> {
    reader_steps_with(reader, Limits::DEFAULT)
}

/// Multi-value inputs: the `serde_json` stream probe table and more.
const STREAMS: &[&str] = &[
    "1 2",
    "{}{}",
    "[1][2]",
    "12a",
    "1[2]",
    "1,2",
    "\"a\"\"b\"",
    "truefalse",
    "true false",
    " ",
    "",
    "{\"a\":1}\n{\"a\":",
    "1 x 2",
    "nul",
    "1 tru",
    "{\"a\":1}\n\"ab",
    "[1] 1.",
    "[1,2]\n  {\"b\":[true,null]}\r\n\t\"s\"  -0.5e3 ",
    "1}",
    "[1]]",
    "null:",
    "\"x\" , 1",
    "{\"a\":1}\n\n  [1,]",
    "1 2 3\n4 5 6\n7 8 x",
    "{\"a\":\"}]\\\"[{\"} [\"\\\\\"] \"\\\\\" \"\\\"\"",
    "[[[[[]]]]] {\"a\":{\"b\":{\"c\":[{}]}}}",
    "-0 0.5e-3 1E+2 12345678901234567890 -1.5",
    "\"caf\u{e9} \u{1f680} \u{20ac}\" [\"\u{10ffff}\"] {\"\u{e9}\":\"\u{4e2d}\"}",
    "\"\\ud83d\\ude80\" \"\\u00e9\"",
    "[1,\n2,\n3 x]",
    "{\"a\" 1}",
    "\"control\ncharacter\"",
    "\"unterminated",
    "[1, \"two\" , {\"three\": [3, 3.0, -3e0]}]  \n\n\n  \"next\"   \t",
];

fn stream_inputs() -> Vec<Vec<u8>> {
    let mut inputs: Vec<Vec<u8>> = STREAMS.iter().map(|s| s.as_bytes().to_vec()).collect();
    inputs.extend(CORPUS.iter().map(|s| s.as_bytes().to_vec()));
    let medium = medium();
    let mut three = Vec::new();
    for separator in [&b"\n"[..], b" ", b"\r\n\t"] {
        three.extend_from_slice(&medium);
        three.extend_from_slice(separator);
    }
    inputs.push(three);
    let mut numbers = String::new();
    for index in 0..3000 {
        numbers.push_str(&(index * 7919).to_string());
        numbers.push(if index % 3 == 0 { '\n' } else { ' ' });
        numbers.push_str("[\"x\",{\"y\":true}]");
    }
    inputs.push(numbers.into_bytes());
    inputs
}

#[test]
fn reader_stream_matches_the_slice_stream_in_any_chunking() {
    for input in stream_inputs() {
        let expected = slice_steps(&input);
        let chunks: &[usize] = if input.len() > 10_000 {
            &[1, 7, 4096, 65536]
        } else {
            &[1, 2, 3, 7, 64, 4096, 65536]
        };
        for &chunk in chunks {
            let actual = reader_steps(Chunked::new(&input, chunk));
            assert_eq!(
                actual,
                expected,
                "chunk {chunk}: {:?}",
                String::from_utf8_lossy(&input[..input.len().min(200)])
            );
        }
    }
}

/// With `arbitrary_precision` a float keeps its text (`-0.5e3`), where
/// `serde_json` without that feature writes `-500.0`: compare the values in
/// `serde_json`'s spelling.
fn in_serde_json_spelling(steps: Vec<Step>) -> Vec<Step> {
    if !cfg!(feature = "arbitrary_precision") {
        return steps;
    }
    steps
        .into_iter()
        .map(|step| match step {
            Step::Value(text, offset) => {
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                Step::Value(blazingly_json::to_string(&value).unwrap(), offset)
            }
            other => other,
        })
        .collect()
}

/// `serde_json`'s reader stream, up to and including its first error.
fn serde_json_steps(input: &[u8], chunk: usize) -> Vec<Step> {
    let mut stream = serde_json::Deserializer::from_reader(Chunked::new(input, chunk))
        .into_iter::<serde_json::Value>();
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(
                blazingly_json::to_string(&value).unwrap(),
                stream.byte_offset(),
            )),
            Some(Err(error)) => {
                let category = match error.classify() {
                    serde_json::error::Category::Io => ErrorCategory::Io,
                    serde_json::error::Category::Syntax => ErrorCategory::Syntax,
                    serde_json::error::Category::Data => ErrorCategory::Data,
                    serde_json::error::Category::Eof => ErrorCategory::Eof,
                };
                steps.push(Step::Error(
                    category,
                    error.line(),
                    error.column(),
                    None,
                    String::new(),
                    stream.byte_offset(),
                ));
                return steps;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                return steps;
            }
        }
    }
}

#[test]
fn reader_stream_matches_serde_json_stream_from_reader() {
    // A raw control character in a string is reported at the string here and
    // at the character in serde_json: a single-value difference, not a stream
    // one (the slice-stream differential covers this input).
    for input in STREAMS
        .iter()
        .filter(|input| !input.contains("\ncharacter"))
    {
        for chunk in [1, 3, 4096] {
            let ours = in_serde_json_spelling(reader_steps(Chunked::new(input.as_bytes(), chunk)));
            let theirs = serde_json_steps(input.as_bytes(), chunk);
            assert_eq!(ours.len(), theirs.len(), "{input:?}");
            assert_eq!(
                ours[..ours.len() - 1],
                theirs[..theirs.len() - 1],
                "{input:?}"
            );
            match (ours.last().unwrap(), theirs.last().unwrap()) {
                (Step::End(ours), Step::End(theirs)) => assert_eq!(ours, theirs, "{input:?}"),
                (
                    Step::Error(category, line, column, _, _, offset),
                    Step::Error(their_category, their_line, their_column, _, _, their_offset),
                ) => {
                    assert_eq!(line, their_line, "{input:?}");
                    assert_eq!(offset, their_offset, "{input:?}");
                    if *their_category == ErrorCategory::Eof {
                        // An end-of-input column is one past serde_json's.
                        assert_eq!(*category, ErrorCategory::Eof, "{input:?}");
                    } else {
                        assert_eq!(
                            (category, column),
                            (their_category, their_column),
                            "{input:?}"
                        );
                    }
                }
                other => panic!("{input:?}: {other:?}"),
            }
        }
    }
}

/// An endless reader of one byte.
struct Endless {
    byte: u8,
    handed_out: usize,
}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        buf.fill(self.byte);
        self.handed_out += buf.len();
        Ok(buf.len())
    }
}

/// Reads `data[..split]` first, then the rest in one piece.
struct SplitAt<'a> {
    data: &'a [u8],
    split: usize,
}

impl Read for SplitAt<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = if self.split > 0 {
            self.split
        } else {
            self.data.len()
        }
        .min(buf.len())
        .min(self.data.len());
        self.split = self.split.saturating_sub(n);
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

#[test]
fn reader_stream_handles_utf8_split_at_every_position() {
    let input = "\"caf\u{e9}\" [\"\u{1f680}\u{20ac}\",\"\u{10ffff}x\"] {\"\u{e9}\u{4e2d}\":\"\u{1f600}\"} 7 \"\u{e9}\"";
    let expected = slice_steps(input.as_bytes());
    assert_eq!(expected.len(), 6);
    for split in 0..=input.len() {
        let actual = reader_steps(SplitAt {
            data: input.as_bytes(),
            split,
        });
        assert_eq!(actual, expected, "split at {split}");
    }
}

#[test]
fn reader_stream_prefixes_match_the_slice_stream() {
    let document =
        "{\"a\":[1,\"x\u{e9}\",true,{\"b\":null}]} [null, -12.5e3]\n\"str\\\"ing\" 123 false {}";
    for end in 0..document.len() {
        if !document.is_char_boundary(end) {
            continue;
        }
        let prefix = &document.as_bytes()[..end];
        let expected = slice_steps(prefix);
        let actual = reader_steps(Chunked::new(prefix, 1));
        assert_eq!(actual, expected, "{:?}", &document[..end]);
        if let Some(Step::Error(category, ..)) = actual.last() {
            assert_eq!(*category, ErrorCategory::Eof, "{:?}", &document[..end]);
        }
    }
}

#[test]
fn reader_stream_applies_max_input_per_value() {
    let limits = Limits::DEFAULT.max_input(8);
    let input = b"[1] [1,2,3,4,5] [6]";
    for chunk in [1, 3, 4096] {
        let mut stream = stream_from_reader_with::<_, Value>(Chunked::new(input, chunk), limits);
        assert!(stream.next().unwrap().is_ok());
        let error = stream.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Limit);
        assert_eq!(
            (error.line(), error.column(), error.byte_offset()),
            (1, 5, Some(4))
        );
        assert_eq!(stream.byte_offset(), 4);
        assert!(stream.next().is_none());
    }

    // Values of exactly max_input bytes pass, many per read.
    let input = "12345678 [1,2,33] \"123456\"{\"a\":11} 87654321";
    for chunk in [1, 2, 5, 4096] {
        let values: Vec<Value> =
            stream_from_reader_with(Chunked::new(input.as_bytes(), chunk), limits)
                .collect::<Result<_, _>>()
                .unwrap();
        assert_eq!(values.len(), 5);
    }
    let mut stream = stream_from_reader_with::<_, Value>(Chunked::new(b"1 123456789", 2), limits);
    assert!(stream.next().unwrap().is_ok());
    assert_eq!(
        stream.next().unwrap().unwrap_err().category(),
        ErrorCategory::Limit
    );

    // A value that never ends is not buffered without bound.
    for byte in *b"[1x" {
        let mut endless = Endless {
            byte,
            handed_out: 0,
        };
        let limits = Limits::DEFAULT.max_input(100_000);
        let mut stream = stream_from_reader_with::<_, Value>(&mut endless, limits);
        let error = stream.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Limit);
        assert!(stream.next().is_none());
        drop(stream);
        assert!(endless.handed_out <= 300_000, "{}", endless.handed_out);
    }
}

#[test]
fn reader_stream_resumes_after_would_block_and_retries_interrupted() {
    for input in STREAMS {
        let expected = slice_steps(input.as_bytes());
        let actual = reader_steps(Blocking {
            data: input.as_bytes(),
            chunk: 2,
            block: false,
        });
        assert_eq!(actual, expected, "{input:?}");
        let actual = reader_steps(Interrupting {
            data: input.as_bytes(),
            interrupt: false,
        });
        assert_eq!(actual, expected, "{input:?}");
    }

    let mut stream = stream_from_reader::<_, Value>(Failing { data: b"1 [2" });
    assert_eq!(stream.next().unwrap().unwrap(), blazingly_json::json!(1));
    let error = stream.next().unwrap().unwrap_err();
    assert!(error.is_io());
    assert_eq!(error.category(), ErrorCategory::Io);
    assert!(stream.next().is_none());
}

#[test]
fn reader_stream_stops_at_invalid_utf8() {
    let input = b"[1] \"\xc3\xa9\" \"bad \xff\" [2]";
    for chunk in [1, 2, 3, 4096] {
        let mut stream = stream_from_reader::<_, Value>(Chunked::new(input, chunk));
        assert_eq!(stream.next().unwrap().unwrap(), blazingly_json::json!([1]));
        assert_eq!(
            stream.next().unwrap().unwrap(),
            blazingly_json::json!("\u{e9}")
        );
        let error = stream.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Syntax);
        assert_eq!(
            error.to_string(),
            "input is not valid UTF-8 at line 1 column 15"
        );
        assert_eq!(error.byte_offset(), Some(14));
        assert_eq!(stream.byte_offset(), 9);
        assert!(stream.next().is_none());
    }
    for (input, values, offset) in [
        (&b"1\xff"[..], 0, 1),
        (b"[1]\xff", 1, 3),
        (b"[1]\n \xff", 1, 5),
        (b"[1] [2, \xff]", 1, 8),
    ] {
        for chunk in [1, 4096] {
            let mut stream = stream_from_reader::<_, Value>(Chunked::new(input, chunk));
            for _ in 0..values {
                assert!(stream.next().unwrap().is_ok());
            }
            let error = stream.next().unwrap().unwrap_err();
            assert_eq!(error.category(), ErrorCategory::Syntax, "{input:?}");
            assert_eq!(error.byte_offset(), Some(offset), "{input:?}");
            assert!(stream.next().is_none());
        }
    }
    // A string cut off inside a character is a truncated value (`Eof`), located
    // at the end of the input like the slice entry points do.
    let input = b"[1] \"\xe2\x82";
    for chunk in [1, 4096] {
        let mut stream = stream_from_reader::<_, Value>(Chunked::new(input, chunk));
        assert!(stream.next().unwrap().is_ok());
        let error = stream.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Eof);
        assert_eq!(error.byte_offset(), Some(input.len()));
        assert_eq!((error.line(), error.column()), (1, input.len() + 1));
        assert!(stream.next().is_none());
    }
    // The input the stream fuzz target first failed on: the slice stream over
    // the valid prefix ends at offset 1, the reader stream past the cut byte.
    let input = b"\"\xc3";
    let slice = Deserializer::from_slice(&input[..1])
        .into_iter::<Value>()
        .next()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        (slice.category(), slice.byte_offset()),
        (ErrorCategory::Eof, Some(1))
    );
    for chunk in [1, 4096] {
        let mut stream = stream_from_reader::<_, Value>(Chunked::new(input, chunk));
        let error = stream.next().unwrap().unwrap_err();
        assert_eq!(error.category(), ErrorCategory::Eof);
        assert_eq!(error.byte_offset(), Some(2));
        assert_eq!((error.line(), error.column()), (1, 3));
        assert_eq!(stream.byte_offset(), 0);
        assert!(stream.next().is_none());
    }
}

#[test]
fn reader_stream_into_inner_returns_the_unconsumed_bytes() {
    let mut stream = stream_from_reader::<_, Value>(&b"1 [2] {\"three\":3}"[..]);
    assert!(stream.next().unwrap().is_ok());
    assert!(stream.next().unwrap().is_ok());
    assert_eq!(stream.get_ref().len(), 0);
    let (reader, rest) = stream.into_inner();
    assert_eq!(reader.len(), 0);
    assert_eq!(rest, b" {\"three\":3}");

    // Bytes after invalid UTF-8 are kept as they were read.
    let mut stream = stream_from_reader::<_, Value>(Chunked::new(b"[1] \"\xff\" 2", 4096));
    assert!(stream.next().unwrap().is_ok());
    assert!(stream.next().unwrap().is_err());
    assert_eq!(stream.into_inner().1, b"\"\xff\" 2");
}

#[test]
fn reader_stream_deserializes_owned_types() {
    #[derive(serde::Deserialize, Debug)]
    struct Call {
        method: String,
        params: Box<blazingly_json::RawValue>,
    }
    let input =
        b"{\"method\":\"a\",\"params\":[1, 2]}\n{\"method\":\"b\",\"params\":{\"x\":\"y\"}}\n";
    for chunk in [1, 5, 4096] {
        let calls: Vec<Call> = stream_from_reader(Chunked::new(input, chunk))
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].params.get(), "[1, 2]");
        assert_eq!(calls[1].method, "b");
    }
    let mut stream = stream_from_reader::<_, Call>(&b"{\"method\":\"a\"} {}"[..]);
    let error = stream.next().unwrap().unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Data);
    assert!(stream.next().is_none());
}

/// Many small values must stream in linear time: no per-value error is
/// built and the buffer is compacted, not rescanned.
#[test]
fn reader_stream_is_linear_in_the_number_of_values() {
    let mut input = String::new();
    for index in 0..200_000u64 {
        input.push_str(&index.to_string());
        input.push('\n');
    }
    for chunk in [4096, 65536] {
        let count = stream_from_reader::<_, u64>(Chunked::new(input.as_bytes(), chunk))
            .map(Result::unwrap)
            .count();
        assert_eq!(count, 200_000);
    }
}

#[test]
fn streams_and_document_iterators_are_debug_without_debug_items() {
    struct Opaque;
    impl<'de> serde::Deserialize<'de> for Opaque {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            serde::de::IgnoredAny::deserialize(deserializer).map(|_| Self)
        }
    }
    let stream = Deserializer::from_slice(b"1 2").into_iter::<Opaque>();
    assert!(format!("{stream:?}").starts_with("StreamDeserializer"));
    let lines = json_lines::<_, Opaque>(&b"1\n2\n"[..]);
    assert!(format!("{lines:?}").starts_with("JsonLines"));
    let values = stream_from_reader::<_, Opaque>(&b"1 2"[..]);
    assert!(format!("{values:?}").starts_with("ReaderStream"));
    let document = blazingly_json::Document::parse(r#"[[1],{"a":2}]"#).unwrap();
    let elements = document.root().elements();
    assert!(format!("{elements:?}").starts_with("Elements"));
    let members = document.root().at(1).unwrap().members();
    assert!(format!("{members:?}").starts_with("Members"));
}

/// Every way of cutting `input` in two reads gives the steps of the unsplit
/// run, which is also returned.
fn assert_split_invariant(input: &[u8], limits: Limits) -> Vec<Step> {
    let reference = reader_steps_with(
        SplitAt {
            data: input,
            split: 0,
        },
        limits,
    );
    for split in 1..input.len() {
        let actual = reader_steps_with(SplitAt { data: input, split }, limits);
        assert_eq!(
            actual,
            reference,
            "{:?} split at {split}",
            String::from_utf8_lossy(input)
        );
    }
    let actual = reader_steps_with(Chunked::new(input, 1), limits);
    assert_eq!(
        actual,
        reference,
        "{:?} byte by byte",
        String::from_utf8_lossy(input)
    );
    reference
}

#[test]
fn reader_stream_scalar_then_junk_is_the_same_under_max_input_however_split() {
    // The scalar is one byte long however much junk follows it.
    let limits = Limits::DEFAULT.max_input(5);
    for input in [
        &b"1aaaaaaaaaaaaaaaaaaaa"[..],
        b"truexxxxxx",
        b"null?????",
        b"[0] -1.5zzzzzzzzzzzz",
        b"12345zzzzzzzzzzz 1",
    ] {
        let steps = assert_split_invariant(input, limits);
        assert!(
            matches!(steps.last(), Some(Step::Error(ErrorCategory::Syntax, .., message, _)) if message.starts_with("trailing characters")),
            "{:?}: {steps:?}",
            String::from_utf8_lossy(input)
        );
    }
    // Longer than the limit still is a Limit error.
    for input in [
        &b"123456aaaa"[..],
        b"1.5e30000",
        b"\"abcdef\"",
        b"[1,2,3,4]",
    ] {
        let steps = assert_split_invariant(input, limits);
        assert!(
            matches!(steps.last(), Some(Step::Error(ErrorCategory::Limit, ..))),
            "{:?}: {steps:?}",
            String::from_utf8_lossy(input)
        );
    }
}

#[test]
fn reader_stream_value_before_invalid_utf8_is_the_same_however_split() {
    for input in [
        &b"1x\xff"[..],
        b"[1] true?\xff\xff",
        b"1\xff",
        b"[1] \"a\xff\"",
    ] {
        assert_split_invariant(input, Limits::DEFAULT);
    }
    let steps = assert_split_invariant(b"1x\xff", Limits::DEFAULT);
    assert!(
        matches!(steps.last(), Some(Step::Error(ErrorCategory::Syntax, .., message, _)) if message.starts_with("trailing characters")),
        "{steps:?}"
    );
}

#[test]
fn reader_stream_quote_inside_a_unicode_escape_is_the_same_however_split() {
    for input in [
        &b"\"\\u12\" 1"[..],
        b"\"\\u\"0000\"",
        b"\"\\u1\"2\"",
        b"[\"\\u12\"]",
        b"1 \"a\\u12\"1\"",
        b"\"\\ud800\\u1\"",
        b"\"\\u12\"",
    ] {
        let steps = assert_split_invariant(input, Limits::DEFAULT);
        let expected = slice_steps(input);
        assert_eq!(steps, expected, "{:?}", String::from_utf8_lossy(input));
    }
}
