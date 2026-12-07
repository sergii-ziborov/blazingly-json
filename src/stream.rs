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
