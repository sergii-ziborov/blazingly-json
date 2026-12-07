//! Parsing from `std::io::Read` (`std` only).
//!
//! [`from_reader`] buffers the whole input and then uses the slice parser:
//! that is faster than reading byte by byte, and like `serde_json`'s
//! `from_reader` it has to read to the end anyway to reject trailing data.
//! The streams read in 64 KiB pieces and parse each value from their buffer,
//! so none of these functions needs a `BufReader`; one only adds a copy.

use std::io::Read;

use serde::de::DeserializeOwned;

use crate::{from_slice_with, Error, Limits, Result};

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
            return Err(Error::limit_at("input exceeds configured limit", &bytes, 0));
        }
    }
    from_slice_with(&bytes, limits)
}
