//! `array_from_reader`: the elements of a top-level array, streamed.
//!
//! The readers implement `blazingly_json::io::Read`, which is `std::io::Read`
//! with the `std` feature and the crate's shim without it, so this file runs
//! in both modes (`--no-default-features --features alloc`).
//!
//! The main check is differential: for UTF-8 input, under any read sizes, the
//! stream yields the elements and the first error of
//! `from_slice_with::<Vec<T>>`, error positions included.

use std::cell::Cell;
use std::fmt::Debug;

use blazingly_json::io::{self, Read};
use blazingly_json::{
    array_from_reader, array_from_reader_with, from_slice_with, to_vec, Error, ErrorCategory,
    Limits, Number, RawValue, Value,
};
use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;

// ---------------------------------------------------------------- readers

/// At most `chunk` bytes per read; counts what it handed out.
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

/// Random read sizes (1 to 8, or around a power of two up to 70 000) and an
/// `Interrupted` on every fifth call.
struct Random<'a> {
    data: &'a [u8],
    state: u64,
    calls: u32,
}

impl<'a> Random<'a> {
    fn new(data: &'a [u8], seed: u64) -> Self {
        Self {
            data,
            state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
            calls: 0,
        }
    }

    fn next(&mut self) -> u64 {
        self.state ^= self.state << 13;
        self.state ^= self.state >> 7;
        self.state ^= self.state << 17;
        self.state
    }
}

impl Read for Random<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls % 5 == 0 {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let r = self.next();
        let size = if r & 1 == 0 {
            1 + usize::try_from((r >> 1) % 8).unwrap()
        } else {
            let power = 1_usize << ((r >> 1) % 17);
            match (r >> 8) % 3 {
                0 => power - 1,
                1 => power,
                _ => power + 1,
            }
            .max(1)
        };
        let n = size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// The first read returns at most `split` bytes, every later one all it can.
struct SplitAt<'a> {
    data: &'a [u8],
    split: Option<usize>,
}

impl Read for SplitAt<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let limit = self.split.take().unwrap_or(usize::MAX);
        let n = limit.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Fails with `WouldBlock` before every read.
struct Blocking<'a> {
    data: &'a [u8],
    chunk: usize,
    block_next: bool,
    blocked: &'a Cell<bool>,
}

impl Read for Blocking<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.block_next {
            self.block_next = false;
            self.blocked.set(true);
            return Err(io::Error::from(io::ErrorKind::WouldBlock));
        }
        self.block_next = true;
        let n = self.chunk.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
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
            return Err(io::Error::from(io::ErrorKind::Other));
        }
        let n = buf.len().min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// An endless reader that repeats `pattern`; counts what it handed out.
struct Endless {
    pattern: &'static [u8],
    pos: usize,
    handed_out: usize,
}

impl Read for Endless {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        for byte in buf.iter_mut() {
            *byte = self.pattern[self.pos % self.pattern.len()];
            self.pos += 1;
        }
        self.handed_out += buf.len();
        Ok(buf.len())
    }
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Chunked(usize),
    Random(u64),
    SplitAt(usize),
    Blocking(usize),
}

// ------------------------------------------------------------- recording

type Key = (ErrorCategory, usize, usize, Option<usize>, String);

/// What one call to `next` produced.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// The element (its `Debug` text) and `byte_offset()` after it.
    Value(String, usize),
    Error(Key),
    /// `None`, with `byte_offset()`.
    End(usize),
}

/// The message of an error without the ` at line L column C` suffix.
fn key(error: &Error) -> Key {
    let text = error.to_string();
    let suffix = format!(" at line {} column {}", error.line(), error.column());
    let message = text.strip_suffix(&suffix).unwrap_or(&text).to_owned();
    (
        error.category(),
        error.line(),
        error.column(),
        error.byte_offset(),
        message,
    )
}

fn drive<R: Read, T: DeserializeOwned + Debug>(
    reader: R,
    limits: Limits,
    blocked: Option<&Cell<bool>>,
) -> Vec<Step> {
    let mut stream = array_from_reader_with::<R, T>(reader, limits);
    let mut steps = Vec::new();
    loop {
        match stream.next() {
            Some(Ok(value)) => steps.push(Step::Value(format!("{value:?}"), stream.byte_offset())),
            Some(Err(error)) => {
                if blocked.is_some_and(|flag| flag.replace(false)) {
                    assert!(error.is_io(), "{error}");
                    continue;
                }
                steps.push(Step::Error(key(&error)));
                break;
            }
            None => {
                steps.push(Step::End(stream.byte_offset()));
                break;
            }
        }
    }
    // Fused, however it ended.
    assert!(stream.next().is_none());
    assert!(stream.next().is_none());
    steps
}

fn steps_of<T: DeserializeOwned + Debug>(kind: Kind, input: &[u8], limits: Limits) -> Vec<Step> {
    match kind {
        Kind::Chunked(chunk) => drive::<_, T>(Chunked::new(input, chunk), limits, None),
        Kind::Random(seed) => drive::<_, T>(Random::new(input, seed), limits, None),
        Kind::SplitAt(split) => drive::<_, T>(
            SplitAt {
                data: input,
                split: Some(split),
            },
            limits,
            None,
        ),
        Kind::Blocking(chunk) => {
            let blocked = Cell::new(false);
            drive::<_, T>(
                Blocking {
                    data: input,
                    chunk,
                    block_next: true,
                    blocked: &blocked,
                },
                limits,
                Some(&blocked),
            )
        }
    }
}

enum Oracle {
    Ok(Vec<String>),
    Err(Key),
}

fn oracle<T: DeserializeOwned + Debug>(input: &[u8], limits: Limits) -> Oracle {
    match from_slice_with::<Vec<T>>(input, limits) {
        Ok(values) => Oracle::Ok(values.iter().map(|value| format!("{value:?}")).collect()),
        Err(error) => Oracle::Err(key(&error)),
    }
}

fn values_of(steps: &[Step]) -> Vec<&Step> {
    steps
        .iter()
        .filter(|step| matches!(step, Step::Value(..)))
        .collect()
}

fn texts(steps: &[Step]) -> Vec<&str> {
    values_of(steps)
        .into_iter()
        .map(|step| match step {
            Step::Value(text, _) => text.as_str(),
            _ => unreachable!(),
        })
        .collect()
}

/// The stream's steps for UTF-8 `input` agree with `Vec<T>`.
fn assert_against_oracle(steps: &[Step], expected: &Oracle, input: &[u8], context: &str) {
    let (last, _) = steps.split_last().unwrap();
    match (expected, last) {
        (Oracle::Ok(values), Step::End(end)) => {
            assert_eq!(&texts(steps), values, "{context}");
            assert_eq!(*end, input.len(), "{context}");
        }
        (Oracle::Err(error), Step::Error(actual)) => {
            assert_eq!(actual, error, "{context}");
        }
        _ => panic!("{context}: stream {steps:?}"),
    }
}

/// For the elements the stream returned, `input[..offset] + "]"` is an array
/// of exactly those elements. Checked for the first and last elements and a
/// sample in between.
fn assert_prefixes<T: DeserializeOwned + Debug>(
    steps: &[Step],
    input: &[u8],
    limits: Limits,
    context: &str,
) {
    let values = texts(steps);
    let offsets: Vec<usize> = values_of(steps)
        .into_iter()
        .map(|step| match step {
            Step::Value(_, offset) => *offset,
            _ => unreachable!(),
        })
        .collect();
    let stride = (values.len() / 8).max(1);
    for k in (1..=values.len()).filter(|k| k % stride == 0 || *k == values.len() || *k == 1) {
        let mut prefix = input[..offsets[k - 1]].to_vec();
        prefix.push(b']');
        let parsed = from_slice_with::<Vec<T>>(&prefix, limits)
            .unwrap_or_else(|error| panic!("{context}: prefix {k}: {error}"));
        let parsed: Vec<String> = parsed.iter().map(|value| format!("{value:?}")).collect();
        assert_eq!(parsed, &values[..k], "{context}: prefix {k}");
    }
}

fn check<T: DeserializeOwned + Debug>(input: &[u8], limits: Limits, kinds: &[Kind]) {
    let context = format!("{} {:?}", std::any::type_name::<T>(), preview(input));
    let expected = oracle::<T>(input, limits);
    let reference = steps_of::<T>(Kind::Chunked(usize::MAX), input, limits);
    assert_against_oracle(&reference, &expected, input, &context);
    for &kind in kinds {
        assert_eq!(
            steps_of::<T>(kind, input, limits),
            reference,
            "{context} {kind:?}"
        );
    }
    assert_prefixes::<T>(&reference, input, limits, &context);
}

fn preview(input: &[u8]) -> String {
    let text = String::from_utf8_lossy(&input[..input.len().min(80)]).into_owned();
    format!("{text} ({} bytes)", input.len())
}

// --------------------------------------------------------------- types

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Record {
    id: u64,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(try_from = "i64")]
struct Even(#[allow(dead_code)] i64);

impl TryFrom<i64> for Even {
    type Error = String;

    fn try_from(value: i64) -> Result<Self, String> {
        if value % 2 == 0 {
            Ok(Self(value))
        } else {
            Err("odd".to_owned())
        }
    }
}

/// Runs `$call::<T>(...)` for every element type.
macro_rules! each_type {
    ($call:ident($($arg:expr),*)) => {{
        $call::<Value>($($arg),*);
        $call::<Record>($($arg),*);
        $call::<u8>($($arg),*);
        $call::<Even>($($arg),*);
        $call::<Box<RawValue>>($($arg),*);
        $call::<String>($($arg),*);
        $call::<f64>($($arg),*);
        $call::<Number>($($arg),*);
        $call::<IgnoredAny>($($arg),*);
    }};
}

fn small_kinds(input: &[u8]) -> Vec<Kind> {
    let mut kinds: Vec<Kind> = [1, 2, 3, 7, 64, 4096, 65536]
        .into_iter()
        .map(Kind::Chunked)
        .collect();
    kinds.extend((0..32).map(Kind::Random));
    kinds.push(Kind::Blocking(2));
    if input.len() <= 120 {
        kinds.extend((1..input.len()).map(Kind::SplitAt));
    }
    kinds
}

fn check_small<T: DeserializeOwned + Debug>(input: &[u8]) {
    check::<T>(input, Limits::DEFAULT, &small_kinds(input));
}

// --------------------------------------------------------------- corpus

const ARRAYS: &[&str] = &[
    "",
    "   ",
    "{}",
    "{\"a\":[1,2]}",
    "1 x",
    "1",
    "1.",
    "1.x",
    "-",
    "\"a\"",
    "\"unterminated",
    "true",
    "nul",
    "nulls",
    "[",
    "[]",
    "[ ]",
    " [ ] \n",
    "[1]",
    "[1]   ",
    "[1] 2",
    "[1]]",
    "[1]x",
    "[1]\n\n",
    "[1,]",
    "[1 ,\n]",
    "[,1]",
    "[1,,2]",
    "[1 2]",
    "[12a]",
    "[1,2",
    "[1,2 ",
    "[1,2,3]",
    "[1,\n2,\n3 x]",
    "[2, 3 ]",
    "[2, 3 , 4]",
    "[3 ,  \n 5]",
    "[ 2 , 4 , 6 ]",
    "[256, -1, 1.5, \"x\", null, true, [1], {\"a\": 1}]",
    "[tru]",
    "[true,false,null]",
    "[truefalse]",
    "[1.]",
    "[1.x]",
    "[01]",
    "[1e]",
    "[-]",
    "[\"a\",\"b\"]",
    "[\"a\\x\"]",
    "[\"unterminated",
    "[\"control\ncharacter\"]",
    "[\"\\ud800\"]",
    "[{\"a\":1,}]",
    "[{\"a\" 1}]",
    "[{\"id\":1,\"name\":\"a\"},{\"id\":2,\"name\":\"b\"}]",
    "[{\"id\":1,\"name\":\"a\"},{\"id\":\"x\",\"name\":\"b\"}]",
    "[{\"id\":1},{\"id\":2,\"name\":\"b\"}]",
    "[{\"id\":1,\"name\":\"a\",\"extra\":[1,{\"x\":null}]}]",
    "[[],[]]",
    "[[1,[2,[3]]],{\"a\":[null]}]",
    "[\"caf\u{e9}\", \"\\u00e9\", \"\\ud83d\\ude80\", \"\u{1f680}\", \"\u{20ac}\"]",
    "[\"\\\"\\\\\\/\\b\\f\\n\\r\\t\", \"a\\\\\", \"\\\\\"]",
    "[{\"\\u00e9\":\"\u{4e2d}\"}]",
    "[-0, 0, 1e400, 12345678901234567890123, 1.5e-7, -1E+2, 0.5]",
    "[1e400]",
    "[18446744073709551616]",
    "[\"]\", \"[\", \"{\", \",\", \"\\\"]\"]",
    "[{\"a\":\"}]\\\"[{\"}]",
    "\t[\r\n1\t,\r\n2 ]\r\n",
    "\u{feff}[1]",
];

fn deep(depth: usize) -> String {
    format!("{}{}", "[".repeat(depth), "]".repeat(depth))
}

fn medium() -> &'static [u8] {
    include_bytes!("data/medium.json")
}

/// The `items` array of medium.json.
fn medium_items() -> Vec<u8> {
    let value: Value = blazingly_json::from_slice(medium()).unwrap();
    to_vec(&value["items"]).unwrap()
}

fn mixed(count: usize) -> Vec<u8> {
    let mut out = vec![b'['];
    for i in 0..count {
        if i != 0 {
            out.extend_from_slice([",", " , ", ",\n", ",\r\n\t"][i % 4].as_bytes());
        }
        let element = match i % 9 {
            0 => format!("{i}"),
            1 => format!("-{i}.5e{}", i % 7),
            2 => format!("\"s{i} \\u00e9 \\\"q\\\" \u{20ac}\""),
            3 => format!("{{\"id\":{i},\"name\":\"n{i}\"}}"),
            4 => format!("[{i},[{i},[]],{{\"k\":[null]}}]"),
            5 => "true".to_owned(),
            6 => "null".to_owned(),
            7 => format!("{{\"id\":{i},\"name\":\"{}\"}}", "x".repeat(i % 700)),
            _ => format!("\"{}\"", "long string ".repeat(i % 50)),
        };
        out.extend_from_slice(element.as_bytes());
    }
    out.push(b']');
    out
}

fn records(count: usize) -> Vec<u8> {
    let mut out = vec![b'['];
    for i in 0..count {
        if i != 0 {
            out.push(b',');
        }
        out.extend_from_slice(format!("{{\"id\":{i},\"name\":\"record {i} \u{e9}\"}}").as_bytes());
    }
    out.push(b']');
    out
}

// ----------------------------------------------------------- differential

#[test]
fn matches_vec_on_the_array_corpus() {
    for input in ARRAYS {
        each_type!(check_small(input.as_bytes()));
    }
}

#[test]
fn matches_vec_on_deep_arrays() {
    // 127 levels inside the array fit the default limit of 128; 128 do not.
    for depth in [1, 2, 64, 127, 128, 129, 300] {
        let input = deep(depth);
        check::<Value>(
            input.as_bytes(),
            Limits::DEFAULT,
            &[Kind::Chunked(1), Kind::Chunked(7), Kind::Random(1)],
        );
        check::<IgnoredAny>(input.as_bytes(), Limits::DEFAULT, &[Kind::Chunked(3)]);
        let element = deep(depth);
        let wrapped = format!("[{element},{element}]");
        check::<Value>(
            wrapped.as_bytes(),
            Limits::DEFAULT,
            &[Kind::Chunked(1), Kind::Random(2)],
        );
    }
}

fn check_large<T: DeserializeOwned + Debug>(input: &[u8], kinds: &[Kind]) {
    check::<T>(input, Limits::DEFAULT, kinds);
}

#[test]
fn matches_vec_on_large_documents() {
    let kinds = [
        Kind::Chunked(1),
        Kind::Chunked(7),
        Kind::Chunked(4096),
        Kind::Chunked(65536),
        Kind::Random(0),
        Kind::Random(1),
        Kind::Random(2),
        Kind::Random(3),
        Kind::Blocking(64),
    ];
    // medium.json is an object: not an array.
    check_large::<Value>(medium(), &kinds);
    let triple = {
        let mut input = b"[".to_vec();
        for i in 0..3 {
            if i != 0 {
                input.push(b',');
            }
            input.extend_from_slice(medium());
        }
        input.push(b']');
        input
    };
    check_large::<Value>(&triple, &kinds);
    check_large::<IgnoredAny>(&triple, &kinds);
    check_large::<Box<RawValue>>(&triple, &kinds);
    let items = medium_items();
    check_large::<Value>(&items, &kinds);
    check_large::<Box<RawValue>>(&items, &kinds);
    let mixed = mixed(3000);
    check_large::<Value>(&mixed, &kinds);
    check_large::<Box<RawValue>>(&mixed, &kinds[..4]);
    check_large::<IgnoredAny>(&mixed, &kinds);
    let records = records(3000);
    check_large::<Record>(&records, &kinds);
    check_large::<Value>(&records, &kinds[..5]);
}

/// The first k bytes of a document, for every k, are checked against the
/// oracle too: every cut is an error the oracle agrees on.
#[test]
fn matches_vec_on_every_prefix() {
    let documents: [&[u8]; 3] = [
        b"[1, \"two\", {\"three\": [3, 3.5, -3e0]}, [], null, true]",
        "[\"caf\u{e9} \u{1f680}\", {\"\u{20ac}\":\"\\u00e9\\n\"}]".as_bytes(),
        b" [ 10 , 20 ]  \n",
    ];
    for document in documents {
        for end in 0..=document.len() {
            if let Ok(prefix) = std::str::from_utf8(&document[..end]) {
                check::<Value>(
                    prefix.as_bytes(),
                    Limits::DEFAULT,
                    &[Kind::Chunked(1), Kind::Random(5), Kind::Blocking(1)],
                );
            }
        }
    }
}

// ----------------------------------------------------------------- limits

fn limit_variants(top: usize) -> Vec<Limits> {
    let mut variants = Vec::new();
    for depth in [0, 1, 2, 3] {
        variants.push(Limits::DEFAULT.max_depth(depth));
    }
    for size in [0, 3] {
        variants.push(Limits::DEFAULT.max_string(size));
    }
    for size in [1, 3] {
        variants.push(Limits::DEFAULT.max_number(size));
    }
    // The number of top-level elements is not limited by the stream, so a
    // collection limit is only compared where the top level is within it.
    for count in [0, 1, 2, 3] {
        if count > top {
            variants.push(Limits::DEFAULT.max_collection(count));
        }
    }
    variants
}

fn check_limits<T: DeserializeOwned + Debug>(input: &[u8]) {
    let unlimited = steps_of::<T>(Kind::Chunked(usize::MAX), input, Limits::DEFAULT);
    let top = values_of(&unlimited).len();
    for limits in limit_variants(top) {
        check::<T>(
            input,
            limits,
            &[
                Kind::Chunked(1),
                Kind::Chunked(7),
                Kind::Random(3),
                Kind::Blocking(3),
            ],
        );
    }
}

#[test]
fn limits_match_vec() {
    for input in ARRAYS {
        each_type!(check_limits(input.as_bytes()));
    }
    for depth in [1, 2, 3, 4] {
        let input = deep(depth);
        check_limits::<Value>(input.as_bytes());
    }
    check_limits::<Value>(b"[[1,[2]],\"abcd\",12345,{\"a\":[1,2,3]}]");
}

#[test]
fn max_depth_counts_the_enclosing_array() {
    let limits = Limits::DEFAULT.max_depth(0);
    let steps = steps_of::<Value>(Kind::Chunked(1), b"[1]", limits);
    assert_eq!(
        steps,
        [Step::Error((
            ErrorCategory::Limit,
            1,
            2,
            Some(1),
            "recursion limit exceeded".to_owned()
        ))]
    );
    let limits = Limits::DEFAULT.max_depth(1);
    assert_eq!(
        steps_of::<Value>(Kind::Chunked(2), b"[1,[2]]", limits)[0],
        Step::Value(format!("{:?}", Value::from(1)), 2)
    );
    let steps = steps_of::<Value>(Kind::Chunked(2), b"[1,[2]]", limits);
    assert!(
        matches!(
            &steps[1],
            Step::Error((ErrorCategory::Limit, 1, 5, Some(4), _))
        ),
        "{steps:?}"
    );
    // One more level fits.
    let limits = Limits::DEFAULT.max_depth(2);
    check::<Value>(b"[1,[2]]", limits, &[Kind::Chunked(1)]);
}

// ---------------------------------------------------------- error positions

/// (input, category, message, line, offset)
const POSITIONS: &[(&str, ErrorCategory, &str, usize, usize)] = &[
    ("", ErrorCategory::Eof, "unexpected end of input", 1, 0),
    ("   ", ErrorCategory::Eof, "unexpected end of input", 1, 3),
    ("{}", ErrorCategory::Data, "expected an array", 1, 0),
    ("1 x", ErrorCategory::Data, "expected an array", 1, 0),
    ("\"a\"", ErrorCategory::Data, "expected an array", 1, 0),
    ("nul", ErrorCategory::Eof, "expected JSON literal", 1, 3),
    ("-", ErrorCategory::Eof, "invalid number", 1, 1),
    ("[", ErrorCategory::Eof, "unexpected end of input", 1, 1),
    (
        "[1,]",
        ErrorCategory::Syntax,
        "trailing comma in array",
        1,
        3,
    ),
    ("[1 2]", ErrorCategory::Syntax, "expected `,`", 1, 3),
    ("[12a]", ErrorCategory::Syntax, "expected `,`", 1, 3),
    ("[1,2", ErrorCategory::Eof, "expected `,`", 1, 4),
    ("[1,2 ", ErrorCategory::Eof, "expected `,`", 1, 5),
    ("[1]x", ErrorCategory::Syntax, "trailing characters", 1, 3),
    (
        "[1,,2]",
        ErrorCategory::Syntax,
        "expected a JSON value",
        1,
        3,
    ),
    ("[1,\n2,\n3 x]", ErrorCategory::Syntax, "expected `,`", 3, 9),
];

#[test]
fn error_positions_are_those_of_from_slice() {
    for (input, category, message, line, offset) in POSITIONS {
        for kind in [Kind::Chunked(1), Kind::Chunked(usize::MAX), Kind::Random(9)] {
            let steps = steps_of::<Value>(kind, input.as_bytes(), Limits::DEFAULT);
            let Some(Step::Error(actual)) = steps.last() else {
                panic!("{input:?}: {steps:?}");
            };
            assert_eq!(
                (actual.0, actual.4.as_str(), actual.1, actual.3),
                (*category, *message, *line, Some(*offset)),
                "{input:?} {kind:?}"
            );
        }
        check::<Value>(input.as_bytes(), Limits::DEFAULT, &[Kind::Chunked(1)]);
    }
}

#[test]
fn custom_errors_are_positioned_after_the_look_ahead() {
    // An error `T` raises is located after the `]`, or the `,` and the
    // whitespace after it, as `from_slice` does for `Vec<T>`.
    for (input, line, offset) in [
        ("[2, 3 ]", 1, 7),
        ("[2, 3 , 4]", 1, 8),
        ("[3 ,  \n 5]", 2, 8),
        ("[3]", 1, 3),
        ("[3", 1, 2),
        ("[3 x]", 1, 3),
        ("[ 3  ", 1, 5),
    ] {
        for kind in [
            Kind::Chunked(1),
            Kind::Chunked(2),
            Kind::Random(4),
            Kind::Blocking(1),
        ] {
            let steps = steps_of::<Even>(kind, input.as_bytes(), Limits::DEFAULT);
            let Some(Step::Error((category, l, _, o, message))) = steps.last() else {
                panic!("{input:?}: {steps:?}");
            };
            assert_eq!(
                (*category, message.as_str(), *l, *o),
                (ErrorCategory::Data, "odd", line, Some(offset)),
                "{input:?} {kind:?}"
            );
        }
        check::<Even>(input.as_bytes(), Limits::DEFAULT, &[Kind::Chunked(1)]);
    }
    // Elements before it are returned.
    let steps = steps_of::<Even>(Kind::Chunked(1), b"[2, 4, 5]", Limits::DEFAULT);
    assert_eq!(steps.len(), 3);
    assert!(matches!(steps[1], Step::Value(_, 5)), "{steps:?}");
}

#[test]
fn trailing_data_and_the_end_of_the_input() {
    for input in [
        "[]", " [ ] \n", "[1]   ", "[1] 2", "[1]]", "[1,]", "[1", "[", "", " ", "[]x",
    ] {
        each_type!(check_small(input.as_bytes()));
    }
    // A clean end reports the end of the input.
    let steps = steps_of::<Value>(Kind::Chunked(1), b" [1, 2]  \n", Limits::DEFAULT);
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[2], Step::End(10));
    let steps = steps_of::<Value>(Kind::Chunked(1), b"[]", Limits::DEFAULT);
    assert_eq!(steps, [Step::End(2)]);
}

// ------------------------------------------------------------ invalid UTF-8

/// Input that is not UTF-8: the stream behaves as on the valid prefix, except
/// that where it needs bytes past that prefix it ends with a UTF-8 syntax
/// error at the first invalid byte; input that ends inside a character ends
/// with the prefix's `Eof` error moved past the bytes of that character.
fn check_invalid<T: DeserializeOwned + Debug>(input: &[u8], kinds: &[Kind]) {
    let error = std::str::from_utf8(input).unwrap_err();
    let valid = error.valid_up_to();
    let cut = error.error_len().is_none();
    let expected = steps_of::<T>(Kind::Chunked(usize::MAX), &input[..valid], Limits::DEFAULT);
    assert_against_oracle(
        &expected,
        &oracle::<T>(&input[..valid], Limits::DEFAULT),
        &input[..valid],
        "valid prefix",
    );
    for &kind in kinds {
        let actual = steps_of::<T>(kind, input, Limits::DEFAULT);
        let context = format!("{input:?} {kind:?}: {actual:?} vs {expected:?}");
        let (last, before) = actual.split_last().unwrap();
        assert!(matches!(last, Step::Error(_)), "{context}");
        assert_eq!(Some(before), expected.get(..before.len()), "{context}");
        let at_invalid = matches!(
            last,
            Step::Error((ErrorCategory::Syntax, _, _, Some(at), message))
                if *at == valid && message == "input is not valid UTF-8"
        );
        let extra = input.len() - valid;
        let past_cut = cut
            && match (expected.get(before.len()), last) {
                (
                    Some(Step::Error((ErrorCategory::Eof, line, column, Some(at), message))),
                    Step::Error((ErrorCategory::Eof, l, c, Some(a), m)),
                ) => line == l && column + extra == *c && at + extra == *a && message == m,
                _ => false,
            };
        assert!(
            at_invalid || past_cut || expected.get(before.len()) == Some(last),
            "{context}"
        );
    }
}

fn check_invalid_small<T: DeserializeOwned + Debug>(input: &[u8]) {
    check_invalid::<T>(
        input,
        &[
            Kind::Chunked(1),
            Kind::Chunked(2),
            Kind::Chunked(3),
            Kind::Chunked(usize::MAX),
            Kind::Random(0),
            Kind::Random(1),
            Kind::Blocking(1),
        ],
    );
}

#[test]
fn invalid_utf8_follows_the_valid_prefix() {
    let inputs: &[&[u8]] = &[
        b"\xff",
        b"[\xff]",
        b"[1, \"\xff\"]",
        b"[\"\xc3\"]",
        b"[1] \xe2",
        b"[1 \xe2",
        b"[1 x, \"\xff\"]",
        b"[1,\xe2\x82",
        b"[12\xff",
        b"[12 \xff",
        b"[\"a\xe2\x82\xac\xff\"]",
        b"[1,2,3]\xff",
        b"[1,2,3] \xe2\x82",
        b"  \xe2",
        b"  \xff",
        b"[{\"a\":1}\xc0]",
        b"[tr\xffue]",
        b"[[1,2],\xf0\x9f\x9a]",
        b"[2, 3 \xff]",
    ];
    for input in inputs {
        each_type!(check_invalid_small(input));
    }
}

#[test]
fn invalid_utf8_at_every_position() {
    let document = "[\"caf\u{e9} \u{1f680}\", {\"\u{20ac}\":[1, 2.5]}, 7, null, true]".as_bytes();
    // Every cut (including inside a character) and every byte replaced.
    for end in 0..=document.len() {
        if std::str::from_utf8(&document[..end]).is_err() {
            check_invalid_small::<Value>(&document[..end]);
        }
    }
    for at in 0..document.len() {
        for bad in [0xff_u8, 0x80, 0xc0, 0xe2] {
            let mut input = document.to_vec();
            input[at] = bad;
            if std::str::from_utf8(&input).is_err() {
                check_invalid_small::<Value>(&input);
            }
        }
    }
}

// --------------------------------------------------- targeted behaviours

#[test]
fn max_input_applies_to_each_element() {
    let limits = Limits::DEFAULT.max_input(8);
    // Elements of exactly 8 bytes pass, and separators, whitespace and
    // brackets do not count: this input is far longer than 8 bytes.
    let input = b"[ 12345678 , \"abcdef\" ,\n[1,2,34], {\"a\":12} ,  1234567 ]";
    for kind in [
        Kind::Chunked(1),
        Kind::Chunked(5),
        Kind::Random(1),
        Kind::Blocking(3),
    ] {
        let steps = steps_of::<Value>(kind, input, limits);
        assert_eq!(steps.len(), 6, "{steps:?}");
        assert!(matches!(steps[5], Step::End(_)), "{steps:?}");
    }
    // One byte more is a limit error at the first byte of the element.
    for kind in [Kind::Chunked(1), Kind::Chunked(usize::MAX), Kind::Random(2)] {
        for (input, offset) in [
            (&b"[1, [1,2,3,4,5]]"[..], 4),
            (b"[1, 123456789]", 4),
            (b"[1, \"abcdefg\"]", 4),
            (b"[1, {\"a\":1234}]", 4),
            (b"[123456789", 1),
            (b"[\n\n  123456789,2]", 5),
        ] {
            let steps = steps_of::<Value>(kind, input, limits);
            let Some(Step::Error((category, _, _, at, message))) = steps.last() else {
                panic!("{input:?}: {steps:?}");
            };
            assert_eq!(
                (*category, *at, message.as_str()),
                (
                    ErrorCategory::Limit,
                    Some(offset),
                    "input exceeds configured limit"
                ),
                "{input:?} {kind:?}"
            );
        }
    }
    // A top-level scalar is bounded the same way.
    let steps = steps_of::<Value>(Kind::Chunked(3), b"  123456789", limits);
    assert!(matches!(
        &steps[0],
        Step::Error((ErrorCategory::Limit, _, _, Some(2), _))
    ));
}

#[test]
fn an_endless_element_is_not_buffered() {
    for head in [
        &b"[1,\"x"[..],
        b"[[[",
        b"[1",
        b"[\"",
        b"[1,23456789",
        b"[{\"a\":",
    ] {
        let chain = Chain {
            head: head.to_vec(),
            pos: 0,
            tail: Endless {
                pattern: b"x",
                pos: 0,
                handed_out: 0,
            },
        };
        let mut stream = array_from_reader_with::<_, Value>(chain, Limits::DEFAULT.max_input(1000));
        let error = stream
            .find_map(Result::err)
            .expect("an endless element must end in an error");
        // A number followed by `x` ends at the `x`: it is an element of a few
        // bytes, and the junk after it is what the stream fails on.
        let junk = head.ends_with(b"1") || head.ends_with(b"23456789");
        let expected = if junk {
            ErrorCategory::Syntax
        } else {
            ErrorCategory::Limit
        };
        assert_eq!(error.category(), expected, "{head:?}");
        let read = stream.get_ref().tail.handed_out;
        assert!(read <= 1000 + 2 * 64 * 1024, "{head:?}: {read} bytes read");
    }
}
/// `head`, then an endless reader.
struct Chain {
    head: Vec<u8>,
    pos: usize,
    tail: Endless,
}

impl Read for Chain {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos < self.head.len() {
            let n = buf.len().min(self.head.len() - self.pos);
            buf[..n].copy_from_slice(&self.head[self.pos..self.pos + n]);
            self.pos += n;
            return Ok(n);
        }
        self.tail.read(buf)
    }
}

#[test]
fn max_collection_applies_inside_elements_not_to_the_element_count() {
    let limits = Limits::DEFAULT.max_collection(2);
    // Ten top-level elements stream with a limit of two.
    let input = b"[1,2,3,4,5,6,7,8,9,10]";
    let steps = steps_of::<u8>(Kind::Chunked(3), input, limits);
    assert_eq!(steps.len(), 11);
    // A nested array with three elements is the error `from_slice` gives.
    let input = b"[[1,2],[1,2,3],[1]]";
    let expected = oracle::<Value>(input, limits);
    let Oracle::Err(expected) = expected else {
        panic!("from_slice must fail");
    };
    for kind in [Kind::Chunked(1), Kind::Chunked(usize::MAX), Kind::Random(6)] {
        let steps = steps_of::<Value>(kind, input, limits);
        assert_eq!(steps.len(), 2, "{steps:?}");
        assert_eq!(steps[1], Step::Error(expected.clone()), "{kind:?}");
    }
    assert_eq!(expected.4, "collection exceeds configured limit");
}

#[test]
fn interrupted_reads_are_retried() {
    let input = mixed(40);
    let reference = steps_of::<Value>(Kind::Chunked(usize::MAX), &input, Limits::DEFAULT);
    let steps = drive::<_, Value>(
        Interrupting {
            data: &input,
            interrupt: false,
        },
        Limits::DEFAULT,
        None,
    );
    assert_eq!(steps, reference);
}

#[test]
fn a_read_failure_is_an_io_error_and_ends_the_stream() {
    // After a complete element, in the middle of one, and before the array.
    for input in [
        &b"[1,2,"[..],
        b"[1,\"abc",
        b"[",
        b"",
        b"[1,2]",
        b"[{\"a\":[1,",
    ] {
        let mut stream = array_from_reader::<_, Value>(Failing { data: input });
        let mut steps = Vec::new();
        for item in &mut stream {
            steps.push(item);
        }
        let last = steps.pop().expect("an error");
        let error = last.expect_err("the read failure");
        assert!(error.is_io(), "{input:?}: {error}");
        assert_eq!(error.category(), ErrorCategory::Io);
        assert!(steps.iter().all(Result::is_ok), "{input:?}");
        // Fused.
        assert!(stream.next().is_none());
        assert!(stream.next().is_none());
    }
}

#[test]
fn would_block_resumes_everywhere() {
    // Every position of every document, with a WouldBlock before every read.
    for input in ARRAYS {
        for chunk in [1, 2, 5] {
            let reference =
                steps_of::<Value>(Kind::Chunked(chunk), input.as_bytes(), Limits::DEFAULT);
            assert_eq!(
                steps_of::<Value>(Kind::Blocking(chunk), input.as_bytes(), Limits::DEFAULT),
                reference,
                "{input:?} chunk {chunk}"
            );
        }
    }
}

#[test]
fn would_block_in_a_huge_element_does_not_rescan_it() {
    // 4 MiB of string, 64 bytes per read, a WouldBlock before every read:
    // quadratic rescanning would take hours.
    let mut input = b"[\"".to_vec();
    input.extend(std::iter::repeat(b'x').take(4 << 20));
    input.extend_from_slice(b"\", 2]");
    let blocked = Cell::new(false);
    let reader = Blocking {
        data: &input,
        chunk: 64,
        block_next: true,
        blocked: &blocked,
    };
    let steps = drive::<_, IgnoredAny>(reader, Limits::DEFAULT, Some(&blocked));
    assert_eq!(steps.len(), 3, "{:?}", steps.last());
    assert!(matches!(steps[0], Step::Value(..)));
    assert!(matches!(steps[2], Step::End(_)));
}

#[test]
fn time_is_linear_in_the_input() {
    // 200 000 numbers in 4 KiB reads.
    let numbers: Vec<u8> = {
        let mut out = vec![b'['];
        for i in 0..200_000_u32 {
            if i != 0 {
                out.push(b',');
            }
            out.extend_from_slice(i.to_string().as_bytes());
        }
        out.push(b']');
        out
    };
    let mut sum = 0_u64;
    for item in array_from_reader::<_, u64>(Chunked::new(&numbers, 4096)) {
        sum += item.unwrap();
    }
    assert_eq!(sum, (0..200_000_u64).sum::<u64>());

    // A 2 MiB array through the one-byte reader.
    let array = records(2 << 20 >> 5);
    let count = array_from_reader::<_, Record>(Chunked::new(&array, 1))
        .inspect(|record| assert!(record.is_ok()))
        .count();
    assert_eq!(count, 2 << 20 >> 5);

    // One 8 MiB element through the one-byte reader.
    let mut big = b"[{\"a\":\"".to_vec();
    big.extend(std::iter::repeat(b'y').take(8 << 20));
    big.extend_from_slice(b"\"}]");
    let steps = drive::<_, IgnoredAny>(Chunked::new(&big, 1), Limits::DEFAULT, None);
    assert_eq!(steps.len(), 2);
}

#[test]
fn read_ahead_is_bounded() {
    let numbers: Vec<u8> = {
        let mut out = vec![b'['];
        for i in 0..100_000_u32 {
            if i != 0 {
                out.extend_from_slice(b" ,\n");
            }
            out.extend_from_slice(i.to_string().as_bytes());
        }
        out.push(b']');
        out
    };
    for chunk in [usize::MAX, 5000] {
        let mut stream = array_from_reader::<_, u32>(Chunked::new(&numbers, chunk));
        let mut count = 0;
        while let Some(item) = stream.next() {
            item.unwrap();
            count += 1;
            let ahead = stream.get_ref().handed_out - stream.byte_offset();
            assert!(
                ahead <= 64 * 1024 + 4,
                "{ahead} bytes ahead at element {count}"
            );
        }
        assert_eq!(count, 100_000);
        assert_eq!(stream.byte_offset(), numbers.len());
    }
    // The same for large elements.
    let records = records(3000);
    let mut stream = array_from_reader::<_, Record>(Chunked::new(&records, usize::MAX));
    while let Some(item) = stream.next() {
        item.unwrap();
        assert!(stream.get_ref().handed_out - stream.byte_offset() <= 64 * 1024 + 4);
    }
}

#[test]
fn byte_offset_follows_the_elements() {
    let input = b" [ 10 , \"ab\" ,[1]\n,{} ] ";
    let mut stream = array_from_reader::<_, Value>(Chunked::new(input, 4));
    assert_eq!(stream.byte_offset(), 0);
    let mut offsets = Vec::new();
    while let Some(item) = stream.next() {
        item.unwrap();
        offsets.push(stream.byte_offset());
    }
    assert_eq!(offsets, [5, 12, 17, 21]);
    assert_eq!(stream.byte_offset(), input.len());
}

#[test]
fn into_inner_returns_the_reader_and_the_unconsumed_bytes() {
    let input = b"[1, 2, 3] \n";
    let mut stream = array_from_reader::<_, u8>(Chunked::new(input, usize::MAX));
    assert_eq!(stream.next().unwrap().unwrap(), 1);
    assert_eq!(stream.next().unwrap().unwrap(), 2);
    let (reader, rest) = stream.into_inner();
    assert_eq!(rest, b", 3] \n");
    assert_eq!(reader.data.len(), 0);

    // Bytes still in the reader are not part of the rest.
    let long = records(10_000);
    let mut stream = array_from_reader::<_, Value>(Chunked::new(&long, usize::MAX));
    stream.next().unwrap().unwrap();
    let consumed = stream.byte_offset();
    let (reader, rest) = stream.into_inner();
    assert_eq!(rest.len() + consumed + reader.data.len(), long.len());
    assert_eq!(&long[consumed..consumed + rest.len()], &rest[..]);

    // After an error: from where the stream stopped.
    let mut stream = array_from_reader::<_, u8>(Chunked::new(b"[1,x]", 2));
    assert_eq!(stream.next().unwrap().unwrap(), 1);
    assert!(stream.next().unwrap().is_err());
    let (_, rest) = stream.into_inner();
    assert_eq!(rest, b"x]");
}

#[test]
fn debug_needs_neither_reader_nor_element_debug() {
    struct Opaque;
    impl Read for Opaque {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }
    struct Element;
    impl<'de> Deserialize<'de> for Element {
        fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
            IgnoredAny::deserialize(deserializer).map(|_| Self)
        }
    }
    let mut stream = array_from_reader::<Opaque, Element>(Opaque);
    let text = format!("{stream:?}");
    assert!(text.starts_with("ArrayStream"), "{text}");
    assert!(stream.next().unwrap().is_err());
    assert!(stream.next().is_none());
    assert!(format!("{stream:?}").contains("true"));
}

#[test]
fn items_own_their_data() {
    // The stream is not tied to the buffer: items outlive the next read.
    let items: Vec<Value> = array_from_reader::<_, Value>(Chunked::new(&mixed(500), 3))
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(items.len(), 500);
    let raw: Vec<Box<RawValue>> =
        array_from_reader::<_, Box<RawValue>>(Chunked::new(b"[1, {\"a\" : 2}, \"x\"]", 1))
            .collect::<Result<_, _>>()
            .unwrap();
    let raw: Vec<&str> = raw.iter().map(|value| value.get()).collect();
    assert_eq!(raw, ["1", "{\"a\" : 2}", "\"x\""]);
}

// ------------------------------------------------ splits of malformed input

/// The steps are the same for every way of cutting `input` into reads, and
/// equal `expected` (the unsplit run).
fn assert_split_invariant<T: DeserializeOwned + Debug>(
    input: &[u8],
    limits: Limits,
    expected: &[Step],
) {
    let reference = steps_of::<T>(Kind::Chunked(usize::MAX), input, limits);
    assert_eq!(reference, expected, "{} unsplit", preview(input));
    for split in 1..input.len() {
        assert_eq!(
            steps_of::<T>(Kind::SplitAt(split), input, limits),
            reference,
            "{} split at {split}",
            preview(input)
        );
    }
    for chunk in [1, 2, 3] {
        assert_eq!(
            steps_of::<T>(Kind::Chunked(chunk), input, limits),
            reference,
            "{} in chunks of {chunk}",
            preview(input)
        );
    }
}

fn value_step(value: &Value, offset: usize) -> Step {
    Step::Value(format!("{value:?}"), offset)
}

fn error_step(category: ErrorCategory, offset: usize, message: &str) -> Step {
    let (line, column) = (1, offset + 1);
    Step::Error((category, line, column, Some(offset), message.to_owned()))
}

#[test]
fn a_scalar_followed_by_junk_is_the_same_under_max_input_however_split() {
    // The scalar ends at the junk, so it is one byte long however much junk
    // follows; only the stream's framer sees the junk as part of it.
    let limits = Limits::DEFAULT.max_input(5);
    for input in [
        &b"[1aaaaaaaaaaaaaaaaaaaa]"[..],
        b"[truexxxxxx]",
        b"[null?????]",
        b"[-1.5zzzzzzzzzzzz]",
        b"[12345zzzzzzzzzzz]",
    ] {
        let reference = steps_of::<Value>(Kind::Chunked(usize::MAX), input, limits);
        assert!(
            matches!(&reference[0], Step::Value(..)),
            "{}: {reference:?}",
            preview(input)
        );
        assert_split_invariant::<Value>(input, limits, &reference);
    }
    let steps = steps_of::<Value>(Kind::SplitAt(2), b"[1aaaaaaaaaaaaaaaaaaaa]", limits);
    assert_eq!(
        steps,
        [
            value_step(&Value::from(1), 2),
            error_step(ErrorCategory::Syntax, 2, "expected `,`"),
        ]
    );
    // An element that is longer than the limit still is an error.
    for input in [&b"[123456aaaa]"[..], b"[1.5e30000]", b"[\"abcdef\"]"] {
        for split in 1..input.len() {
            let steps = steps_of::<Value>(Kind::SplitAt(split), input, limits);
            assert_eq!(
                steps,
                [error_step(
                    ErrorCategory::Limit,
                    1,
                    "input exceeds configured limit"
                )],
                "{} split at {split}",
                preview(input)
            );
        }
    }
}

#[test]
fn an_element_before_invalid_utf8_is_returned_however_split() {
    // `1` ends at `x`: the element is returned, and the `,` is the error, as
    // for the unsplit stream (an earlier error wins over the bad byte).
    let input = b"[1x\xff]";
    assert_split_invariant::<Value>(
        input,
        Limits::DEFAULT,
        &[
            value_step(&Value::from(1), 2),
            error_step(ErrorCategory::Syntax, 2, "expected `,`"),
        ],
    );
    let input = b"[true,null?\xff\xff]";
    assert_split_invariant::<Value>(
        input,
        Limits::DEFAULT,
        &[
            value_step(&Value::from(true), 5),
            value_step(&Value::Null, 10),
            error_step(ErrorCategory::Syntax, 10, "expected `,`"),
        ],
    );
    // The bad byte right after the scalar still is the error.
    assert_split_invariant::<Value>(
        b"[1\xff]",
        Limits::DEFAULT,
        &[error_step(
            ErrorCategory::Syntax,
            2,
            "input is not valid UTF-8",
        )],
    );
}

#[test]
fn a_quote_inside_a_unicode_escape_is_the_same_however_split() {
    for input in [
        &b"[\"\\u12\"]"[..],
        b"[\"\\u\"0000\"]",
        b"[\"\\u1\"2\"]",
        b"[\"a\\u12\"1\"]",
        b"[\"\\ud800\\u1\"]",
        b"\"\\u\"0000\"",
        b"[\"\\u12\"",
    ] {
        let expected = steps_of::<Value>(Kind::Chunked(usize::MAX), input, Limits::DEFAULT);
        let Oracle::Err(error) = oracle::<Value>(input, Limits::DEFAULT) else {
            panic!("{} parses", preview(input));
        };
        assert_eq!(expected, [Step::Error(error)], "{}", preview(input));
        assert_split_invariant::<Value>(input, Limits::DEFAULT, &expected);
    }
    let steps = steps_of::<Value>(Kind::SplitAt(7), b"[\"\\u12\"]", Limits::DEFAULT);
    assert_eq!(
        steps,
        [error_step(
            ErrorCategory::Syntax,
            4,
            "invalid Unicode escape"
        )]
    );
}
