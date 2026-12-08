//! Parsing from `std::io::Read` (`std` only).
//!
//! [`from_reader`] buffers the whole input and then uses the slice parser:
//! that is faster than reading byte by byte, and like `serde_json`'s
//! `from_reader` it has to read to the end anyway to reject trailing data.
//! The streams read in 64 KiB pieces and parse each value from their buffer,
//! so none of these functions needs a `BufReader`; one only adds a copy.

use core::iter::FusedIterator;
use core::marker::PhantomData;
use std::io::{self, Read};

use serde::de::DeserializeOwned;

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
}

impl<R> Input<R> {
    const fn new(reader: R) -> Self {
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
        }
    }

    /// Stream offset of `text[index]`.
    #[inline]
    const fn offset(&self, index: usize) -> usize {
        self.base_offset + index
    }

    /// Drops consumed text once it is at least half of the buffer, so the
    /// buffer stays bounded by the largest frame plus one read and each byte
    /// is moved at most a constant number of times.
    fn compact(&mut self) {
        if self.start == 0 || self.start < self.text.len() / 2 {
            return;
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
        match core::str::from_utf8(&self.raw[..filled]) {
            Ok(text) => {
                self.text.push_str(text);
                self.pending = 0;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Ok(text) = core::str::from_utf8(&self.raw[..valid]) {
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
        input: Input::new(reader),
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
                    let error = Error::syntax(INVALID_UTF8, rest, rest.len());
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
