//! Iterators over a sequence of JSON values.
//!
//! [`StreamDeserializer`] walks whitespace-separated values in one slice. The
//! reader-based streams (`std` only) live in `read.rs` and share the
//! [`Framer`] below.

use core::iter::FusedIterator;
use core::marker::PhantomData;

use serde::Deserialize;

use crate::de::Deserializer;
use crate::Result;

/// An iterator over whitespace-separated JSON values in one input, created by
/// [`Deserializer::into_iter`].
///
/// It follows `serde_json`'s `StreamDeserializer` up to the first error:
///
/// - `1 2`, `{}{}`, `[1][2]`, `1[2]` and `"a""b"` each give two values;
/// - a number or literal followed by a byte other than whitespace or one of
///   `"{}[],:` (`12a`, `truefalse`) gives a `trailing characters` error;
/// - input that holds only whitespace gives no values.
///
/// Unlike `serde_json`, whose behaviour after an error depends on the error,
/// the iterator returns `None` after its first error. Error positions (line,
/// column and byte offset) are relative to the start of the input.
/// [`Limits::max_input`](crate::Limits::max_input) applies to the whole input,
/// as for [`from_slice_with`](crate::from_slice_with).
///
/// ```
/// use blazingly_json::{Deserializer, Value};
///
/// let mut stream = Deserializer::from_str("1 [2] {\"a\":3}").into_iter::<Value>();
/// assert_eq!(stream.next().unwrap().unwrap(), Value::from(1));
/// assert_eq!(stream.byte_offset(), 1);
/// assert!(stream.next().unwrap().unwrap().is_array());
/// assert!(stream.next().unwrap().unwrap().is_object());
/// assert!(stream.next().is_none());
/// ```
pub struct StreamDeserializer<'de, T> {
    de: Deserializer<'de>,
    offset: usize,
    started: bool,
    failed: bool,
    output: PhantomData<fn() -> T>,
}

// Manual, so `T` needs no `Debug`; the input is not printed.
impl<T> core::fmt::Debug for StreamDeserializer<'_, T> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("StreamDeserializer")
            .field("byte_offset", &self.offset)
            .field("failed", &self.failed)
            .finish_non_exhaustive()
    }
}
impl<'de, T> StreamDeserializer<'de, T> {
    pub(crate) fn new(de: Deserializer<'de>) -> Self {
        let offset = de.index();
        Self {
            de,
            offset,
            started: false,
            failed: false,
            output: PhantomData,
        }
    }

    /// Byte offset into the input, with `serde_json`'s meaning: the end of the
    /// last value returned, the end of the input after the iterator has
    /// returned `None`, or the start of the value that failed to parse (for a
    /// `trailing characters` error, the end of the value it follows).
    #[must_use]
    pub const fn byte_offset(&self) -> usize {
        self.offset
    }
}

impl<'de, T: Deserialize<'de>> Iterator for StreamDeserializer<'de, T> {
    type Item = Result<T>;

    fn next(&mut self) -> Option<Result<T>> {
        if self.failed {
            return None;
        }
        if !self.started {
            self.started = true;
            if let Err(error) = self.de.check_input_limit() {
                self.failed = true;
                return Some(Err(error));
            }
        }
        if self.de.at_end() {
            self.offset = self.de.index();
            return None;
        }
        self.offset = self.de.index();
        let first = self.de.current_byte().unwrap_or(b' ');
        match self.de.deserialize_next::<T>() {
            Ok(value) => {
                self.offset = self.de.index();
                if self.de.after_value_ok(first) {
                    Some(Ok(value))
                } else {
                    self.failed = true;
                    Some(Err(self.de.trailing_characters()))
                }
            }
            Err(error) => {
                self.failed = true;
                Some(Err(error))
            }
        }
    }
}

impl<'de, T: Deserialize<'de>> FusedIterator for StreamDeserializer<'de, T> {}

/// Finds where one top-level JSON value ends, without validating it, so a
/// reader stream knows when it has buffered a whole value. It runs only on
/// the reader stream's slow path, after an optimistic parse failed.
///
/// The kind of frame comes from its first byte. A container ends where the
/// count of `{[` minus `}]` outside strings returns to zero; a string ends
/// at its closing quote; a number or literal ends before the next
/// whitespace or one of `{}[],:"` (or at the end of input); and any of
/// `,:]}` is a one-byte frame, so the parser reports it in place. The parser
/// fails inside a frame or ends exactly at its end, so parsing a complete
/// frame gives the same result as parsing the whole input.
///
/// Inside a string the four bytes after `\u` belong to the escape whatever
/// they are, as for the parser, which reads four bytes there: a `"` among
/// them (`"\u12"]`) does not end the string. Were the frame to stop at that
/// quote, the parser would see too few bytes and report an incomplete escape
/// where the whole input has an invalid one.
pub(crate) struct Framer {
    kind: FrameKind,
    depth: usize,
    in_string: bool,
    escaped: bool,
    /// Bytes of a `\u` escape still to skip.
    hex: u8,
    /// Bytes of the frame already scanned.
    scanned: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FrameKind {
    Container,
    String,
    Scalar,
    Single,
}

impl Framer {
    pub(crate) const fn new(first: u8) -> Self {
        let kind = match first {
            b'{' | b'[' => FrameKind::Container,
            b'"' => FrameKind::String,
            b',' | b':' | b']' | b'}' => FrameKind::Single,
            _ => FrameKind::Scalar,
        };
        let string = matches!(kind, FrameKind::String);
        Self {
            kind,
            depth: 0,
            in_string: string,
            escaped: false,
            hex: 0,
            scanned: if string { 1 } else { 0 },
        }
    }

    /// Continues scanning `frame`, which holds every byte of the frame
    /// buffered so far, from its first byte on. Returns the frame's length
    /// once it is complete; `eof` says that no more bytes will follow.
    pub(crate) fn scan(&mut self, frame: &[u8], eof: bool) -> Option<usize> {
        match self.kind {
            FrameKind::Single => Some(1),
            FrameKind::Scalar => {
                let from = self.scanned.min(frame.len());
                if let Some(found) = frame[from..].iter().position(|&byte| {
                    matches!(
                        byte,
                        b' ' | b'\n'
                            | b'\r'
                            | b'\t'
                            | b'{'
                            | b'}'
                            | b'['
                            | b']'
                            | b','
                            | b':'
                            | b'"'
                    )
                }) {
                    return Some(from + found);
                }
                self.scanned = frame.len();
                eof.then_some(frame.len())
            }
            FrameKind::Container | FrameKind::String => self.scan_nested(frame),
        }
    }

    fn scan_nested(&mut self, frame: &[u8]) -> Option<usize> {
        let mut index = self.scanned;
        loop {
            if self.in_string {
                if self.escaped {
                    if index >= frame.len() {
                        break;
                    }
                    self.escaped = false;
                    if frame[index] == b'u' {
                        self.hex = 4;
                    }
                    index += 1;
                }
                if self.hex > 0 {
                    let skipped = usize::from(self.hex).min(frame.len() - index);
                    index += skipped;
                    // At most four, so it fits.
                    self.hex -= u8::try_from(skipped).unwrap_or(4);
                    if self.hex > 0 {
                        break;
                    }
                }
                let Some(found) = memchr::memchr2(b'"', b'\\', &frame[index..]) else {
                    index = frame.len();
                    break;
                };
                index += found + 1;
                if frame[index - 1] == b'\\' {
                    self.escaped = true;
                    continue;
                }
                self.in_string = false;
                if self.depth == 0 {
                    return Some(index);
                }
            } else {
                let Some(&byte) = frame.get(index) else {
                    break;
                };
                index += 1;
                match byte {
                    b'"' => self.in_string = true,
                    b'{' | b'[' => self.depth += 1,
                    b'}' | b']' => {
                        self.depth -= 1;
                        if self.depth == 0 {
                            return Some(index);
                        }
                    }
                    _ => {}
                }
            }
        }
        self.scanned = index;
        None
    }
}
