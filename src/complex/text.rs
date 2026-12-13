//! The text form of a complex number: `FromStr` and the `lenient` string read.
//!
//! The grammar, after optional ASCII whitespace and one optional pair of
//! parentheses:
//!
//! ```text
//! complex   = term [ sign term ]          ; at most one term has the unit
//! term      = [sign] magnitude [unit] | [sign] unit
//! magnitude = JSON number without its sign | "nan" | "inf" | "infinity"
//! unit      = "i" | "j" | "I" | "J"
//! ```
//!
//! Whitespace is allowed around the sign between the two terms, so `1+2i`,
//! `1 + 2i`, `(1+2j)` (Python), `3-4.5j`, `2i+1`, `-i`, `1e3-1e-3i` and
//! `nan+infj` are all read. The words are case-insensitive and only valid for
//! float parts; an integer part must be written as an integer.

use core::fmt;
use core::str::FromStr;

use super::{Complex, ComplexPart};

/// What went wrong reading a complex number from text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ParseComplexErrorKind {
    /// The text is not a complex number.
    Syntax,
    /// A part does not fit the part type (`1e400` for `f64`, `300` for `u8`).
    OutOfRange,
    /// `nan` or `inf` for a part type without such values (an integer or
    /// `Decimal`).
    NotFinite,
    /// A fraction or an exponent for an integer part.
    NotAnInteger,
}

/// The error of [`Complex::from_str`](core::str::FromStr::from_str).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ParseComplexError {
    kind: ParseComplexErrorKind,
}

impl ParseComplexError {
    pub(crate) const fn new(kind: ParseComplexErrorKind) -> Self {
        Self { kind }
    }

    /// What went wrong.
    #[must_use]
    pub const fn kind(self) -> ParseComplexErrorKind {
        self.kind
    }

    /// A short description, as `Display` writes it.
    #[must_use]
    pub const fn message(self) -> &'static str {
        match self.kind {
            ParseComplexErrorKind::Syntax => "invalid complex number syntax",
            ParseComplexErrorKind::OutOfRange => "complex part is out of range",
            ParseComplexErrorKind::NotFinite => "complex part type has no NaN or infinity",
            ParseComplexErrorKind::NotAnInteger => "complex part must be an integer",
        }
    }
}

impl From<ParseComplexErrorKind> for ParseComplexError {
    fn from(kind: ParseComplexErrorKind) -> Self {
        Self::new(kind)
    }
}

impl fmt::Display for ParseComplexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

#[cfg(feature = "std")]
impl std::error::Error for ParseComplexError {}

impl From<ParseComplexError> for crate::Error {
    /// A `Data` category error carrying the message of `error`.
    fn from(error: ParseComplexError) -> Self {
        Self::message(error.message())
    }
}

/// The magnitude of one term.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub enum Magnitude<'a> {
    /// The text of an unsigned JSON number.
    Number(&'a str),
    /// `nan`.
    Nan,
    /// `inf` or `infinity`.
    Infinity,
    /// A bare unit: `i` alone means `1i`.
    One,
}

struct Term<'a> {
    negative: bool,
    magnitude: Magnitude<'a>,
    imaginary: bool,
}

struct Cursor<'a> {
    text: &'a str,
    index: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.index).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.index += 1;
        }
    }

    fn eat(&mut self, byte: u8) -> bool {
        if self.peek() == Some(byte) {
            self.index += 1;
            true
        } else {
            false
        }
    }

    fn digits(&mut self) -> usize {
        let start = self.index;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.index += 1;
        }
        self.index - start
    }

    /// An unsigned JSON number: `0` or a digit run without a leading zero,
    /// then an optional fraction and exponent.
    fn number(&mut self) -> Option<&'a str> {
        let start = self.index;
        if self.eat(b'0') {
            if self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
                return None;
            }
        } else if self.digits() == 0 {
            return None;
        }
        if self.eat(b'.') && self.digits() == 0 {
            return None;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.index += 1;
            if !self.eat(b'+') {
                self.eat(b'-');
            }
            if self.digits() == 0 {
                return None;
            }
        }
        Some(&self.text[start..self.index])
    }

    /// `infinity`, `inf` or `nan` in any case.
    fn word(&mut self) -> Option<Magnitude<'a>> {
        let rest = &self.text.as_bytes()[self.index..];
        for (word, magnitude) in [
            (&b"infinity"[..], Magnitude::Infinity),
            (&b"inf"[..], Magnitude::Infinity),
            (&b"nan"[..], Magnitude::Nan),
        ] {
            if rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word) {
                self.index += word.len();
                return Some(magnitude);
            }
        }
        None
    }

    fn term(&mut self, first: bool) -> Option<Term<'a>> {
        let negative = match self.peek() {
            Some(b'-') => {
                self.index += 1;
                true
            }
            Some(b'+') => {
                self.index += 1;
                false
            }
            _ if first => false,
            _ => return None,
        };
        if !first {
            self.skip_ws();
        }
        let magnitude = match self.peek() {
            Some(b'0'..=b'9') => Some(Magnitude::Number(self.number()?)),
            Some(b'i' | b'I' | b'n' | b'N') => self.word(),
            _ => None,
        };
        let imaginary = matches!(self.peek(), Some(b'i' | b'j' | b'I' | b'J'));
        if imaginary {
            self.index += 1;
        }
        let magnitude = match magnitude {
            Some(magnitude) => magnitude,
            None if imaginary => Magnitude::One,
            None => return None,
        };
        Some(Term {
            negative,
            magnitude,
            imaginary,
        })
    }
}

/// The value of one part, as a [`ParseComplexErrorKind`] on failure.
fn part<T: ComplexPart>(term: &Term<'_>) -> Result<T, ParseComplexErrorKind> {
    T::from_magnitude(term.negative, term.magnitude)
}

/// Parses the text form. See the [module](self) documentation.
pub(crate) fn parse<T: ComplexPart>(text: &str) -> Result<Complex<T>, ParseComplexError> {
    let mut cursor = Cursor { text, index: 0 };
    cursor.skip_ws();
    let parenthesized = cursor.eat(b'(');
    cursor.skip_ws();
    let syntax = ParseComplexError::new(ParseComplexErrorKind::Syntax);
    let first = cursor.term(true).ok_or(syntax)?;
    cursor.skip_ws();
    let second = if matches!(cursor.peek(), Some(b'+' | b'-')) {
        Some(cursor.term(false).ok_or(syntax)?)
    } else {
        None
    };
    cursor.skip_ws();
    if parenthesized && !cursor.eat(b')') {
        return Err(syntax);
    }
    cursor.skip_ws();
    if cursor.index != text.len() {
        return Err(syntax);
    }
    let (re, im) = match (first.imaginary, second) {
        (false, None) => (part::<T>(&first)?, T::ZERO),
        (true, None) => (T::ZERO, part::<T>(&first)?),
        (false, Some(second)) if second.imaginary => (part::<T>(&first)?, part::<T>(&second)?),
        (true, Some(second)) if !second.imaginary => (part::<T>(&second)?, part::<T>(&first)?),
        _ => return Err(syntax),
    };
    Ok(Complex::new(re, im))
}

impl<T: ComplexPart> FromStr for Complex<T> {
    type Err = ParseComplexError;

    /// Reads `1+2i`, `(1+2j)`, `1 - 2.5i`, `-i`, `3`, `nan+infj` and the
    /// like; see the [module](super) documentation for the grammar. Floats
    /// are rounded once, from the digits, with this crate's correctly rounded
    /// parser (`f32` included); integers and `Decimal` are exact.
    ///
    /// ```
    /// use blazingly_json::Complex;
    ///
    /// assert_eq!("(1+2j)".parse::<Complex<f64>>()?, Complex::new(1.0, 2.0));
    /// assert_eq!("-i".parse::<Complex<i32>>()?, Complex::new(0, -1));
    /// assert_eq!("2.5".parse::<Complex<f32>>()?, Complex::new(2.5, 0.0));
    /// assert!("1.5+2i".parse::<Complex<i32>>().is_err());
    /// # Ok::<(), blazingly_json::complex::ParseComplexError>(())
    /// ```
    fn from_str(text: &str) -> Result<Self, ParseComplexError> {
        parse(text)
    }
}
