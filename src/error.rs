use std::fmt;
use std::io;

/// Machine-readable class of a parse or encode failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCategory {
    /// The input is not grammatically valid JSON.
    Syntax,
    /// The JSON is well-formed but does not match the requested type or schema.
    Data,
    /// The input ended before a complete value.
    Eof,
    /// A configured resource limit was exceeded.
    Limit,
    /// The output writer failed.
    Io,
}

/// Error returned while parsing or encoding JSON.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    category: ErrorCategory,
    line: usize,
    column: usize,
    offset: Option<usize>,
}

#[derive(Debug)]
enum ErrorKind {
    Message(String),
    Io(io::Error),
}

impl Error {
    pub(crate) fn syntax(message: impl Into<String>, input: &[u8], index: usize) -> Self {
        Self::located(ErrorCategory::Syntax, message, input, index)
    }

    pub(crate) fn eof(message: impl Into<String>, input: &[u8], index: usize) -> Self {
        Self::located(ErrorCategory::Eof, message, input, index)
    }

    pub(crate) fn limit_at(message: impl Into<String>, input: &[u8], index: usize) -> Self {
        Self::located(ErrorCategory::Limit, message, input, index)
    }

    pub(crate) fn data_at(message: impl Into<String>, input: &[u8], index: usize) -> Self {
        Self::located(ErrorCategory::Data, message, input, index)
    }

    pub(crate) fn located(
        category: ErrorCategory,
        message: impl Into<String>,
        input: &[u8],
        index: usize,
    ) -> Self {
        let end = index.min(input.len());
        let line = 1 + memchr::memchr_iter(b'\n', &input[..end]).count();
        let column = input[..end]
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(end + 1, |position| end - position);
        Self {
            kind: ErrorKind::Message(message.into()),
            category,
            line,
            column,
            offset: Some(end),
        }
    }

    pub(crate) fn classified(category: ErrorCategory, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Message(message.into()),
            category,
            line: 0,
            column: 0,
            offset: None,
        }
    }

    pub(crate) fn message(message: impl Into<String>) -> Self {
        Self::classified(ErrorCategory::Data, message)
    }

    /// One-based line of a located error, or zero when no source position exists.
    #[must_use]
    pub const fn line(&self) -> usize {
        self.line
    }

    /// One-based column of a located error, or zero when no source position exists.
    #[must_use]
    pub const fn column(&self) -> usize {
        self.column
    }

    /// Byte offset into the input, when the error has a source position.
    #[must_use]
    pub const fn byte_offset(&self) -> Option<usize> {
        self.offset
    }

    /// Machine-readable error class.
    #[must_use]
    pub const fn category(&self) -> ErrorCategory {
        self.category
    }

    /// Shifts a fragment error so [`Self::byte_offset`] refers to the original
    /// request that contained this raw subdocument.
    #[must_use]
    pub fn with_base_offset(mut self, base: usize) -> Self {
        if let Some(offset) = &mut self.offset {
            *offset = offset.saturating_add(base);
        }
        self
    }

    /// Returns true when the error originated from an output writer.
    #[must_use]
    pub const fn is_io(&self) -> bool {
        matches!(self.kind, ErrorKind::Io(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ErrorKind::Message(message) if self.line != 0 => {
                write!(
                    formatter,
                    "{message} at line {} column {}",
                    self.line, self.column
                )
            }
            ErrorKind::Message(message) => formatter.write_str(message),
            ErrorKind::Io(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ErrorKind::Io(error) => Some(error),
            ErrorKind::Message(_) => None,
        }
    }
}

impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::message(message.to_string())
    }
}

impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::message(message.to_string())
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        Self {
            kind: ErrorKind::Io(error),
            category: ErrorCategory::Io,
            line: 0,
            column: 0,
            offset: None,
        }
    }
}

impl From<Error> for io::Error {
    fn from(error: Error) -> Self {
        match error.kind {
            ErrorKind::Io(error) => error,
            ErrorKind::Message(message) => Self::new(io::ErrorKind::InvalidData, message),
        }
    }
}

/// Result alias used by this crate.
pub type Result<T> = std::result::Result<T, Error>;
