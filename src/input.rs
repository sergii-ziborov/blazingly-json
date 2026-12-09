//! The input buffer of the reader streams (`stream_from_reader`,
//! `json_lines`, `array_from_reader`).
//!
//! Generic over [`crate::io::Read`], so it works with `std::io::Read` and, in
//! a `no_std` build, with the crate's own `Read` shim.

use alloc::string::String;
use alloc::vec::Vec;

use crate::io::{self, Read};
use crate::Error;
pub(crate) const INPUT_LIMIT: &str = "input exceeds configured limit";
pub(crate) const INVALID_UTF8: &str = "input is not valid UTF-8";

/// Bytes asked of the reader per read call, unless a frame needs more.
pub(crate) const READ_SIZE: usize = 64 * 1024;

#[inline]
pub(crate) const fn is_whitespace(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
}

/// The input buffer shared by the reader streams: what has been read, kept
/// as validated UTF-8 so each value is parsed in `str` mode without a
/// per-value `from_utf8`.
pub(crate) struct Input<R> {
    pub(crate) reader: R,
    /// Validated text; `text[start..]` has not been consumed yet.
    pub(crate) text: String,
    pub(crate) start: usize,
    /// Read buffer. Its first `pending` bytes are an incomplete UTF-8
    /// sequence carried over from the previous read.
    pub(crate) raw: Vec<u8>,
    pub(crate) pending: usize,
    /// Set at the first invalid UTF-8 sequence (or an incomplete one at the
    /// end of input). Nothing is appended to `text` after it, and the reader
    /// is not read again; `rest` keeps the bytes from that sequence on.
    pub(crate) invalid: bool,
    pub(crate) rest: Vec<u8>,
    /// The reader returned `Ok(0)`.
    pub(crate) eof: bool,
    /// Stream offset of `text[0]`.
    pub(crate) base_offset: usize,
    /// When `track_lines` is set: the line of `text[0]` and the stream offset
    /// at which that line starts, kept up to date while compacting.
    pub(crate) track_lines: bool,
    pub(crate) base_line: usize,
    pub(crate) line_start: usize,
}

impl<R> Input<R> {
    pub(crate) const fn new(reader: R, track_lines: bool) -> Self {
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
    pub(crate) const fn offset(&self, index: usize) -> usize {
        self.base_offset + index
    }

    /// Stream offset, line and column of `text[index]` (`track_lines` only).
    /// Linear in `index`, so it is only used for errors, which end a stream.
    pub(crate) fn position(&self, index: usize) -> (usize, usize, usize) {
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
    pub(crate) fn rebase(&self, error: Error, frame_start: usize) -> Error {
        let (offset, line, column) = self.position(frame_start);
        error.rebase(offset, line, column)
    }

    /// Drops consumed text once it is at least half of the buffer, so the
    /// buffer stays bounded by the largest frame plus one read and each byte
    /// is moved at most a constant number of times.
    pub(crate) fn compact(&mut self) {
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
    pub(crate) fn fill(&mut self, want: usize) -> io::Result<()>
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
    pub(crate) fn into_parts(self) -> (R, Vec<u8>) {
        let mut bytes = self.text.as_bytes()[self.start..].to_vec();
        bytes.extend_from_slice(&self.raw[..self.pending]);
        bytes.extend_from_slice(&self.rest);
        (self.reader, bytes)
    }
}

/// Converts a read failure; only `WouldBlock` leaves the stream usable.
pub(crate) fn read_error(error: io::Error, failed: &mut bool) -> Error {
    if error.kind() != io::ErrorKind::WouldBlock {
        *failed = true;
    }
    Error::from(error)
}
