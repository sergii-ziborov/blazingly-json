//! `from_reader`, `json_lines` and `stream_from_reader` over `bj::io::Read`.
//! This file compiles and passes with and without the `std` feature (the
//! `no_std` build has its own `Read`), through a reader of our own that hands
//! out a few bytes per call and sometimes reports `Interrupted`.

use blazingly_json::io::{self, Read};
use blazingly_json::{
    from_reader, from_reader_with, json_lines, json_lines_with, stream_from_reader,
    stream_from_reader_with, ErrorCategory, Limits, Value,
};

/// Reads `step` bytes at most per call, and fails every third call with
/// `Interrupted` when `interrupt` is set.
struct Choppy<'a> {
    data: &'a [u8],
    step: usize,
    interrupt: bool,
    calls: usize,
}

impl<'a> Choppy<'a> {
    fn new(data: &'a [u8], step: usize, interrupt: bool) -> Self {
        Self {
            data,
            step,
            interrupt,
            calls: 0,
        }
    }
}

impl Read for Choppy<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.interrupt && self.calls % 3 == 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(self.step).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Fails once its bytes are used up.
struct Broken<'a> {
    data: &'a [u8],
}

impl Read for Broken<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.data.is_empty() {
            return Err(io::ErrorKind::Other.into());
        }
        let n = buf.len().min(self.data.len()).min(3);
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

const DOC: &[u8] = br#"{"id": 7, "items": [1, 2.5, "x\u00e9", {"deep": [true, null]}]}"#;

#[test]
fn from_reader_over_a_byte_slice() {
    let value: Value = from_reader(DOC).unwrap();
    assert_eq!(value["id"], 7);
    assert_eq!(value["items"][2], "xé");
}

#[test]
fn from_reader_over_choppy_readers() {
    let expected: Value = blazingly_json::from_slice(DOC).unwrap();
    for step in [1, 2, 3, 7, 64, 100_000] {
        for interrupt in [false, true] {
            let value: Value = from_reader(Choppy::new(DOC, step, interrupt)).unwrap();
            assert_eq!(value, expected, "step {step} interrupt {interrupt}");
        }
    }
}

#[test]
fn from_reader_large_input_grows_past_one_read() {
    let mut text = String::from("[");
    for index in 0..40_000 {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&index.to_string());
    }
    text.push(']');
    assert!(text.len() > 3 * 64 * 1024 / 2);
    let numbers: Vec<u32> = from_reader(Choppy::new(text.as_bytes(), 50_000, false)).unwrap();
    assert_eq!(numbers.len(), 40_000);
    assert_eq!(numbers[39_999], 39_999);
}

#[test]
fn from_reader_reports_errors_like_from_slice() {
    for input in [&b"{\"a\":"[..], b"[1] x", b"\xff", b"", b"  "] {
        let from_slice = blazingly_json::from_slice::<Value>(input).unwrap_err();
        let from_reader = from_reader::<_, Value>(Choppy::new(input, 2, true)).unwrap_err();
        assert_eq!(from_slice.category(), from_reader.category(), "{input:?}");
        assert_eq!(from_slice.to_string(), from_reader.to_string(), "{input:?}");
        assert_eq!(
            from_slice.byte_offset(),
            from_reader.byte_offset(),
            "{input:?}"
        );
    }
}

#[test]
fn from_reader_failure_is_an_io_error() {
    let error = from_reader::<_, Value>(Broken { data: b"[1, 2" }).unwrap_err();
    assert!(error.is_io());
    assert_eq!(error.category(), ErrorCategory::Io);
    assert_eq!(error.io_error_kind(), Some(io::ErrorKind::Other));
}

#[test]
fn from_reader_with_bounds_the_bytes_read() {
    let limits = Limits::DEFAULT.max_input(9);
    // At the limit: fine.
    let value: Value = from_reader_with(Choppy::new(b"[1,2,3,4]", 4, false), limits).unwrap();
    assert_eq!(value.as_array().map(Vec::len), Some(4));
    // One byte over: a limit error, and no more than max_input + 1 bytes read.
    let mut reader = Choppy::new(b"[1,2,3,4,5,6,7,8,9]", 1, false);
    let error = from_reader_with::<_, Value>(&mut reader, limits).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
    assert!(error.is_limit());
    assert_eq!(reader.data.len(), 19 - 10);
}

#[test]
fn from_reader_with_an_endless_reader_stops_at_the_limit() {
    struct Endless;
    impl Read for Endless {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            buf.fill(b' ');
            Ok(buf.len())
        }
    }
    let limits = Limits::DEFAULT.max_input(1000);
    let error = from_reader_with::<_, Value>(Endless, limits).unwrap_err();
    assert_eq!(error.category(), ErrorCategory::Limit);
}

#[test]
fn json_lines_over_choppy_readers() {
    let input = b"{\"id\":1}\r\n\n{\"id\":2}\nnot json\n{\"id\":3}";
    for step in [1, 2, 5, 1000] {
        let mut lines = json_lines::<_, Value>(Choppy::new(input, step, step == 2));
        assert_eq!(lines.next().unwrap().unwrap()["id"], 1);
        assert_eq!(lines.next().unwrap().unwrap()["id"], 2);
        let error = lines.next().unwrap().unwrap_err();
        assert_eq!((error.line(), error.column()), (4, 1));
        assert!(error.is_syntax());
        assert_eq!(lines.next().unwrap().unwrap()["id"], 3);
        assert!(lines.next().is_none());
        assert_eq!(lines.line_number(), 5);
    }
}

#[test]
fn json_lines_with_a_line_limit_and_into_inner() {
    let limits = Limits::DEFAULT.max_input(6);
    let mut lines = json_lines_with::<_, Value>(&b"[1]\n[1,2,3,4,5,6,7,8]\n[2]\n"[..], limits);
    assert_eq!(lines.next().unwrap().unwrap()[0], 1);
    let error = lines.next().unwrap().unwrap_err();
    assert!(error.is_limit());
    assert!(lines.next().is_none());
    let (_reader, rest) = lines.into_inner();
    assert_ne!(rest.len(), 0);
}

#[test]
fn json_lines_read_failure_stops() {
    let mut lines = json_lines::<_, Value>(Broken { data: b"[1]\n[2" });
    assert_eq!(lines.next().unwrap().unwrap()[0], 1);
    let error = lines.next().unwrap().unwrap_err();
    assert!(error.is_io());
    assert!(lines.next().is_none());
}

#[test]
fn stream_from_reader_over_choppy_readers() {
    let input = b"{\"id\":1} [2]\n\"three\" 4 ";
    for step in [1, 2, 3, 100] {
        let mut stream = stream_from_reader::<_, Value>(Choppy::new(input, step, step == 3));
        assert_eq!(stream.next().unwrap().unwrap()["id"], 1);
        assert_eq!(stream.byte_offset(), 8);
        assert_eq!(stream.next().unwrap().unwrap()[0], 2);
        assert_eq!(stream.next().unwrap().unwrap(), "three");
        assert_eq!(stream.next().unwrap().unwrap(), 4);
        assert!(stream.next().is_none());
    }
}

#[test]
fn stream_from_reader_errors_and_limits() {
    let mut stream = stream_from_reader::<_, Value>(&b"1 2x 3"[..]);
    assert_eq!(stream.next().unwrap().unwrap(), 1);
    let error = stream.next().unwrap().unwrap_err();
    assert!(error.is_syntax());
    assert!(stream.next().is_none());

    let limits = Limits::DEFAULT.max_input(4);
    let mut stream = stream_from_reader_with::<_, Value>(&b"[1] [1,2,3,4]"[..], limits);
    assert_eq!(stream.next().unwrap().unwrap()[0], 1);
    assert!(stream.next().unwrap().unwrap_err().is_limit());
    assert!(stream.next().is_none());
}

#[test]
fn stream_over_a_read_failure() {
    let mut stream = stream_from_reader::<_, Value>(Broken { data: b"[1] [2" });
    assert_eq!(stream.next().unwrap().unwrap()[0], 1);
    let error = stream.next().unwrap().unwrap_err();
    assert!(error.is_io());
    assert!(stream.next().is_none());
}
