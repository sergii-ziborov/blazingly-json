use core::fmt;

/// Why a [`Decimal`](super::Decimal) could not be produced.
///
/// The error is `Copy`, never allocates and has a fixed message per kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecimalError {
    kind: DecimalErrorKind,
}

/// The reason behind a [`DecimalError`].
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DecimalErrorKind {
    /// The text is not a JSON number (`-? (0 | [1-9][0-9]*) (\.[0-9]+)? ([eE][+-]?[0-9]+)?`).
    Syntax,
    /// The value does not fit: more than 38 digits, a scale above 38, or a
    /// conversion to an integer type that would lose a fraction or overflow.
    OutOfRange,
    /// The value reached the decimal as a binary float (an `f64`), which cannot
    /// be trusted to hold the digits that were written. This is how the default
    /// `Deserialize` answers any `f64`, whatever the format;
    /// [`decimal::serde::lenient`](crate::decimal::serde::lenient) accepts one
    /// of at most 15 significant digits and below 2^53.
    InexactFloat,
}

impl DecimalError {
    /// An error of the given kind.
    #[must_use]
    pub const fn new(kind: DecimalErrorKind) -> Self {
        Self { kind }
    }

    /// The reason.
    #[must_use]
    pub const fn kind(self) -> DecimalErrorKind {
        self.kind
    }

    /// The fixed message of this error, without allocating.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self.kind {
            DecimalErrorKind::Syntax => "invalid decimal number",
            DecimalErrorKind::OutOfRange => {
                "decimal is out of range (38 digits, scale 0..=38, or not exact in the target type)"
            }
            DecimalErrorKind::InexactFloat => {
                "a decimal cannot be read from a binary float (the number reached it as an f64: \
                 through serde flatten, tag or untagged buffering, a Value, or a float-only \
                 format); send it as a string"
            }
        }
    }
}

impl From<DecimalErrorKind> for DecimalError {
    fn from(kind: DecimalErrorKind) -> Self {
        Self::new(kind)
    }
}

impl fmt::Display for DecimalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

#[cfg(feature = "std")]
impl std::error::Error for DecimalError {}
