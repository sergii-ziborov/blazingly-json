//! Parsing from `std::io::Read` (`std` only).
//!
//! [`from_reader`] buffers the whole input and then uses the slice parser:
//! that is faster than reading byte by byte, and like `serde_json`'s
//! `from_reader` it has to read to the end anyway to reject trailing data.
//! The streams read in 64 KiB pieces and parse each value from their buffer,
//! so none of these functions needs a `BufReader`; one only adds a copy.

use core::fmt;
use core::iter::FusedIterator;
use core::marker::PhantomData;
use std::io::{self, Read};

use serde::de::DeserializeOwned;

use crate::de::Deserializer;
use crate::stream::Framer;
use crate::{from_slice_with, from_str_with, Error, ErrorCategory, Limits, Result};

/// Deserializes one complete JSON value from a reader.
///
/// The reader is read to the end, then parsed like
/// [`from_slice`](crate::from_slice): trailing data after the value is an
/// error, and so is input that is not UTF-8. Reads interrupted with
/// `ErrorKind::Interrupted` are retried; any other read failure is an
/// [`ErrorCategory::Io`](crate::ErrorCategory::Io) error.
///
/// `T` must own its data (`DeserializeOwned`): the buffer is dropped before
/// this returns.
///
/// # Errors
///
/// Returns an error for a read failure, malformed JSON, trailing data, or a
/// Serde type mismatch.
pub fn from_reader<R: Read, T: DeserializeOwned>(reader: R) -> Result<T> {
    from_reader_with(reader, Limits::DEFAULT)
}

/// Like [`from_reader`], with explicit limits.
///
/// [`Limits::max_input`] bounds the bytes read: at most `max_input + 1` bytes
/// are read before a longer input is rejected with an
/// [`ErrorCategory::Limit`](crate::ErrorCategory::Limit) error, so a huge or
/// endless input is not buffered.
///
/// # Errors
///
/// Returns an error for a read failure, malformed JSON, trailing data, a
/// limit violation, or a Serde type mismatch.
pub fn from_reader_with<R: Read, T: DeserializeOwned>(reader: R, limits: Limits) -> Result<T> {
    let mut bytes = Vec::new();
    if limits.max_input == usize::MAX {
        let mut reader = reader;
        reader.read_to_end(&mut bytes)?;
    } else {
        let budget = u64::try_from(limits.max_input)
            .unwrap_or(u64::MAX)
            .saturating_add(1);
        reader.take(budget).read_to_end(&mut bytes)?;
        if bytes.len() > limits.max_input {
            return Err(Error::limit_at(INPUT_LIMIT, &bytes, 0));
        }
    }
    from_slice_with(&bytes, limits)
}

const INPUT_LIMIT: &str = "input exceeds configured limit";
const INVALID_UTF8: &str = "input is not valid UTF-8";

/// Bytes asked of the reader per read call, unless a frame needs more.
const READ_SIZE: usize = 64 * 1024;

#[inline]
const fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
}

/// The input buffer shared by the reader streams: what has been read, kept
/// as validated UTF-8 so each value is parsed in `str` mode without a
/// per-value `from_utf8`.
struct Input<R> {
    reader: R,
    /// Validated text; `text[start..]` has not been consumed yet.
    text: String,
    start: usize,
    /// Read buffer. Its first `pending` bytes are an incomplete UTF-8
    /// sequence carried over from the previous read.
    raw: Vec<u8>,
    pending: usize,
    /// Set at the first invalid UTF-8 sequence (or an incomplete one at the
    /// end of input). Nothing is appended to `text` after it, and the reader
    /// is not read again; `rest` keeps the bytes from that sequence on.
    invalid: bool,
    rest: Vec<u8>,
    /// The reader returned `Ok(0)`.
    eof: bool,
    /// Stream offset of `text[0]`.
    base_offset: usize,
    /// When `track_lines` is set: the line of `text[0]` and the stream offset
    /// at which that line starts, kept up to date while compacting.
    track_lines: bool,
    base_line: usize,
    line_start: usize,
}

impl<R> Input<R> {
    const fn new(reader: R, track_lines: bool) -> Self {
        Self {
            reader,
            text: String::new(),
            start: 0,
            raw: Vec::new(),
            pending: 0,
            invalid: false,
            rest: Vec::new(),
            eof: false,
            base_offset: 0,
            track_lines,
            base_line: 1,
            line_start: 0,
        }
    }

    /// Stream offset of `text[index]`.
    #[inline]
    const fn offset(&self, index: usize) -> usize {
        self.base_offset + index
    }

    /// Stream offset, line and column of `text[index]` (`track_lines` only).
    /// Linear in `index`, so it is only used for errors, which end a stream.
    fn position(&self, index: usize) -> (usize, usize, usize) {
        let before = &self.text.as_bytes()[..index];
        let line = self.base_line + memchr::memchr_iter(b'\n', before).count();
        let column = match memchr::memrchr(b'\n', before) {
            Some(newline) => index - newline,
            None => self.base_offset + index - self.line_start + 1,
        };
        (self.base_offset + index, line, column)
    }

    /// Moves an error located relative to `text[frame_start..]` to the
    /// stream (`track_lines` only).
    fn rebase(&self, error: Error, frame_start: usize) -> Error {
        let (offset, line, column) = self.position(frame_start);
        error.rebase(offset, line, column)
    }

    /// Drops consumed text once it is at least half of the buffer, so the
    /// buffer stays bounded by the largest frame plus one read and each byte
    /// is moved at most a constant number of times.
    fn compact(&mut self) {
        if self.start == 0 || self.start < self.text.len() / 2 {
            return;
        }
        if self.track_lines {
            let drained = &self.text.as_bytes()[..self.start];
            self.base_line += memchr::memchr_iter(b'\n', drained).count();
            if let Some(newline) = memchr::memrchr(b'\n', drained) {
                self.line_start = self.base_offset + newline + 1;
            }
        }
        self.text.drain(..self.start);
        self.base_offset += self.start;
        self.start = 0;
    }

    /// Reads once (retrying `Interrupted`) and appends the valid UTF-8 part
    /// of what was read. Asks for at least `want` bytes so a growing frame
    /// doubles the buffer instead of growing it by a fixed step.
    fn fill(&mut self, want: usize) -> io::Result<()>
    where
        R: Read,
    {
        debug_assert!(!self.eof && !self.invalid);
        self.compact();
        let size = want.max(READ_SIZE);
        let end = self.pending + size;
        if self.raw.len() < end {
            self.raw.resize(end, 0);
        }
        let read = loop {
            match self.reader.read(&mut self.raw[self.pending..end]) {
                Ok(read) => break read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        };
        if read == 0 {
            self.eof = true;
            if self.pending != 0 {
                // An incomplete sequence at the end of input.
                self.invalid = true;
                self.rest.extend_from_slice(&self.raw[..self.pending]);
                self.pending = 0;
            }
            return Ok(());
        }
        let filled = self.pending + read;
        match crate::utf8::from_utf8(&self.raw[..filled]) {
            Ok(text) => {
                self.text.push_str(text);
                self.pending = 0;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Ok(text) = crate::utf8::from_utf8(&self.raw[..valid]) {
                    self.text.push_str(text);
                }
                if error.error_len().is_none() {
                    // A sequence split by the read; finish it next time.
                    self.raw.copy_within(valid..filled, 0);
                    self.pending = filled - valid;
                } else {
                    self.invalid = true;
                    self.rest.extend_from_slice(&self.raw[valid..filled]);
                    self.pending = 0;
                }
            }
        }
        Ok(())
    }

    /// The reader and the bytes read from it that were not consumed.
    fn into_parts(self) -> (R, Vec<u8>) {
        let mut bytes = self.text.as_bytes()[self.start..].to_vec();
        bytes.extend_from_slice(&self.raw[..self.pending]);
        bytes.extend_from_slice(&self.rest);
        (self.reader, bytes)
    }
}

/// Converts a read failure; only `WouldBlock` leaves the stream usable.
fn read_error(error: io::Error, failed: &mut bool) -> Error {
    if error.kind() != io::ErrorKind::WouldBlock {
        *failed = true;
    }
    Error::from(error)
}

/// The error for a line that runs into invalid UTF-8: `line` is the valid text
/// read so far, `tail` starts at the bad sequence. A line cut off inside a
/// character at the end of the input is a truncated value like any other.
#[cold]
fn invalid_line<T: DeserializeOwned>(line: &[u8], tail: &[u8], limits: Limits) -> Error {
    let cut_off = core::str::from_utf8(tail)
        .err()
        .is_some_and(|err| err.valid_up_to() == 0 && err.error_len().is_none());
    if cut_off {
        let mut bytes = line.to_vec();
        bytes.extend_from_slice(tail);
        if let Err(err) = core::str::from_utf8(&bytes) {
            return crate::error::invalid_utf8(&bytes, err, |text| {
                from_str_with::<T>(text, limits)
            });
        }
    }
    Error::syntax(INVALID_UTF8, line, line.len())
}

/// Reads [JSON Lines](https://jsonlines.org/): one JSON value per line.
///
/// See [`JsonLines`].
pub fn json_lines<R: Read, T: DeserializeOwned>(reader: R) -> JsonLines<R, T> {
    json_lines_with(reader, Limits::DEFAULT)
}

/// Like [`json_lines`], with explicit limits. [`Limits::max_input`] applies
/// to each line and bounds the memory a line may take.
pub fn json_lines_with<R: Read, T: DeserializeOwned>(reader: R, limits: Limits) -> JsonLines<R, T> {
    JsonLines {
        input: Input::new(reader, false),
        limits,
        line: 0,
        searched: 0,
        failed: false,
        output: PhantomData,
    }
}

/// An iterator over the values of a JSON Lines reader, created by
/// [`json_lines`] or [`json_lines_with`].
///
/// Each `\n`-terminated line holds one JSON value, parsed like
/// [`from_str_with`](crate::from_str_with): a second value on the same line
/// is a `trailing characters` error. One `\r` before the `\n` is stripped,
/// lines that hold only whitespace are skipped, and a last line without `\n`
/// is parsed at the end of input.
///
/// Error positions refer to the whole stream: the line number counts every
/// line read, and the byte offset counts every byte. Because lines frame the
/// values unambiguously, the iterator **continues** after a line with a
/// syntax or data error, which suits logs. It stops for good after a read
/// failure, after a line longer than [`Limits::max_input`] (a
/// [`ErrorCategory::Limit`](crate::ErrorCategory::Limit) error), and at input
/// that is not UTF-8. A read that fails with `ErrorKind::WouldBlock` is
/// returned as an error, and the next call resumes where it left off.
///
/// The reader is read in 64 KiB pieces; wrapping it in a `BufReader` only
/// adds a copy.
///
/// ```
/// use blazingly_json::{json_lines, Value};
///
/// let input = b"{\"id\":1}\r\n\n{\"id\":2}\nnot json\n{\"id\":3}";
/// let mut lines = json_lines::<_, Value>(&input[..]);
/// assert_eq!(lines.next().unwrap().unwrap()["id"], 1);
/// assert_eq!(lines.next().unwrap().unwrap()["id"], 2);
/// let error = lines.next().unwrap().unwrap_err();
/// assert_eq!((error.line(), error.column()), (4, 1));
/// assert_eq!(lines.next().unwrap().unwrap()["id"], 3);
/// assert!(lines.next().is_none());
/// ```
pub struct JsonLines<R, T> {
    input: Input<R>,
    limits: Limits,
    /// Lines read so far, including blank ones.
    line: usize,
    /// How far past `input.start` the search for `\n` has already looked.
    searched: usize,
    failed: bool,
    output: PhantomData<fn() -> T>,
}

// Manual, so neither `R` nor `T` needs `Debug`; buffered input is not printed.
impl<R, T> fmt::Debug for JsonLines<R, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("JsonLines")
            .field("line", &self.line)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}
impl<R, T> JsonLines<R, T> {
    /// The number of lines read so far: the line of the value or error last
    /// returned (blank lines are counted).
    #[must_use]
    pub const fn line_number(&self) -> usize {
        self.line
    }

    /// The underlying reader.
    #[must_use]
    pub const fn get_ref(&self) -> &R {
        &self.input.reader
    }

    /// Returns the reader and the bytes read from it that no returned line
    /// consumed.
    #[must_use]
    pub fn into_inner(self) -> (R, Vec<u8>) {
        self.input.into_parts()
    }

    /// An error positioned at the start of the line that begins at `start`.
    fn line_error(&mut self, error: Error, start: usize) -> Error {
        self.failed = true;
        error.rebase(self.input.offset(start), self.line + 1, 1)
    }
}

impl<R: Read, T: DeserializeOwned> Iterator for JsonLines<R, T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        loop {
            let start = self.input.start;
            let rest = &self.input.text.as_bytes()[start..];
            let (len, newline) = if let Some(found) = memchr::memchr(b'\n', &rest[self.searched..])
            {
                (self.searched + found, true)
            } else {
                self.searched = rest.len();
                if rest.len() > self.limits.max_input.saturating_add(1) {
                    let error = Error::limit_at(INPUT_LIMIT, rest, 0);
                    return Some(Err(self.line_error(error, start)));
                }
                if self.input.invalid {
                    let error = invalid_line::<T>(rest, &self.input.rest, self.limits);
                    return Some(Err(self.line_error(error, start)));
                }
                if !self.input.eof {
                    if let Err(error) = self.input.fill(0) {
                        return Some(Err(read_error(error, &mut self.failed)));
                    }
                    continue;
                }
                if rest.is_empty() {
                    return None;
                }
                (rest.len(), false)
            };
            self.searched = 0;
            self.line += 1;
            self.input.start = start + len + usize::from(newline);
            let mut line = &self.input.text[start..start + len];
            if newline {
                line = line.strip_suffix('\r').unwrap_or(line);
            }
            if line.len() <= self.limits.max_input && line.bytes().all(is_whitespace) {
                continue;
            }
            let result = from_str_with::<T>(line, self.limits)
                .map_err(|error| error.rebase(self.input.offset(start), self.line, 1));
            if let Err(error) = &result {
                if error.category() == ErrorCategory::Limit {
                    self.failed = true;
                }
            }
            return Some(result);
        }
    }
}

impl<R: Read, T: DeserializeOwned> FusedIterator for JsonLines<R, T> {}

/// Reads whitespace-separated JSON values from a reader, like `serde_json`'s
/// `Deserializer::from_reader(reader).into_iter()`.
///
/// See [`ReaderStream`].
pub fn stream_from_reader<R: Read, T: DeserializeOwned>(reader: R) -> ReaderStream<R, T> {
    stream_from_reader_with(reader, Limits::DEFAULT)
}

/// Like [`stream_from_reader`], with explicit limits. [`Limits::max_input`]
/// applies to each value and bounds the memory a value may take; the other
/// limits also apply per value.
pub fn stream_from_reader_with<R: Read, T: DeserializeOwned>(
    reader: R,
    limits: Limits,
) -> ReaderStream<R, T> {
    ReaderStream {
        input: Input::new(reader, true),
        limits,
        frame_limits: limits.max_input(usize::MAX),
        offset: 0,
        failed: false,
        output: PhantomData,
    }
}

/// An iterator over whitespace-separated JSON values read from a reader,
/// created by [`stream_from_reader`] or [`stream_from_reader_with`].
///
/// It returns the same values and the same first error (category, line,
/// column and byte offset, all relative to the whole stream) as
/// [`Deserializer::into_iter`](crate::Deserializer::into_iter) over the same
/// bytes, however the reader splits them: `1 2`, `{}{}` and `[1][2]` are two
/// values each, and `12a` is a `trailing characters` error. The stream stops
/// for good after its first error, except a read failing with
/// `ErrorKind::WouldBlock`: that is returned as an error and the next call
/// resumes. Reads interrupted with `ErrorKind::Interrupted` are retried. Input
/// that is not UTF-8 ends the stream with an error when the value that
/// reaches it is parsed; the values before it are returned.
///
/// The reader is read in 64 KiB pieces (more while one value keeps growing),
/// so it needs no `BufReader`. Each value is parsed straight from the buffer
/// once it is complete; only a value that a read cut in two is first framed
/// to find its end. A single value is buffered whole: bound it with
/// [`Limits::max_input`] through [`stream_from_reader_with`].
///
/// Like `serde_json`, a number or literal at the end of what has been read
/// so far (`123` could go on as `1234`) is returned only after the next byte
/// or the end of input arrives, so on a connection that stays open the last
/// such value waits for more input. Terminate values with a newline, or use
/// [`json_lines`], for request/response sockets.
///
/// ```
/// use blazingly_json::{stream_from_reader, Value};
///
/// let input = b"{\"id\":1} [2]\n\"three\" 4";
/// let mut stream = stream_from_reader::<_, Value>(&input[..]);
/// assert_eq!(stream.next().unwrap().unwrap()["id"], 1);
/// assert_eq!(stream.byte_offset(), 8);
/// assert_eq!(stream.next().unwrap().unwrap()[0], 2);
/// assert_eq!(stream.next().unwrap().unwrap(), "three");
/// assert_eq!(stream.next().unwrap().unwrap(), 4);
/// assert!(stream.next().is_none());
/// ```
pub struct ReaderStream<R, T> {
    input: Input<R>,
    limits: Limits,
    /// `limits` without `max_input`, which the stream applies per value.
    frame_limits: Limits,
    offset: usize,
    failed: bool,
    output: PhantomData<fn() -> T>,
}

// Manual, so neither `R` nor `T` needs `Debug`; buffered input is not printed.
impl<R, T> fmt::Debug for ReaderStream<R, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ReaderStream")
            .field("byte_offset", &self.offset)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}
/// The outcome of parsing one value from the front of a buffer; positions
/// are relative to the buffer.
enum Parsed<T> {
    /// The value, its length, and the error for a number or literal that is
    /// followed by a byte it may not touch.
    Value(T, usize, Option<Error>),
    Failed(Error),
}

fn parse_frame<T: DeserializeOwned>(text: &str, first: u8, limits: Limits) -> Parsed<T> {
    let mut de = Deserializer::from_str_with(text, limits);
    match de.deserialize_next::<T>() {
        Ok(value) => {
            let trailing = if de.after_value_ok(first) {
                None
            } else {
                Some(de.trailing_characters())
            };
            Parsed::Value(value, de.index(), trailing)
        }
        Err(error) => Parsed::Failed(error),
    }
}

impl<R, T> ReaderStream<R, T> {
    /// Stream offset with the meaning of
    /// [`StreamDeserializer::byte_offset`](crate::StreamDeserializer::byte_offset):
    /// the end of the last value returned, the end of the input after the
    /// stream has returned `None`, or the start of the value that failed.
    #[must_use]
    pub const fn byte_offset(&self) -> usize {
        self.offset
    }

    /// The underlying reader.
    #[must_use]
    pub const fn get_ref(&self) -> &R {
        &self.input.reader
    }

    /// Returns the reader and the bytes read from it that were not consumed:
    /// what follows the last value returned, or, after an error, the value
    /// that failed and what follows it.
    #[must_use]
    pub fn into_inner(self) -> (R, Vec<u8>) {
        self.input.into_parts()
    }

    /// Ends the stream with an error located relative to `text[start..]`.
    fn fail_at(&mut self, error: Error, start: usize) -> Error {
        self.failed = true;
        // Input that ends inside a character: the value was cut short, and
        // the end of the input is past the bytes of that character.
        let error = if self.input.invalid && self.input.eof {
            error.eof_past(self.input.rest.len())
        } else {
            error
        };
        self.input.rebase(error, start)
    }

    fn limit_error(&mut self, start: usize) -> Error {
        let error = Error::limit_at(INPUT_LIMIT, &self.input.text.as_bytes()[start..], 0);
        self.fail_at(error, start)
    }

    /// The error for a value that runs into invalid UTF-8 at the end of
    /// `text`.
    fn invalid_utf8(&mut self, start: usize) -> Error {
        let frame = &self.input.text.as_bytes()[start..];
        let error = Error::syntax(INVALID_UTF8, frame, frame.len());
        self.fail_at(error, start)
    }

    fn fill(&mut self, want: usize) -> Result<()>
    where
        R: Read,
    {
        self.input
            .fill(want)
            .map_err(|error| read_error(error, &mut self.failed))
    }

    /// Skips whitespace, reading as needed. Returns the first byte of the
    /// next value, or `None` at a clean end of input.
    fn skip_whitespace(&mut self) -> Result<Option<u8>>
    where
        R: Read,
    {
        loop {
            let bytes = self.input.text.as_bytes();
            let mut index = self.input.start;
            while bytes.get(index).copied().is_some_and(is_whitespace) {
                index += 1;
            }
            let next = bytes.get(index).copied();
            self.input.start = index;
            if next.is_some() {
                return Ok(next);
            }
            if self.input.invalid {
                return Err(self.invalid_utf8(index));
            }
            if self.input.eof {
                self.offset = self.input.offset(index);
                return Ok(None);
            }
            self.fill(0)?;
        }
    }

    /// Returns a parsed value and consumes it, or the error that ends the
    /// stream for it.
    fn accept(&mut self, value: T, len: usize, trailing: Option<Error>) -> Result<Option<T>> {
        let start = self.input.start;
        if len > self.limits.max_input {
            return Err(self.limit_error(start));
        }
        self.offset = self.input.offset(start + len);
        if let Some(error) = trailing {
            return Err(self.fail_at(error, start));
        }
        self.input.start = start + len;
        Ok(Some(value))
    }
}

impl<R: Read, T: DeserializeOwned> ReaderStream<R, T> {
    fn step(&mut self) -> Result<Option<T>> {
        let Some(first) = self.skip_whitespace()? else {
            return Ok(None);
        };
        let start = self.input.start;
        self.offset = self.input.offset(start);

        // Fast path: parse what is buffered. Only a value that is still
        // being read can fail or end ambiguously at the end of the window.
        let available = self.input.text.len() - start;
        let mut window = available.min(self.limits.max_input.saturating_add(1));
        while !self.input.text.is_char_boundary(start + window) {
            window -= 1;
        }
        let whole = window == available && self.input.eof;
        match parse_frame::<T>(
            &self.input.text[start..start + window],
            first,
            self.frame_limits,
        ) {
            Parsed::Value(value, len, trailing) => {
                if len < window || matches!(first, b'{' | b'[' | b'"') || whole {
                    return self.accept(value, len, trailing);
                }
            }
            Parsed::Failed(error) => {
                if whole {
                    return Err(self.fail_at(error, start));
                }
            }
        }

        // Slow path: frame the value, reading until it is complete, then
        // parse it once.
        let mut framer = Framer::new(first);
        loop {
            let start = self.input.start;
            let frame = &self.input.text.as_bytes()[start..];
            let complete = framer.scan(frame, self.input.eof);
            let len = complete.unwrap_or(frame.len());
            if len > self.limits.max_input {
                return Err(self.limit_error(start));
            }
            if complete.is_some() || self.input.eof {
                break;
            }
            if self.input.invalid {
                return Err(self.invalid_utf8(start));
            }
            let want = frame.len();
            self.fill(want)?;
        }
        let start = self.input.start;
        match parse_frame::<T>(&self.input.text[start..], first, self.frame_limits) {
            Parsed::Value(value, len, trailing) => self.accept(value, len, trailing),
            Parsed::Failed(error) => Err(self.fail_at(error, start)),
        }
    }
}

impl<R: Read, T: DeserializeOwned> Iterator for ReaderStream<R, T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        self.step().transpose()
    }
}

impl<R: Read, T: DeserializeOwned> FusedIterator for ReaderStream<R, T> {}
