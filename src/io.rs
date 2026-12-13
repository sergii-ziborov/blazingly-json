//! Byte sink used by the serializer and byte source used by the array stream.
//!
//! With the `std` feature this is a re-export of `std::io`. Without it, a
//! minimal replacement built on `core` and `alloc` takes its place, so
//! [`to_writer`](crate::to_writer), [`Serializer`](crate::Serializer),
//! [`RawValue::write_to`](crate::RawValue::write_to),
//! [`array_from_reader`](crate::array_from_reader),
//! [`from_reader`](crate::from_reader), [`json_lines`](crate::json_lines) and
//! [`stream_from_reader`](crate::stream_from_reader) exist in both modes.
//! [`SliceWriter`] writes into a caller's buffer in both.
//!
//! One caveat, shared with `serde_json`: a `#![no_std]` crate that implements
//! [`io::Write`](Write) or [`io::Read`](Read) for its own type stops compiling
//! when another crate in the dependency graph turns the `std` feature on,
//! because the trait is then `std::io::Write` or `std::io::Read`. Implement
//! them only when you control the feature set.

// clippy would like `core::io::ErrorKind`, which is unstable.
#![allow(clippy::std_instead_of_core)]

#[cfg(feature = "std")]
pub use std::io::{Error, ErrorKind, Read, Write};

/// Same type as `std::io::Result`.
#[cfg(feature = "std")]
pub type Result<T> = core::result::Result<T, Error>;

#[cfg(not(feature = "std"))]
pub use self::core_io::{Error, ErrorKind, Read, Result, Write};

#[cfg(not(feature = "std"))]
mod core_io {
    use alloc::vec::Vec;
    use core::fmt;

    /// Class of a reader or writer failure.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    #[non_exhaustive]
    pub enum ErrorKind {
        /// The writer accepted no bytes while bytes remained.
        WriteZero,
        /// A read was interrupted before it transferred any byte. This crate's
        /// readers retry it.
        Interrupted,
        /// A read could not complete now and may succeed later. This crate's
        /// readers return it as an error and resume when called again.
        WouldBlock,
        /// Any other failure.
        Other,
    }

    /// Failure reported by a [`Read`] or [`Write`] implementation.
    #[derive(Debug)]
    pub struct Error {
        kind: ErrorKind,
    }

    impl Error {
        /// The class of this failure.
        #[must_use]
        pub const fn kind(&self) -> ErrorKind {
            self.kind
        }
    }

    impl From<ErrorKind> for Error {
        fn from(kind: ErrorKind) -> Self {
            Self { kind }
        }
    }

    impl fmt::Display for Error {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(match self.kind {
                ErrorKind::WriteZero => "failed to write whole buffer",
                ErrorKind::Interrupted => "operation interrupted",
                ErrorKind::WouldBlock => "operation would block",
                ErrorKind::Other => "I/O error",
            })
        }
    }

    /// Result of a writer operation.
    pub type Result<T> = core::result::Result<T, Error>;

    /// A byte source, the `core` counterpart of `std::io::Read`.
    pub trait Read {
        /// Reads some bytes into `buf` and returns how many were read.
        ///
        /// `Ok(0)` for a non-empty `buf` is the end of the input. This
        /// crate's readers retry [`ErrorKind::Interrupted`] and return
        /// [`ErrorKind::WouldBlock`] to their caller, after which the call can
        /// be repeated.
        ///
        /// # Errors
        ///
        /// Returns the reader's failure.
        fn read(&mut self, buf: &mut [u8]) -> Result<usize>;
    }

    impl Read for &[u8] {
        #[inline]
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            let n = buf.len().min(self.len());
            let (head, tail) = self.split_at(n);
            buf[..n].copy_from_slice(head);
            *self = tail;
            Ok(n)
        }
    }

    impl<R: Read + ?Sized> Read for &mut R {
        #[inline]
        fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
            (**self).read(buf)
        }
    }

    /// A byte sink, the `core` counterpart of `std::io::Write`.
    pub trait Write {
        /// Writes some of `buf` and returns how many bytes were taken.
        ///
        /// # Errors
        ///
        /// Returns the writer's failure.
        fn write(&mut self, buf: &[u8]) -> Result<usize>;

        /// Writes all of `buf`.
        ///
        /// # Errors
        ///
        /// Returns the writer's failure, or [`ErrorKind::WriteZero`] when the
        /// writer accepts no bytes while some remain.
        fn write_all(&mut self, buf: &[u8]) -> Result<()> {
            let mut buf = buf;
            while !buf.is_empty() {
                match self.write(buf)? {
                    0 => return Err(Error::from(ErrorKind::WriteZero)),
                    n => buf = &buf[n..],
                }
            }
            Ok(())
        }

        /// Flushes buffered bytes; the default does nothing.
        ///
        /// # Errors
        ///
        /// Returns the writer's failure.
        fn flush(&mut self) -> Result<()> {
            Ok(())
        }
    }

    impl Write for Vec<u8> {
        #[inline]
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            self.extend_from_slice(buf);
            Ok(buf.len())
        }

        #[inline]
        fn write_all(&mut self, buf: &[u8]) -> Result<()> {
            self.extend_from_slice(buf);
            Ok(())
        }
    }

    /// Like `std`: writes as much as fits, then moves the slice past it.
    impl Write for &mut [u8] {
        #[inline]
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            let n = buf.len().min(self.len());
            let (head, tail) = core::mem::take(self).split_at_mut(n);
            head.copy_from_slice(&buf[..n]);
            *self = tail;
            Ok(n)
        }

        #[inline]
        fn write_all(&mut self, buf: &[u8]) -> Result<()> {
            if self.write(buf)? == buf.len() {
                Ok(())
            } else {
                Err(Error::from(ErrorKind::WriteZero))
            }
        }
    }

    impl<W: Write + ?Sized> Write for &mut W {
        #[inline]
        fn write(&mut self, buf: &[u8]) -> Result<usize> {
            (**self).write(buf)
        }

        #[inline]
        fn write_all(&mut self, buf: &[u8]) -> Result<()> {
            (**self).write_all(buf)
        }

        #[inline]
        fn flush(&mut self) -> Result<()> {
            (**self).flush()
        }
    }
}

/// A writer over a caller-provided byte buffer: the sink of
/// [`to_slice`](crate::to_slice), usable on its own with
/// [`to_writer`](crate::to_writer) and [`Serializer`](crate::Serializer).
///
/// It never allocates. A write that does not fit takes the bytes that do and
/// then fails with [`ErrorKind::WriteZero`] (from `write_all`), the same as
/// `std`'s `impl Write for &mut [u8]`; the written prefix stays readable.
/// Unlike that impl it remembers how much it wrote, so the caller can read
/// the length back, and it implements the same `Write` trait with and without
/// the `std` feature (`std::io::Write` or this crate's shim), so one API
/// covers both.
///
/// ```
/// use blazingly_json::io::SliceWriter;
/// use blazingly_json::to_writer;
///
/// let mut buf = [0_u8; 16];
/// let mut writer = SliceWriter::new(&mut buf);
/// to_writer(&mut writer, &[1, 2, 3]).unwrap();
/// assert_eq!(writer.len(), 7);
/// assert_eq!(writer.into_written(), b"[1,2,3]");
///
/// // A buffer that is too small is a write error, not a panic.
/// let mut small = [0_u8; 3];
/// let error = to_writer(SliceWriter::new(&mut small), &[1, 2, 3]).unwrap_err();
/// assert!(error.is_io());
/// ```
pub struct SliceWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> SliceWriter<'a> {
    /// A writer that starts at the beginning of `buf`.
    #[must_use]
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, len: 0 }
    }

    /// The number of bytes written so far.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Whether nothing has been written yet.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The size of the buffer: the most this writer can take.
    #[must_use]
    pub const fn capacity(&self) -> usize {
        self.buf.len()
    }

    /// The number of bytes the buffer can still take.
    #[must_use]
    pub const fn remaining(&self) -> usize {
        self.buf.len() - self.len
    }

    /// The bytes written so far.
    #[must_use]
    pub fn written(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Gives back the written part of the buffer, with the buffer's lifetime.
    #[must_use]
    pub fn into_written(self) -> &'a mut [u8] {
        let Self { buf, len } = self;
        &mut buf[..len]
    }
}

// Not derived: the buffer's contents are not printed.
impl core::fmt::Debug for SliceWriter<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("SliceWriter")
            .field("len", &self.len)
            .field("capacity", &self.buf.len())
            .finish()
    }
}

impl Write for SliceWriter<'_> {
    #[inline]
    fn write(&mut self, bytes: &[u8]) -> Result<usize> {
        let n = bytes.len().min(self.remaining());
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        Ok(n)
    }

    #[inline]
    fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        if self.write(bytes)? == bytes.len() {
            Ok(())
        } else {
            Err(Error::from(ErrorKind::WriteZero))
        }
    }

    #[inline]
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
