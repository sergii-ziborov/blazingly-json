//! Streaming the elements of a top-level JSON array from a reader, one at a
//! time, without buffering the array.
//!
//! See [`array_from_reader`] and [`ArrayStream`]. The code works with
//! `std::io::Read` and, without `std`, with the crate's own
//! [`io::Read`](crate::io::Read).

use core::fmt;
use core::iter::FusedIterator;
use core::marker::PhantomData;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::Deserialize;

use crate::de::Deserializer;
use crate::input::{read_error, Input, Next, INPUT_LIMIT, INVALID_UTF8};
use crate::io::{self, Read};
use crate::prelude::*;
use crate::stream::Framer;
use crate::{Error, Limits, Result};

const DEPTH_LIMIT: &str = "recursion limit exceeded";
const EXPECTED_COMMA: &str = "expected `,`";
const TRAILING_COMMA: &str = "trailing comma in array";
const TRAILING: &str = "trailing characters";

/// Reads the elements of a top-level JSON array from a reader, one at a time.
///
/// See [`ArrayStream`] for the contract.
pub fn array_from_reader<R: Read, T: DeserializeOwned>(reader: R) -> ArrayStream<R, T> {
    array_from_reader_with(reader, Limits::DEFAULT)
}

/// Like [`array_from_reader`], with explicit limits. [`Limits::max_input`]
/// applies to each element and bounds the memory an element may take; see
/// [`ArrayStream`] for how every limit applies.
pub fn array_from_reader_with<R: Read, T: DeserializeOwned>(
    reader: R,
    limits: Limits,
) -> ArrayStream<R, T> {
    ArrayStream {
        input: Input::new(reader, true),
        limits,
        // Each element is a document of its own, one level inside the array.
        element_limits: limits
            .max_input(usize::MAX)
            .max_depth(limits.max_depth.saturating_sub(1)),
        state: State::Open,
        framer: None,
        offset: 0,
        output: PhantomData,
    }
}

/// An iterator over the elements of a top-level JSON array read from a
/// reader, created by [`array_from_reader`] or [`array_from_reader_with`].
///
/// Where [`from_reader`](crate::from_reader) buffers the whole input before it
/// parses `Vec<T>`, this returns each element as soon as it is complete, so
/// memory stays proportional to the largest element, not to the array.
///
/// **Same result as `Vec<T>`.** For input that is UTF-8, and however the reader
/// splits it, the stream returns the elements that
/// [`from_slice_with::<Vec<T>>`](crate::from_slice_with) would return and then
/// the same first error: the same category, message, line, column and byte
/// offset, all relative to the whole input. Elements before an error are
/// returned first. A top-level value that is not an array, a missing `,`, a
/// trailing comma, a missing `]` and data after the `]` are errors exactly as
/// they are for `Vec<T>`. An error that `T` itself raises through
/// `serde::de::Error::custom` is positioned after the `,` or `]` that follows
/// the element, as `from_slice` does. Input that is not UTF-8 is reported when
/// the stream reaches it, so an earlier error in the document wins over it
/// (`from_slice` reports the bad byte first).
///
/// **Stream behaviour.**
///
/// - The stream is fused: after the first error and after `None` it returns
///   `None`. An error from the reader with `ErrorKind::WouldBlock` is the
///   exception: it is returned as an error, nothing is lost, and the next call
///   resumes (even in the middle of an element). `ErrorKind::Interrupted` is
///   retried.
/// - After the closing `]` the reader is read to its end, and only whitespace
///   may follow, as for `from_slice`. On a connection that stays open the
///   stream therefore waits for the end of the input before it returns `None`.
/// - The reader is read in 64 KiB pieces, so it needs no `BufReader`. An
///   element is parsed straight from the buffer once it is complete; one that
///   a read cut in two is first framed to find its end, so the cost per
///   element is at most three passes over it, however many reads it takes.
///   After a large element the buffer is shrunk again.
/// - Elements must own their data (`DeserializeOwned`); `Box<RawValue>` works.
///
/// **Limits.** Each element is treated as a document of its own, one level
/// inside the array, as [`stream_from_reader`](crate::stream_from_reader) does
/// for its values:
///
/// - [`Limits::max_input`] bounds the bytes of one element (the whole input is
///   not counted), and at most that much plus 64 KiB is buffered. An element
///   longer than the limit is an [`ErrorCategory::Limit`] error at its first
///   byte; whitespace, separators and brackets are not counted, and neither is
///   junk after a number or literal (`1x`: the element is `1`, and `x` is the
///   next error). To bound the
///   whole input, wrap the reader in `Read::take`: the cut is then an
///   [`ErrorCategory::Eof`] error.
/// - [`Limits::max_depth`] counts the enclosing array: with `max_depth(0)` the
///   error is at the byte after `[`, as for `from_slice`.
/// - [`Limits::max_string`], [`Limits::max_number`] and
///   [`Limits::max_collection`] apply inside each element as they do for
///   `from_slice`. **The number of elements is not limited**: that is what a
///   stream is for, and counting costs no memory; use `Iterator::take`. A huge
///   string with a small `max_string` is still buffered, up to `max_input`,
///   before the error: set `max_input` to bound memory.
///
/// ```
/// use blazingly_json::{array_from_reader, Value};
///
/// let input = b"[{\"id\":1},\n {\"id\":2}]\n";
/// let mut ids = Vec::new();
/// for item in array_from_reader::<_, Value>(&input[..]) {
///     ids.push(item?["id"].as_u64().unwrap());
/// }
/// assert_eq!(ids, [1, 2]);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
///
/// [`ErrorCategory::Limit`]: crate::ErrorCategory::Limit
/// [`ErrorCategory::Eof`]: crate::ErrorCategory::Eof
pub struct ArrayStream<R, T> {
    input: Input<R>,
    limits: Limits,
    /// What an element is parsed with: `limits` without `max_input` (applied
    /// per element by the stream) and one level of depth less.
    element_limits: Limits,
    state: State,
    /// The framer of an element that is being read, kept so that a
    /// `WouldBlock` in the middle of the element resumes the scan.
    framer: Option<Framer>,
    offset: usize,
    output: PhantomData<fn() -> T>,
}

// Manual, so neither `R` nor `T` needs `Debug`; buffered input is not printed.
impl<R, T> fmt::Debug for ArrayStream<R, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArrayStream")
            .field("byte_offset", &self.offset)
            .field(
                "finished",
                &matches!(self.state, State::Done | State::Failed),
            )
            .finish_non_exhaustive()
    }
}

enum State {
    /// Before the `[`.
    Open,
    /// A top-level value that is not an array: frame it, then report why.
    NotArray,
    /// Just after the `[`: an element or `]`.
    AfterOpen,
    /// Just after a `,`: an element (`]` is a trailing comma).
    AfterComma,
    /// An element starts at `input.start` (its framer may be running).
    Element,
    /// After an element: `,` or `]`.
    AfterElement,
    /// `T` raised an unlocated error after reading its element. `from_slice`
    /// positions it after the look-ahead for the `,` or `]`, so the stream
    /// does the same look-ahead before it reports the error.
    Locating {
        error: Error,
        after_comma: bool,
    },
    /// After the `]`: only whitespace may follow.
    AfterClose,
    Done,
    Failed,
}

impl<R, T> ArrayStream<R, T> {
    /// The stream offset just past the last element returned (0 before the
    /// first), or the end of the input once the stream has returned `None`.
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
    /// what follows the last element returned (separators included), or,
    /// after an error, the input from where the stream stopped.
    #[must_use]
    pub fn into_inner(self) -> (R, Vec<u8>) {
        self.input.into_parts()
    }

    /// Ends the stream with an error located relative to `text[at..]`.
    fn fail_at(&mut self, error: Error, at: usize) -> Error {
        self.state = State::Failed;
        // Input that ends inside a character: the document was cut short, and
        // the end of the input is past the bytes of that character.
        let error = if self.input.invalid && self.input.eof {
            error.eof_past(self.input.rest.len())
        } else {
            error
        };
        self.input.rebase(error, at)
    }

    /// A grammar error at `input.start`, which is the end of the input when
    /// `at_end` (then it is an `Eof` error).
    fn grammar_error(&mut self, message: &'static str, at_end: bool) -> Error {
        let error = if at_end {
            Error::eof(message, b"", 0)
        } else {
            Error::syntax(message, b"", 0)
        };
        let at = self.input.start;
        self.fail_at(error, at)
    }

    fn limit_error(&mut self, start: usize) -> Error {
        let error = Error::limit_at(INPUT_LIMIT, &self.input.text.as_bytes()[start..], 0);
        self.fail_at(error, start)
    }

    /// The error for input that is not UTF-8 at `input.start`, the end of the
    /// valid text.
    fn invalid_utf8(&mut self) -> Error {
        let at = self.input.start;
        self.fail_at(Error::syntax(INVALID_UTF8, b"", 0), at)
    }

    /// Converts a read failure; only `WouldBlock` leaves the stream usable.
    fn io<V>(&mut self, result: io::Result<V>) -> Result<V> {
        result.map_err(|error| {
            let mut failed = false;
            let error = read_error(error, &mut failed);
            if failed {
                self.state = State::Failed;
            }
            error
        })
    }
}

/// `Vec<T>`'s error for a top-level value that is not an array.
struct SeqProbe;

impl<'de> Deserialize<'de> for SeqProbe {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> core::result::Result<Self, D::Error> {
        deserializer.deserialize_seq(IgnoredAny).map(|_| Self)
    }
}

/// Parses the element at the front of `text`. Returns the value and the bytes
/// it took, or the error and the position the parser reached. It calls
/// `T::deserialize` directly, not through `deserialize_next`, so that an
/// error `T` raises through `Error::custom` stays unlocated: the stream
/// positions it like `from_slice` does for an element of a `Vec`.
fn parse_element<T: DeserializeOwned>(
    text: &str,
    limits: Limits,
) -> core::result::Result<(T, usize), (Error, usize)> {
    let mut deserializer = Deserializer::from_str_with(text, limits);
    match T::deserialize(&mut deserializer) {
        Ok(value) => Ok((value, deserializer.index())),
        Err(error) => Err((error, deserializer.index())),
    }
}

impl<R: Read, T: DeserializeOwned> ArrayStream<R, T> {
    fn fill(&mut self) -> Result<()> {
        let result = self.input.fill(0);
        self.io(result)
    }

    fn skip_whitespace(&mut self) -> Result<Next> {
        let result = self.input.skip_whitespace();
        self.io(result)
    }

    fn step(&mut self) -> Result<Option<T>> {
        loop {
            match self.state {
                State::Open => match self.skip_whitespace()? {
                    Next::Byte(b'[') => {
                        self.input.start += 1;
                        if self.limits.max_depth == 0 {
                            let after_open = self.input.start;
                            return Err(
                                self.fail_at(Error::limit_at(DEPTH_LIMIT, b"", 0), after_open)
                            );
                        }
                        self.state = State::AfterOpen;
                    }
                    Next::Invalid => return Err(self.invalid_utf8()),
                    _ => self.state = State::NotArray,
                },
                State::NotArray => return Err(self.not_an_array()?),
                State::AfterOpen | State::AfterComma => {
                    let after_open = matches!(self.state, State::AfterOpen);
                    match self.skip_whitespace()? {
                        Next::Byte(b']') if after_open => {
                            self.input.start += 1;
                            self.state = State::AfterClose;
                        }
                        Next::Byte(b']') => return Err(self.grammar_error(TRAILING_COMMA, false)),
                        Next::Invalid => return Err(self.invalid_utf8()),
                        // A byte, or the end: the element parser reports it.
                        _ => self.state = State::Element,
                    }
                }
                State::Element => {
                    if let Some(value) = self.element()? {
                        return Ok(Some(value));
                    }
                }
                State::AfterElement => match self.skip_whitespace()? {
                    Next::Byte(b',') => {
                        self.input.start += 1;
                        self.state = State::AfterComma;
                    }
                    Next::Byte(b']') => {
                        self.input.start += 1;
                        self.state = State::AfterClose;
                    }
                    Next::Byte(_) => return Err(self.grammar_error(EXPECTED_COMMA, false)),
                    Next::End | Next::CutOff => {
                        return Err(self.grammar_error(EXPECTED_COMMA, true));
                    }
                    Next::Invalid => return Err(self.invalid_utf8()),
                },
                State::Locating { after_comma, .. } => {
                    let next = self.skip_whitespace()?;
                    match (after_comma, next) {
                        (false, Next::Byte(b']')) => self.input.start += 1,
                        (false, Next::Byte(b',')) => {
                            self.input.start += 1;
                            if let State::Locating { after_comma, .. } = &mut self.state {
                                *after_comma = true;
                            }
                            continue;
                        }
                        _ => {}
                    }
                    let State::Locating { error, .. } =
                        core::mem::replace(&mut self.state, State::Failed)
                    else {
                        return Ok(None);
                    };
                    let (offset, line, column) = self.input.position(self.input.start);
                    return Err(error.fix_position_at(offset, line, column));
                }
                State::AfterClose => match self.skip_whitespace()? {
                    Next::End => {
                        self.offset = self.input.offset(self.input.start);
                        self.state = State::Done;
                        return Ok(None);
                    }
                    Next::Byte(_) => return Err(self.grammar_error(TRAILING, false)),
                    Next::Invalid | Next::CutOff => return Err(self.invalid_utf8()),
                },
                State::Done | State::Failed => return Ok(None),
            }
        }
    }

    /// Reads the element at `input.start`. `Some` is the element; `None` means
    /// the stream moved to `Locating`.
    fn element(&mut self) -> Result<Option<T>> {
        let start = self.input.start;
        let first = self.input.text.as_bytes().get(start).copied();
        if self.framer.is_none() {
            // Fast path: parse what is buffered. Only an element that is still
            // being read can fail or end ambiguously at the end of the window.
            let available = self.input.text.len() - start;
            let mut window = available.min(self.limits.max_input.saturating_add(1));
            while !self.input.text.is_char_boundary(start + window) {
                window -= 1;
            }
            let whole = window == available && self.input.eof;
            match parse_element::<T>(&self.input.text[start..start + window], self.element_limits) {
                Ok((value, len))
                    if len < window || matches!(first, Some(b'{' | b'[' | b'"')) || whole =>
                {
                    return self.accept(value, len).map(Some);
                }
                Err((error, end)) if whole => return self.element_error(error, end),
                _ => {}
            }
        }

        // Slow path: frame the element, reading until it is complete, then
        // parse it once.
        self.frame(first.unwrap_or(b' '))?;
        let start = self.input.start;
        match parse_element::<T>(&self.input.text[start..], self.element_limits) {
            Ok((value, len)) => self.accept(value, len).map(Some),
            Err((error, end)) => self.element_error(error, end),
        }
    }

    /// Reads until the element at `input.start` is complete (or the input
    /// ends). A `WouldBlock` keeps the framer, so the next call resumes the
    /// scan where it stopped.
    fn frame(&mut self, first: u8) -> Result<()> {
        let mut framer = self.framer.take().unwrap_or_else(|| Framer::new(first));
        loop {
            // Compaction in `fill` may move `start`; the framer's progress is
            // relative to it.
            let start = self.input.start;
            let frame = &self.input.text.as_bytes()[start..];
            let complete = framer.scan(frame, self.input.eof);
            if complete.unwrap_or(frame.len()) > self.limits.max_input {
                // A number or literal is framed up to the next whitespace or
                // separator, junk included (`1aaaa`), but it is parsed up to
                // the junk: when that is within the limit it is the element,
                // and the junk the next error, as when the read was not cut.
                let window = self.limits.max_input.saturating_add(1);
                if self.ends_before(start, window) {
                    return Ok(());
                }
                return Err(self.limit_error(start));
            }
            if complete.is_some() || self.input.eof {
                return Ok(());
            }
            if self.input.invalid {
                // Likewise before the bad byte: an element that ends earlier
                // is returned, and the error is the one that follows it.
                if self.ends_before(start, usize::MAX) {
                    return Ok(());
                }
                let frame = &self.input.text.as_bytes()[start..];
                let error = Error::syntax(INVALID_UTF8, frame, frame.len());
                return Err(self.fail_at(error, start));
            }
            if let Err(error) = self.fill() {
                self.framer = Some(framer);
                return Err(error);
            }
        }
    }

    /// Whether the element at `start` ends before the first `window` bytes
    /// of the buffered text are over, so that nothing that follows can change
    /// it: the parser stopped short of the window, as in the fast path.
    fn ends_before(&self, start: usize, window: usize) -> bool {
        let text = &self.input.text;
        let mut window = window.min(text.len() - start);
        while !text.is_char_boundary(start + window) {
            window -= 1;
        }
        matches!(
            parse_element::<T>(&text[start..start + window], self.element_limits),
            Ok((_, len)) if len < window
        )
    }

    /// Consumes a parsed element of `len` bytes and returns it.
    fn accept(&mut self, value: T, len: usize) -> Result<T> {
        if len > self.limits.max_input {
            let start = self.input.start;
            return Err(self.limit_error(start));
        }
        self.input.start += len;
        self.offset = self.input.offset(self.input.start);
        self.state = State::AfterElement;
        self.input.release();
        Ok(value)
    }

    /// The element failed to parse. A located error ends the stream; one that
    /// `T` raised after it had read its element is located after the look-ahead.
    fn element_error(&mut self, error: Error, end: usize) -> Result<Option<T>> {
        if error.byte_offset().is_some() || error.is_io() {
            let start = self.input.start;
            return Err(self.fail_at(error, start));
        }
        self.input.start += end;
        self.state = State::Locating {
            error,
            after_comma: false,
        };
        Ok(None)
    }

    /// The error for a top-level value that is not an array: what `Vec<T>`
    /// reports. A scalar is framed first, because the error depends on all of
    /// it (`1` is a data error, `1.` is `Eof`, `1.x` is a syntax error); the
    /// other values are decided by their first byte.
    fn not_an_array(&mut self) -> Result<Error> {
        let start = self.input.start;
        let first = self.input.text.as_bytes().get(start).copied();
        if let Some(first @ (b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n')) = first {
            self.frame(first)?;
        }
        let start = self.input.start;
        let mut deserializer =
            Deserializer::from_str_with(&self.input.text[start..], self.element_limits);
        let error = match deserializer.deserialize_next::<SeqProbe>() {
            Err(error) => error,
            Ok(_) => Error::syntax("expected an array", b"", 0),
        };
        Ok(self.fail_at(error, start))
    }
}

impl<R: Read, T: DeserializeOwned> Iterator for ArrayStream<R, T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        if matches!(self.state, State::Done | State::Failed) {
            return None;
        }
        self.step().transpose()
    }
}

impl<R: Read, T: DeserializeOwned> FusedIterator for ArrayStream<R, T> {}
