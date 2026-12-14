use core::fmt;

use crate::io;
use crate::prelude::*;

/// Machine-readable class of a parse or encode failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCategory {
    /// The input is not grammatically valid JSON.
    Syntax,
    /// The JSON is well-formed but does not match the requested type or schema.
    ///
    /// This covers a value of another JSON type than the one requested, a
    /// number that is out of range for its target, and the errors a `Deserialize`
    /// implementation raises through `serde::de::Error` (missing, duplicate and
    /// unknown fields, unknown variants, custom validation). Malformed input is
    /// [`Self::Syntax`] and input that ends early is [`Self::Eof`].
    Data,
    /// The input ended before a complete value.
    ///
    /// Every proper prefix of a valid document that is not a complete value
    /// itself is `Eof`, wherever it is cut (inside a string, an escape, a
    /// number or a literal too), and the error is located at the end of the
    /// input. Input that no continuation can make valid is
    /// [`Self::Syntax`], even when it is also short.
    Eof,
    /// A configured resource limit was exceeded.
    Limit,
    /// The output writer failed.
    Io,
}

/// Error returned while parsing or encoding JSON.
///
/// The details live behind one pointer, as in `serde_json`, so `Result<T>` is
/// at most a word larger than `T`. Every parser and writer step returns a
/// `Result`; with the 64-byte unboxed error each of them went through memory
/// instead of registers, which cost 5-10% on typed parsing and serializing.
pub struct Error {
    inner: Box<ErrorImpl>,
}

struct ErrorImpl {
    kind: ErrorKind,
    category: ErrorCategory,
    line: usize,
    column: usize,
    offset: Option<usize>,
}

impl fmt::Debug for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Same output as the former `#[derive(Debug)]` on the unboxed struct.
        formatter
            .debug_struct("Error")
            .field("kind", &self.inner.kind)
            .field("category", &self.inner.category)
            .field("line", &self.inner.line)
            .field("column", &self.inner.column)
            .field("offset", &self.inner.offset)
            .finish()
    }
}

#[derive(Debug)]
enum ErrorKind {
    Message(Cow<'static, str>),
    Io(io::Error),
}

impl Error {
    pub(crate) fn syntax(
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        Self::located(ErrorCategory::Syntax, message, input, index)
    }

    pub(crate) fn eof(message: impl Into<Cow<'static, str>>, input: &[u8], index: usize) -> Self {
        Self::located(ErrorCategory::Eof, message, input, index)
    }

    pub(crate) fn limit_at(
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        Self::located(ErrorCategory::Limit, message, input, index)
    }

    pub(crate) fn data_at(
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        Self::located(ErrorCategory::Data, message, input, index)
    }

    #[inline]
    fn new(inner: ErrorImpl) -> Self {
        Self {
            inner: Box::new(inner),
        }
    }

    pub(crate) fn located(
        category: ErrorCategory,
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        Self::located_message(category, message.into(), input, index)
    }

    #[cold]
    #[inline(never)]
    fn located_message(
        category: ErrorCategory,
        message: Cow<'static, str>,
        input: &[u8],
        index: usize,
    ) -> Self {
        let (line, column, end) = locate(input, index);
        Self::new(ErrorImpl {
            kind: ErrorKind::Message(message),
            category,
            line,
            column,
            offset: Some(end),
        })
    }

    /// Like [`Self::located`], but the position is the end of the input
    /// consumed so far, which is how `serde_json` positions errors raised by a
    /// visitor: the column counts the bytes already read on the line, so it is
    /// one less than the column of the byte at `index`.
    pub(crate) fn located_after(
        category: ErrorCategory,
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        let mut error = Self::located(category, message, input, index);
        error.inner.column -= 1;
        error
    }

    pub(crate) fn data_after(
        message: impl Into<Cow<'static, str>>,
        input: &[u8],
        index: usize,
    ) -> Self {
        Self::located_after(ErrorCategory::Data, message, input, index)
    }

    /// Gives a text-decoding error that carries no position (raised through
    /// `serde::de::Error::custom` and friends) the position just after the
    /// input consumed up to `index`. Already located and I/O errors are kept.
    pub(crate) fn fix_position(mut self, input: &[u8], index: usize) -> Self {
        let inner = &mut *self.inner;
        if inner.offset.is_none() && matches!(inner.kind, ErrorKind::Message(_)) {
            let (line, column, end) = locate(input, index);
            inner.line = line;
            inner.column = column - 1;
            inner.offset = Some(end);
        }
        self
    }

    /// Like [`Self::fix_position`], with the stream position (offset, line and
    /// one-based column of the byte the consumed input ends at) already known.
    pub(crate) fn fix_position_at(mut self, offset: usize, line: usize, column: usize) -> Self {
        let inner = &mut *self.inner;
        if inner.offset.is_none() && matches!(inner.kind, ErrorKind::Message(_)) {
            inner.line = line;
            inner.column = column - 1;
            inner.offset = Some(offset);
        }
        self
    }
    /// Moves an `Eof` error to the end of `input`. Other errors are kept.
    pub(crate) fn moved_to_end(mut self, input: &[u8]) -> Self {
        let inner = &mut *self.inner;
        if inner.category == ErrorCategory::Eof && matches!(inner.kind, ErrorKind::Message(_)) {
            let (line, column, end) = locate(input, input.len());
            inner.line = line;
            inner.column = column;
            inner.offset = Some(end);
        }
        self
    }

    /// Moves an `Eof` error located at the end of some text past `extra`
    /// more bytes that end the same line (the cut-off character a reader
    /// stopped in). Other errors are kept.
    pub(crate) fn eof_past(mut self, extra: usize) -> Self {
        if self.inner.category == ErrorCategory::Eof {
            if let Some(offset) = &mut self.inner.offset {
                *offset += extra;
                self.inner.column += extra;
            }
        }
        self
    }

    pub(crate) fn classified(
        category: ErrorCategory,
        message: impl Into<Cow<'static, str>>,
    ) -> Self {
        Self::new(ErrorImpl {
            kind: ErrorKind::Message(message.into()),
            category,
            line: 0,
            column: 0,
            offset: None,
        })
    }

    pub(crate) fn message(message: impl Into<Cow<'static, str>>) -> Self {
        Self::classified(ErrorCategory::Data, message)
    }

    /// One-based line of a located error, or zero when no source position exists.
    ///
    /// Errors from text input are located. Errors from
    /// [`from_value`](crate::from_value), which has no source text, are not.
    #[must_use]
    pub const fn line(&self) -> usize {
        self.inner.line
    }

    /// Column of a located error, or zero when no source position exists.
    ///
    /// Syntax errors and a value of the wrong JSON type report the column of
    /// the offending byte (one-based). An error raised through
    /// `serde::de::Error` (a missing field, an out-of-range integer, ...) is
    /// positioned like `serde_json` does, after the input read so far, so its
    /// column is the number of bytes read on that line.
    #[must_use]
    pub const fn column(&self) -> usize {
        self.inner.column
    }

    /// Byte offset into the input, when the error has a source position.
    ///
    /// It is the start of the offending byte for syntax errors and wrong-type
    /// values, and the end of the input read so far for errors raised through
    /// `serde::de::Error`.
    #[must_use]
    pub const fn byte_offset(&self) -> Option<usize> {
        self.inner.offset
    }

    /// Machine-readable error class.
    #[must_use]
    pub const fn category(&self) -> ErrorCategory {
        self.inner.category
    }

    /// Shifts a fragment error so [`Self::byte_offset`] refers to the original
    /// request that contained this raw subdocument.
    #[must_use]
    pub fn with_base_offset(mut self, base: usize) -> Self {
        if let Some(offset) = &mut self.inner.offset {
            *offset = offset.saturating_add(base);
        }
        self
    }

    /// Moves the position of an error found in a frame (one value or line cut
    /// out of a longer stream) to the stream: `offset`, `line` and `column`
    /// give the stream position of the frame's first byte. Unlocated errors
    /// are kept as they are.
    #[cold]
    #[inline(never)]
    pub(crate) fn rebase(mut self, offset: usize, line: usize, column: usize) -> Self {
        let inner = &mut *self.inner;
        if let Some(position) = &mut inner.offset {
            *position += offset;
            if inner.line == 1 {
                inner.column += column - 1;
            }
            inner.line += line - 1;
        }
        self
    }

    /// Returns true when the error originated from an output writer or an
    /// input reader.
    #[must_use]
    pub const fn is_io(&self) -> bool {
        matches!(self.inner.kind, ErrorKind::Io(_))
    }

    /// Returns true for [`ErrorCategory::Syntax`]: the input is not valid
    /// JSON. As in `serde_json`, input that ends early is not a syntax error
    /// but [`Self::is_eof`].
    #[must_use]
    pub const fn is_syntax(&self) -> bool {
        matches!(self.inner.category, ErrorCategory::Syntax)
    }

    /// Returns true for [`ErrorCategory::Data`]: the JSON is well-formed but
    /// does not match the requested type.
    #[must_use]
    pub const fn is_data(&self) -> bool {
        matches!(self.inner.category, ErrorCategory::Data)
    }

    /// Returns true for [`ErrorCategory::Eof`]: the input ended before a
    /// complete value. A framing loop can read more bytes and try again.
    #[must_use]
    pub const fn is_eof(&self) -> bool {
        matches!(self.inner.category, ErrorCategory::Eof)
    }

    /// Returns true for [`ErrorCategory::Limit`]: a configured resource limit
    /// was exceeded. `serde_json` has no such category (its recursion limit is
    /// a syntax error); here it is separate, so [`Self::is_syntax`] is false
    /// for it.
    #[must_use]
    pub const fn is_limit(&self) -> bool {
        matches!(self.inner.category, ErrorCategory::Limit)
    }

    /// The error's class, like `serde_json::Error::classify`: the same value
    /// as [`Self::category`].
    #[must_use]
    pub const fn classify(&self) -> ErrorCategory {
        self.inner.category
    }

    /// The kind of the underlying reader or writer failure, when this is an
    /// [`Self::is_io`] error. It is [`io::ErrorKind`] (`std::io::ErrorKind`
    /// with the `std` feature), so a full [`to_slice`](crate::to_slice)
    /// buffer reads as `WriteZero`.
    #[must_use]
    pub fn io_error_kind(&self) -> Option<io::ErrorKind> {
        match &self.inner.kind {
            ErrorKind::Io(error) => Some(error.kind()),
            ErrorKind::Message(_) => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Plain `write_str` calls, so a build that never formats anything
        // else does not link `core::fmt`'s argument machinery for this.
        match &self.inner.kind {
            ErrorKind::Message(message) => {
                formatter.write_str(message)?;
                if self.inner.line != 0 {
                    formatter.write_str(" at line ")?;
                    formatter.write_str(itoa::Buffer::new().format(self.inner.line))?;
                    formatter.write_str(" column ")?;
                    formatter.write_str(itoa::Buffer::new().format(self.inner.column))?;
                }
                Ok(())
            }
            ErrorKind::Io(error) => error.fmt(formatter),
        }
    }
}

#[cfg(not(feature = "std"))]
impl serde::de::StdError for Error {}

#[cfg(feature = "std")]
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.inner.kind {
            ErrorKind::Io(error) => Some(error),
            ErrorKind::Message(_) => None,
        }
    }
}

/// What `serde::de::Unexpected` looks like in a message, without `core::fmt`'s
/// float formatting (Grisu, Dragon4 and their bignum, about 11 KB of code).
///
/// It is `serde_json`'s wording: floats are written with zmij, like this crate
/// writes them, and the unit value is `null`, as the data is always JSON.
#[cfg(not(blazingly_json_compact_errors))]
struct JsonUnexpected<'a>(serde::de::Unexpected<'a>);

#[cfg(not(blazingly_json_compact_errors))]
impl fmt::Display for JsonUnexpected<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        use serde::de::Unexpected as U;
        fn quoted(formatter: &mut fmt::Formatter<'_>, kind: &str, text: &str) -> fmt::Result {
            formatter.write_str(kind)?;
            formatter.write_str(" `")?;
            formatter.write_str(text)?;
            formatter.write_str("`")
        }
        match self.0 {
            U::Bool(value) => quoted(formatter, "boolean", if value { "true" } else { "false" }),
            U::Unsigned(value) => quoted(formatter, "integer", itoa::Buffer::new().format(value)),
            U::Signed(value) => quoted(formatter, "integer", itoa::Buffer::new().format(value)),
            U::Float(value) => quoted(
                formatter,
                "floating point",
                zmij::Buffer::new().format(value),
            ),
            U::Char(value) => quoted(formatter, "character", value.encode_utf8(&mut [0; 4])),
            U::Str(value) => {
                formatter.write_str("string ")?;
                fmt::Debug::fmt(value, formatter)
            }
            other => formatter.write_str(unexpected_kind(&other)),
        }
    }
}

/// The name of an `Unexpected` kind that carries no value to print.
fn unexpected_kind<'a>(unexpected: &serde::de::Unexpected<'a>) -> &'a str {
    use serde::de::Unexpected as U;
    match *unexpected {
        U::Bool(_) => "boolean",
        U::Unsigned(_) | U::Signed(_) => "integer",
        U::Float(_) => "floating point",
        U::Char(_) => "character",
        U::Str(_) => "string",
        U::Bytes(_) => "byte array",
        U::Unit => "null",
        U::Option => "Option value",
        U::NewtypeStruct => "newtype struct",
        U::Seq => "sequence",
        U::Map => "map",
        U::Enum => "enum",
        U::UnitVariant => "unit variant",
        U::NewtypeVariant => "newtype variant",
        U::TupleVariant => "tuple variant",
        U::StructVariant => "struct variant",
        U::Other(other) => other,
    }
}

/// `parts` joined, without `core::fmt`.
pub(crate) fn concat(parts: &[&str]) -> String {
    let mut text = String::with_capacity(parts.iter().map(|part| part.len()).sum());
    for part in parts {
        text.push_str(part);
    }
    text
}

#[cfg(not(blazingly_json_compact_errors))]
impl Error {
    /// `invalid type`/`invalid value` messages: one out-of-line copy for both.
    #[cold]
    #[inline(never)]
    fn unexpected(
        prefix: &'static str,
        unexpected: serde::de::Unexpected<'_>,
        expected: &dyn serde::de::Expected,
    ) -> Self {
        use core::fmt::Write as _;
        let mut message = String::with_capacity(64);
        message.push_str(prefix);
        let _ = write!(
            message,
            "{}, expected {}",
            JsonUnexpected(unexpected),
            expected
        );
        Self::message(message)
    }
}

#[cfg(not(blazingly_json_compact_errors))]
impl serde::de::Error for Error {
    #[cold]
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::message(message.to_string())
    }

    #[cold]
    fn invalid_type(
        unexpected: serde::de::Unexpected<'_>,
        expected: &dyn serde::de::Expected,
    ) -> Self {
        Self::unexpected("invalid type: ", unexpected, expected)
    }

    #[cold]
    fn invalid_value(
        unexpected: serde::de::Unexpected<'_>,
        expected: &dyn serde::de::Expected,
    ) -> Self {
        Self::unexpected("invalid value: ", unexpected, expected)
    }
}

#[cfg(not(blazingly_json_compact_errors))]
impl serde::ser::Error for Error {
    #[cold]
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::message(message.to_string())
    }
}

// Compact messages (`--cfg blazingly_json_compact_errors`, set by the
// application): nothing is formatted through `core::fmt`, so none of its
// float, `Debug` and Unicode-table code is linked on behalf of errors. The
// category, line, column and offset are unchanged; field and variant names are
// kept, the values and the "expected" lists are dropped.
#[cfg(blazingly_json_compact_errors)]
impl serde::de::Error for Error {
    #[cold]
    fn custom<T: fmt::Display>(message: T) -> Self {
        let _ = message;
        Self::message("invalid data")
    }

    #[cold]
    fn invalid_type(
        unexpected: serde::de::Unexpected<'_>,
        expected: &dyn serde::de::Expected,
    ) -> Self {
        let _ = expected;
        Self::message(concat(&["invalid type: ", unexpected_kind(&unexpected)]))
    }

    #[cold]
    fn invalid_value(
        unexpected: serde::de::Unexpected<'_>,
        expected: &dyn serde::de::Expected,
    ) -> Self {
        let _ = expected;
        Self::message(concat(&["invalid value: ", unexpected_kind(&unexpected)]))
    }

    #[cold]
    fn invalid_length(length: usize, expected: &dyn serde::de::Expected) -> Self {
        let _ = expected;
        Self::message(concat(&[
            "invalid length ",
            itoa::Buffer::new().format(length),
        ]))
    }

    #[cold]
    fn unknown_variant(variant: &str, expected: &'static [&'static str]) -> Self {
        let _ = expected;
        Self::message(concat(&["unknown variant `", variant, "`"]))
    }

    #[cold]
    fn unknown_field(field: &str, expected: &'static [&'static str]) -> Self {
        let _ = expected;
        Self::message(concat(&["unknown field `", field, "`"]))
    }

    #[cold]
    fn missing_field(field: &'static str) -> Self {
        Self::message(concat(&["missing field `", field, "`"]))
    }

    #[cold]
    fn duplicate_field(field: &'static str) -> Self {
        Self::message(concat(&["duplicate field `", field, "`"]))
    }
}

#[cfg(blazingly_json_compact_errors)]
impl serde::ser::Error for Error {
    #[cold]
    fn custom<T: fmt::Display>(message: T) -> Self {
        let _ = message;
        Self::message("invalid data")
    }
}
impl From<io::Error> for Error {
    #[cold]
    fn from(error: io::Error) -> Self {
        Self::new(ErrorImpl {
            kind: ErrorKind::Io(error),
            category: ErrorCategory::Io,
            line: 0,
            column: 0,
            offset: None,
        })
    }
}

#[cfg(feature = "std")]
impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        match error.inner.kind {
            ErrorKind::Io(error) => error,
            ErrorKind::Message(message) => Self::new(io::ErrorKind::InvalidData, message),
        }
    }
}

/// One-based line, one-based column and clamped offset of `index` in `input`.
fn locate(input: &[u8], index: usize) -> (usize, usize, usize) {
    let end = index.min(input.len());
    let line = 1 + memchr::memchr_iter(b'\n', &input[..end]).count();
    let column = input[..end]
        .iter()
        .rposition(|&byte| byte == b'\n')
        .map_or(end + 1, |position| end - position);
    (line, column, end)
}

/// Whether `rest` is a proper prefix of `token`, that is, the input ended
/// inside the token.
pub(crate) fn cut_short(rest: &[u8], token: &[u8]) -> bool {
    rest.len() < token.len() && token.starts_with(rest)
}

/// The error for `input`, which is not valid UTF-8 (`err` says where).
///
/// Input that ends inside a multi-byte character is a truncated document
/// like any other, so the text before the character is parsed with `parse`:
/// when that ends early the error is `Eof` at the end of the input, and when
/// it fails for another reason that error is reported. Only a complete value
/// followed by a cut-off character, or an invalid sequence, is the syntax
/// error "input is not valid UTF-8" at the first bad byte.
#[cold]
#[inline(never)]
pub(crate) fn invalid_utf8<'a, T>(
    input: &'a [u8],
    err: core::str::Utf8Error,
    parse: impl FnOnce(&'a str) -> Result<T>,
) -> Error {
    let valid = err.valid_up_to();
    if err.error_len().is_none() {
        if let Ok(prefix) = core::str::from_utf8(&input[..valid]) {
            if let Err(error) = parse(prefix) {
                return error.moved_to_end(input);
            }
        }
    }
    Error::syntax("input is not valid UTF-8", input, valid)
}

/// Result alias used by this crate.
pub type Result<T> = core::result::Result<T, Error>;
