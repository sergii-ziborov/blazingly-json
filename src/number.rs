use core::fmt;
use core::str::FromStr;
use serde::de::{DeserializeSeed, MapAccess};
use serde::{Deserialize, Serialize};

use crate::prelude::*;
use crate::{Decimal, Error};

/// Serde's private name for a number carried as its JSON text.
///
/// It is `serde_json`'s `arbitrary_precision` token, so a number kept as text
/// passes between this crate's and `serde_json`'s serializers, deserializers
/// and `Value`s in both directions.
pub(crate) const NUMBER_TOKEN: &str = "$serde_json::private::Number";

/// The longest integer text that can fit a 128-bit integer: `u128::MAX` has 39
/// digits, `i128::MIN` is a sign and 39 digits. A longer text is rejected
/// without being scanned, so a huge integer costs O(1) to ask about.
const MAX_128_LEN: usize = 40;

/// A finite JSON number represented without losing signed or unsigned integers.
///
/// Integers that fit `i64` or `u64` are stored as such, and other numbers as
/// an `f64`. An integer outside that range is never rounded: it is kept as its
/// decimal digits, in every build, however many there are (a `Limits`
/// `max_number` bounds the length of untrusted input). [`Number::as_u128`] and
/// [`Number::as_i128`] read one that fits 128 bits, [`Number::as_str`] returns
/// its digits, and [`Number::as_f64`] rounds it on request. A `Number` field
/// of a typed struct therefore holds any JSON integer exactly. Such an integer
/// below 2^120 (about 1.3e36, up to 36 digits and some of 37) is held in the
/// `Number` itself with no allocation, so `as_str` formats it into a new
/// string; a larger one owns one allocation of its digits, which `as_str`
/// borrows.
///
/// `Number` is `Clone` but not `Copy` (since 0.2.0), because it may own those
/// digits.
///
/// With the `arbitrary_precision` feature, a parsed number that has a
/// fraction or an exponent and `-0` keep their JSON text exactly as written
/// too, and are serialized back verbatim. Integers in range are still stored
/// as `i64`/`u64` whatever their source, so they have one spelling and never
/// allocate. Two text numbers are equal when their text is (`1.0 != 1.00`), as
/// in `serde_json`.
#[derive(Clone, Debug)]
pub struct Number(Repr);

#[derive(Clone)]
enum Repr {
    I64(i64),
    U64(u64),
    F64(f64),
    /// An integer of 2^64 or more and below 2^120, held in the padding after
    /// the tag and one word, so it costs no allocation. The 120 bits are
    /// `high` (7 bytes, little-endian) above `low`.
    WidePos {
        high: [u8; 7],
        low: u64,
    },
    /// An integer below `i64::MIN` and above -2^120, as its magnitude.
    WideNeg {
        high: [u8; 7],
        low: u64,
    },
    /// A valid JSON number token not stored in any of those. In every build
    /// that is an integer of 2^120 or more (37 digits or more), as its
    /// canonical decimal digits (JSON has one spelling per integer). With
    /// `arbitrary_precision`
    /// it is also a number with a fraction or an exponent, and `-0`, as
    /// written.
    Text(TextBox),
}

/// The widest integer kept without an allocation, in bits. An integer is kept
/// as one exactly when it is below `2^WIDE_BITS`, however it was built, so
/// there is one representation per integer.
const WIDE_BITS: u32 = 120;

/// The most digits of an integer that can be below `2^WIDE_BITS` (about
/// 1.3e36): 37.
const WIDE_DIGITS: usize = 37;

impl Repr {
    /// A wide integer from its sign and magnitude; `None` when `magnitude`
    /// needs more than [`WIDE_BITS`].
    #[allow(clippy::cast_possible_truncation)]
    fn wide(negative: bool, magnitude: u128) -> Option<Self> {
        if magnitude >> WIDE_BITS != 0 {
            return None;
        }
        let mut high = [0; 7];
        high.copy_from_slice(&((magnitude >> 64) as u64).to_le_bytes()[..7]);
        let low = magnitude as u64;
        Some(if negative {
            Self::WideNeg { high, low }
        } else {
            Self::WidePos { high, low }
        })
    }

    /// The sign and magnitude of a wide integer.
    fn wide_parts(&self) -> Option<(bool, u128)> {
        let (negative, high, low) = match *self {
            Self::WidePos { high, low } => (false, high, low),
            Self::WideNeg { high, low } => (true, high, low),
            _ => return None,
        };
        let mut word = [0; 8];
        word[..7].copy_from_slice(&high);
        let magnitude = (u128::from(u64::from_le_bytes(word)) << 64) | u128::from(low);
        Some((negative, magnitude))
    }
}

/// A wide integer as an `i128`: its magnitude is below `2^120`.
#[allow(clippy::cast_possible_wrap)]
fn wide_i128(negative: bool, magnitude: u128) -> i128 {
    if negative {
        -(magnitude as i128)
    } else {
        magnitude as i128
    }
}

/// `magnitude` (below 2^120) as the nearest `f64`, ties to even, without a
/// 128-bit to float conversion (a routine of its own on a small target): the
/// top 64 bits, with every lower bit folded into a sticky bit that sits far
/// below the rounding position, are rounded once by the 64-bit conversion, then
/// scaled by an exact power of two.
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
fn wide_f64(magnitude: u128) -> f64 {
    let shift = (128 - magnitude.leading_zeros()).saturating_sub(64);
    let sticky = u64::from(magnitude & ((1_u128 << shift) - 1) != 0);
    let top = (magnitude >> shift) as u64 | sticky;
    top as f64 * f64::from_bits(u64::from(1023 + shift) << 52)
}

impl fmt::Debug for Repr {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::I64(value) => formatter.debug_tuple("I64").field(value).finish(),
            Self::U64(value) => formatter.debug_tuple("U64").field(value).finish(),
            Self::F64(value) => formatter.debug_tuple("F64").field(value).finish(),
            Self::Text(text) => formatter.debug_tuple("Text").field(&digits(text)).finish(),
            // Shown as the digits it stands for, as a number kept as text was.
            Self::WidePos { .. } | Self::WideNeg { .. } => {
                let (negative, magnitude) = self.wide_parts().unwrap_or_default();
                let mut buffer = itoa::Buffer::new();
                formatter
                    .debug_tuple("Text")
                    .field(&buffer.format(wide_i128(negative, magnitude)))
                    .finish()
            }
        }
    }
}

/// How a number kept as text is stored. Without `arbitrary_precision` that is
/// a wide integer, which is rare, so it sits behind a thin pointer and a
/// `Number` stays 16 bytes (a `Box<str>` would make it 24). With the feature
/// a float is stored this way too, and the extra hop would cost every one.
#[cfg(not(feature = "arbitrary_precision"))]
type TextBox = Box<WideText>;
#[cfg(feature = "arbitrary_precision")]
type TextBox = Box<str>;

/// The digits of an integer of 2^120 or more, in one allocation: a 128-bit
/// integer is at most 40 characters, so the text is kept inside the box. Only
/// a longer one owns a second allocation.
#[cfg(not(feature = "arbitrary_precision"))]
#[derive(Clone)]
enum WideText {
    Inline { len: u8, bytes: [u8; INLINE_TEXT] },
    Heap(Box<str>),
}

/// Sized so that a `WideText` is 48 bytes.
#[cfg(not(feature = "arbitrary_precision"))]
const INLINE_TEXT: usize = 46;

#[cfg(not(feature = "arbitrary_precision"))]
impl core::ops::Deref for WideText {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            // The bytes are the ASCII text that was copied in.
            Self::Inline { len, bytes } => {
                core::str::from_utf8(&bytes[..usize::from(*len)]).unwrap_or_default()
            }
            Self::Heap(text) => text,
        }
    }
}

#[cfg(not(feature = "arbitrary_precision"))]
impl fmt::Debug for WideText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, formatter)
    }
}

#[cfg(not(feature = "arbitrary_precision"))]
fn text_box(text: Cow<'_, str>) -> TextBox {
    if text.len() <= INLINE_TEXT {
        let mut bytes = [0; INLINE_TEXT];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        // At most `INLINE_TEXT`, which fits a `u8`.
        let len = u8::try_from(text.len()).unwrap_or(0);
        return Box::new(WideText::Inline { len, bytes });
    }
    Box::new(WideText::Heap(text.into_owned().into_boxed_str()))
}
#[cfg(feature = "arbitrary_precision")]
fn text_box(text: Cow<'_, str>) -> TextBox {
    text.into_owned().into_boxed_str()
}

#[cfg(not(feature = "arbitrary_precision"))]
#[allow(clippy::boxed_local)]
fn text_into_string(text: TextBox) -> String {
    match *text {
        WideText::Heap(text) => String::from(text),
        WideText::Inline { len, bytes } => {
            String::from(core::str::from_utf8(&bytes[..usize::from(len)]).unwrap_or_default())
        }
    }
}
#[cfg(feature = "arbitrary_precision")]
fn text_into_string(text: TextBox) -> String {
    String::from(text)
}

fn digits(text: &TextBox) -> &str {
    text
}
impl Number {
    /// Creates a JSON number from a finite float.
    #[must_use]
    pub fn from_f64(value: f64) -> Option<Self> {
        value.is_finite().then_some(Self(Repr::F64(value)))
    }

    /// Creates a JSON number from an `i128`.
    ///
    /// Always `Some` since 0.2.1: an integer outside the `i64`/`u64` range is
    /// kept exactly, as the integer itself below 2^120 and as its decimal
    /// digits (one allocation) beyond. The `Option` is kept for
    /// compatibility with 0.2.0, where it was `None` for such a value unless
    /// the `arbitrary_precision` feature was on.
    #[must_use]
    pub fn from_i128(value: i128) -> Option<Self> {
        Some(Self::from(value))
    }

    /// Creates a JSON number from a `u128`.
    ///
    /// Always `Some` since 0.2.1: an integer outside the `u64` range is kept
    /// exactly, as the integer itself below 2^120 and as its decimal digits
    /// (one allocation) beyond. The `Option` is kept for
    /// compatibility with 0.2.0, where it was `None` for such a value unless
    /// the `arbitrary_precision` feature was on.
    #[must_use]
    pub fn from_u128(value: u128) -> Option<Self> {
        Some(Self::from(value))
    }

    #[must_use]
    pub fn is_i64(&self) -> bool {
        self.as_i64().is_some()
    }

    #[must_use]
    pub const fn is_u64(&self) -> bool {
        matches!(self.0, Repr::U64(_))
    }

    /// Whether this is a float. With `arbitrary_precision`, a number kept
    /// as text is a float when it has a fraction or exponent, or is `-0`,
    /// and its value is a finite `f64`.
    #[must_use]
    pub fn is_f64(&self) -> bool {
        match &self.0 {
            Repr::F64(_) => true,
            Repr::Text(text) => !is_integer_text(text) && self.as_f64().is_some(),
            Repr::I64(_) | Repr::U64(_) | Repr::WidePos { .. } | Repr::WideNeg { .. } => false,
        }
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.0 {
            Repr::I64(value) => Some(value),
            Repr::U64(value) => i64::try_from(value).ok(),
            Repr::F64(_) | Repr::Text(_) | Repr::WidePos { .. } | Repr::WideNeg { .. } => None,
        }
    }

    /// The number as an `i128`, when it is an integer that fits, however it
    /// is stored.
    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        match &self.0 {
            Repr::I64(value) => Some(i128::from(*value)),
            Repr::U64(value) => Some(i128::from(*value)),
            Repr::F64(_) => None,
            Repr::WidePos { .. } | Repr::WideNeg { .. } => self
                .0
                .wide_parts()
                .map(|(negative, magnitude)| wide_i128(negative, magnitude)),
            Repr::Text(text) => text_i128(text),
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self.0 {
            Repr::I64(value) => u64::try_from(value).ok(),
            Repr::U64(value) => Some(value),
            Repr::F64(_) | Repr::Text(_) | Repr::WidePos { .. } | Repr::WideNeg { .. } => None,
        }
    }

    /// The number as a `u128`, when it is a nonnegative integer that fits,
    /// however it is stored.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match &self.0 {
            Repr::I64(value) => u128::try_from(*value).ok(),
            Repr::U64(value) => Some(u128::from(*value)),
            Repr::F64(_) | Repr::WideNeg { .. } => None,
            Repr::WidePos { .. } => self.0.wide_parts().map(|(_, magnitude)| magnitude),
            Repr::Text(text) => text_u128(text),
        }
    }

    /// The number as an `f64`. A number kept as text (an integer outside the
    /// 64-bit range) is converted with correct rounding, and one too large
    /// for `f64` (above `f64::MAX`) gives `None`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_f64(&self) -> Option<f64> {
        match &self.0 {
            Repr::I64(value) => Some(*value as f64),
            Repr::U64(value) => Some(*value as f64),
            Repr::F64(value) => Some(*value),
            // Rounded to nearest, ties to even, as the text parser does.
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                self.0.wide_parts().map(|(negative, magnitude)| {
                    let value = wide_f64(magnitude);
                    if negative {
                        -value
                    } else {
                        value
                    }
                })
            }
            Repr::Text(text) => text_f64(text),
        }
    }

    /// The number as a [`Decimal`], exactly: an integer, or a number kept as
    /// text (an integer outside the 64-bit range, and with
    /// `arbitrary_precision` also a fraction or exponent, with the scale as
    /// written). `None` for an `f64`, which cannot be trusted to hold the digits
    /// that were written, and for a value outside the range of a `Decimal`.
    /// [`Number::as_decimal_lossy`] accepts an `f64` too.
    ///
    /// Without `arbitrary_precision` a parsed fraction is an `f64`, so this is
    /// `None` for it (read it from a `Document`, a typed field, or a string
    /// instead).
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Number;
    ///
    /// let wide: Number = "123456789012345678901234567890".parse()?;
    /// assert_eq!(
    ///     wide.as_decimal().map(|d| d.to_string()).as_deref(),
    ///     Some("123456789012345678901234567890"),
    /// );
    /// assert_eq!(Number::from_f64(19.9).unwrap().as_decimal(), None);
    /// # Ok::<(), blazingly_json::Error>(())
    /// ```
    #[must_use]
    pub fn as_decimal(&self) -> Option<Decimal> {
        match &self.0 {
            Repr::I64(value) => Some(Decimal::from(*value)),
            Repr::U64(value) => Some(Decimal::from(*value)),
            Repr::F64(_) => None,
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                let (negative, magnitude) = self.0.wide_parts()?;
                let mut buffer = itoa::Buffer::new();
                Decimal::from_json_number(buffer.format(wide_i128(negative, magnitude)).as_bytes())
                    .ok()
            }
            Repr::Text(text) => Decimal::from_json_number(text.as_bytes()).ok(),
        }
    }

    /// Like [`Number::as_decimal`], and an `f64` too when its shortest text has
    /// at most 15 significant digits (so `19.9` is `19.9`, with the scale of
    /// that text). It is exact for any number written with at most 15 digits.
    /// An `f64` of 2^53 (about 9.007e15) or more is `None`: a big integer that
    /// was turned into a float (`10000000000000000000001` is `1e22`) is not
    /// taken for the number it stands for. It cannot see a fraction written with
    /// 16 or more digits that rounds to a double printing in 15 or fewer:
    /// `0.1000000000000000000001` gives `0.1`.
    #[must_use]
    pub fn as_decimal_lossy(&self) -> Option<Decimal> {
        match &self.0 {
            Repr::F64(value) => crate::decimal::serde::from_f64_guarded(*value).ok(),
            _ => self.as_decimal(),
        }
    }

    /// A number holding `value` exactly, as `serde_json`'s `Number` cannot: with
    /// `arbitrary_precision` always, with the digits and scale as `value`
    /// prints. Without it a `Number` holds an integer exactly and a fraction
    /// only as an `f64`, so this is `Some` for a whole number at scale 0 and
    /// `None` for anything with a scale (`19.90`, and `2.00` too, whose scale
    /// an integer cannot keep). Convert such a value to
    /// [`Value::String`](crate::Value::String) instead, which is what
    /// [`to_value`](crate::to_value) does.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, Number};
    ///
    /// let whole: Decimal = "1234".parse()?;
    /// assert_eq!(Number::from_decimal(whole).unwrap().as_i64(), Some(1234));
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn from_decimal(value: Decimal) -> Option<Self> {
        #[cfg(feature = "arbitrary_precision")]
        {
            Self::from_text(Cow::Owned(String::from(value.to_text().as_str())))
        }
        #[cfg(not(feature = "arbitrary_precision"))]
        {
            (value.scale() == 0).then(|| Self::from(value.mantissa()))
        }
    }

    /// The number's JSON text: borrowed when it is kept as text (an integer
    /// of 2^120 or more; with `arbitrary_precision` also a float and `-0`),
    /// formatted otherwise (as [`fmt::Display`] does).
    #[must_use]
    pub fn as_str(&self) -> Cow<'_, str> {
        self.text().unwrap_or_else(|| Cow::Owned(self.to_string()))
    }

    /// The text of a number kept as text, an integer outside the 64-bit range
    /// included: borrowed when it is stored as text, formatted (into one
    /// exactly sized string, with no formatter in between) when it is stored
    /// as an integer. Nothing here reaches float formatting, so a program that
    /// only reads a `Value` does not link it.
    pub(crate) fn text(&self) -> Option<Cow<'_, str>> {
        match &self.0 {
            Repr::Text(text) => Some(Cow::Borrowed(digits(text))),
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                let (negative, magnitude) = self.0.wide_parts().unwrap_or_default();
                Some(Cow::Owned(String::from(
                    itoa::Buffer::new().format(wide_i128(negative, magnitude)),
                )))
            }
            _ => None,
        }
    }

    /// The text of a number that owns its text: an integer of 2^120 or more.
    #[cfg(not(feature = "arbitrary_precision"))]
    pub(crate) fn stored_text(&self) -> Option<&str> {
        match &self.0 {
            Repr::Text(text) => Some(digits(text)),
            _ => None,
        }
    }

    /// Builds a number from a valid JSON number token, keeping its text
    /// unless it is an integer in the 64-bit range.
    ///
    /// Without `arbitrary_precision`, callers pass integer tokens only: the
    /// parser's wide integers and a `Document`'s text nodes.
    pub(crate) fn from_valid_text(text: Cow<'_, str>) -> Self {
        debug_assert!(cfg!(feature = "arbitrary_precision") || is_integer_text(&text));
        if let Some(integer) = integer_text(&text) {
            // The longest `i64` or `u64` is 20 characters.
            if integer.len() <= 20 {
                if integer.starts_with('-') {
                    if let Ok(value) = integer.parse::<i64>() {
                        return Self::from(value);
                    }
                } else if let Ok(value) = integer.parse::<u64>() {
                    return Self(Repr::U64(value));
                }
            }
            if let Some(number) = Self::wide_integer(integer) {
                return number;
            }
        }
        Self(Repr::Text(text_box(text)))
    }

    /// Like [`Self::from_valid_text`], after checking that `text` is one JSON
    /// number token. Without `arbitrary_precision`, a fraction, an exponent or
    /// `-0` is read as an `f64` (`None` when it is not finite).
    pub(crate) fn from_text(text: Cow<'_, str>) -> Option<Self> {
        if !is_number_token(text.as_bytes()) {
            return None;
        }
        #[cfg(not(feature = "arbitrary_precision"))]
        if !is_integer_text(&text) {
            return text_f64(&text).and_then(Self::from_f64);
        }
        Some(Self::from_valid_text(text))
    }

    /// Like [`Self::from_text`], for the text of a token map read from input.
    ///
    /// Without `arbitrary_precision` the only token this crate ever hands out
    /// is an integer outside the `i64`/`u64` range, so that is the only text
    /// accepted: any other one-member `{"$serde_json::private::Number": ...}`
    /// object is ordinary JSON and stays what it says it is (a document
    /// written by `to_string` reads back as it was, and `Value` and
    /// `Document` agree on it). With the feature the token is strict and any
    /// valid number text is accepted, as in 0.2.0.
    pub(crate) fn from_token_text(text: &str) -> Option<Self> {
        #[cfg(not(feature = "arbitrary_precision"))]
        {
            Self::wide_integer(text)
        }
        #[cfg(feature = "arbitrary_precision")]
        Self::from_text(Cow::Borrowed(text))
    }

    /// The number for `text` when it is a JSON integer token that fits neither
    /// `i64` nor `u64`, which is the one kind of text a `Number` keeps
    /// without `arbitrary_precision`. One validation: the digits are read once,
    /// into the integer or, from 2^120, into one allocation. `None` for
    /// anything else.
    pub(crate) fn wide_integer(text: &str) -> Option<Self> {
        let (negative, digits) = match text.as_bytes() {
            [b'-', digits @ ..] => (true, digits),
            digits => (false, digits),
        };
        // 18 digits always fit `i64`, and a JSON integer has no leading zero.
        if digits.len() < 19 || !matches!(digits[0], b'1'..=b'9') {
            return None;
        }
        if digits.len() > WIDE_DIGITS {
            return (crate::swar::digit_run(digits) == digits.len())
                .then(|| Self(Repr::Text(text_box(Cow::Borrowed(text)))));
        }
        let magnitude = digits_magnitude(digits)?;
        // 21 digits or more exceed `u64` and `i64::MIN`; 19 or 20 may fit.
        let fits = if negative {
            magnitude <= 1 << 63
        } else {
            magnitude <= u128::from(u64::MAX)
        };
        if fits {
            return None;
        }
        // From 2^120 up (a 37-digit integer may be) it is kept as its digits.
        Some(
            Repr::wide(negative, magnitude)
                .map_or_else(|| Self(Repr::Text(text_box(Cow::Borrowed(text)))), Self),
        )
    }

    /// Visits the number as `serde_json`'s `Number` deserializer does: an
    /// integer in range natively, a float as `f64`. A number kept as text is
    /// visited as `u128` or `i128` when it is an integer that fits one, as
    /// `f64` when its text is exactly how that `f64` is written (so nothing is
    /// lost), and through the private token map otherwise.
    pub(crate) fn visit<'de, V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> crate::Result<V::Value> {
        match self.0 {
            Repr::U64(value) => visitor.visit_u64(value),
            Repr::I64(value) => visitor.visit_i64(value),
            Repr::F64(value) => visitor.visit_f64(value),
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                let (negative, magnitude) = self.0.wide_parts().unwrap_or_default();
                visit_wide(negative, magnitude, visitor)
            }
            Repr::Text(text) => visit_text(text, visitor),
        }
    }
}

/// Visits an integer kept as sign and magnitude, as [`visit_text`] visits its
/// digits: as the token map without `arbitrary_precision`, as `u128` or
/// `i128` with it.
#[cold]
#[inline(never)]
fn visit_wide<'de, V: serde::de::Visitor<'de>>(
    negative: bool,
    magnitude: u128,
    visitor: V,
) -> crate::Result<V::Value> {
    let value = wide_i128(negative, magnitude);
    #[cfg(feature = "arbitrary_precision")]
    if negative {
        visitor.visit_i128(value)
    } else {
        visitor.visit_u128(magnitude)
    }
    #[cfg(not(feature = "arbitrary_precision"))]
    visitor.visit_map(NumberTokenMap::new(Cow::Owned(String::from(
        itoa::Buffer::new().format(value),
    ))))
}

#[cold]
#[inline(never)]
fn visit_text<'de, V: serde::de::Visitor<'de>>(
    text: TextBox,
    visitor: V,
) -> crate::Result<V::Value> {
    // Without `arbitrary_precision` every integer text goes out as the token
    // map, as the parser hands it over: serde's buffer for untagged,
    // internally tagged and flattened data has no 128-bit variant, so
    // `visit_u128` would fail there for an integer that fits 128 bits. Typed
    // `u128`/`i128` targets do not come through here (they read
    // `as_u128`/`as_i128`).
    #[cfg(not(feature = "arbitrary_precision"))]
    if is_integer_text(&text) {
        return visitor.visit_map(NumberTokenMap::new(Cow::Owned(text_into_string(text))));
    }
    #[cfg(feature = "arbitrary_precision")]
    if is_integer_text(&text) {
        if let Some(value) = text_u128(&text) {
            return visitor.visit_u128(value);
        }
        if let Some(value) = text_i128(&text) {
            return visitor.visit_i128(value);
        }
    } else if let Some(value) = text_f64(&text) {
        // Only the spelling the serializer writes back, so a `Value` built
        // from the visit is equal to this one and prints the same text.
        if *zmij::Buffer::new().format_finite(value) == *text {
            return visitor.visit_f64(value);
        }
    }
    visitor.visit_map(NumberTokenMap::new(Cow::Owned(text_into_string(text))))
}

/// The integer written by `digits`, a run of at most 37 ASCII digits, or
/// `None` if a byte is not a digit. Two independent chains of at most 19
/// digits each (below `10^19`, so a `u64`), joined once.
fn digits_magnitude(digits: &[u8]) -> Option<u128> {
    let (head, tail) = digits.split_at(digits.len().saturating_sub(19));
    Some(u128::from(digits_u64(head)?) * 10_000_000_000_000_000_000 + u128::from(digits_u64(tail)?))
}

/// The integer written by `digits`, a run of at most 19 ASCII digits (below
/// `10^19`, so a `u64`), or `None` if a byte is not a digit. On a 64-bit target
/// eight digits are read at a time, then the last seven or fewer one by one;
/// a smaller target keeps its code small and reads them one by one.
fn digits_u64(digits: &[u8]) -> Option<u64> {
    let mut value = 0_u64;
    #[cfg(target_pointer_width = "64")]
    let rest = {
        let mut chunks = digits.chunks_exact(8);
        for chunk in &mut chunks {
            let word = u64::from_le_bytes(chunk.try_into().ok()?);
            value = value * 100_000_000 + u64::from(eight_digits(word)?);
        }
        chunks.remainder()
    };
    #[cfg(not(target_pointer_width = "64"))]
    let rest = digits;
    for &byte in rest {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        value = value * 10 + u64::from(digit);
    }
    Some(value)
}

/// The value of eight ASCII digits loaded as a little-endian word (the first
/// digit is the lowest byte), or `None` if one is not a digit.
#[cfg(target_pointer_width = "64")]
#[allow(clippy::cast_possible_truncation)]
fn eight_digits(word: u64) -> Option<u32> {
    const LOW_NIBBLES: u64 = 0x0F0F_0F0F_0F0F_0F0F;
    const HIGH_NIBBLES: u64 = !LOW_NIBBLES;
    // Every byte is `0x30..=0x39`: the high nibble is 3, and adding 6 keeps it
    // 3 (a low nibble of ten or more carries into it).
    if (word & HIGH_NIBBLES) | ((word.wrapping_add(0x0606_0606_0606_0606) & HIGH_NIBBLES) >> 4)
        != 0x3333_3333_3333_3333
    {
        return None;
    }
    // Digits to pairs, pairs to quads, quads to the eight.
    let word = (word & LOW_NIBBLES).wrapping_mul(2561) >> 8;
    let word = (word & 0x00FF_00FF_00FF_00FF).wrapping_mul(6_553_601) >> 16;
    let word = (word & 0x0000_FFFF_0000_FFFF).wrapping_mul(42_949_672_960_001) >> 32;
    Some(word as u32)
}
/// `text` without a fraction, an exponent, or the `-0` that the parser
/// reads as a float.
fn integer_text(text: &str) -> Option<&str> {
    is_integer_text(text).then_some(text)
}

fn is_integer_text(text: &str) -> bool {
    text != "-0" && !text.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E'))
}

/// An integer token as a `u128`, when it fits. A text too long to fit is
/// rejected by its length, without being scanned.
pub(crate) fn text_u128(text: &str) -> Option<u128> {
    if text.len() >= MAX_128_LEN {
        return None;
    }
    integer_text(text)?.parse().ok()
}

/// An integer token as an `i128`, when it fits. A text too long to fit is
/// rejected by its length, without being scanned.
pub(crate) fn text_i128(text: &str) -> Option<i128> {
    if text.len() > MAX_128_LEN {
        return None;
    }
    integer_text(text)?.parse().ok()
}

/// A valid number token as a finite `f64`, or `None` when it is too large.
pub(crate) fn text_f64(text: &str) -> Option<f64> {
    crate::float::parse_f64_outlined(text.as_bytes())
        .filter(|&(value, consumed)| consumed == text.len() && value.is_finite())
        .map(|(value, _)| value)
}

/// Whether `bytes` is exactly one JSON number token.
pub(crate) fn is_number_token(bytes: &[u8]) -> bool {
    crate::de::compact_number_end(bytes, 0) == Some(bytes.len())
}

pub(crate) fn invalid_number() -> Error {
    Error::message("invalid JSON number")
}

/// Equality is an equivalence relation in every build, and [`Hash`] agrees
/// with it.
///
/// Every number has one representation, so two numbers of different kinds are
/// never equal: `1` (an integer) is not `1.0` (a float), as in `serde_json`.
/// Integers are equal when their values are, however they were built.
///
/// Without `arbitrary_precision` floats compare as `f64` values, so `0.0 ==
/// -0.0`, as in `serde_json`. With it a number is its JSON text, as in
/// `serde_json` with that feature: a float compares by the shortest text that
/// prints it, so `-0.0 != 0.0`, a float equals a number kept as text exactly
/// when that text is how the float prints (`Number::from_f64(0.5)` equals a
/// parsed `0.5`, not a parsed `0.50`), and two texts are equal when they are
/// the same (`1.0 != 1.00`).
///
/// # Examples
///
/// ```
/// use blazingly_json::Number;
/// use std::collections::HashSet;
///
/// let a: Number = "18446744073709551617".parse()?;
/// let b: Number = "18446744073709551618".parse()?;
/// // Wide integers stay distinct: they are not rounded to an `f64`.
/// let set: HashSet<Number> = [a.clone(), b, a].into_iter().collect();
/// assert_eq!(set.len(), 2);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::I64(left), Repr::I64(right)) => left == right,
            (Repr::U64(left), Repr::U64(right)) => left == right,
            // IEEE equality: `0.0 == -0.0`; a `Number` is never NaN.
            #[cfg(not(feature = "arbitrary_precision"))]
            (Repr::F64(left), Repr::F64(right)) => left == right,
            // By the text the float prints as, which is one text per bit
            // pattern (the shortest that reads back as it): so by the bits,
            // and `-0.0 != 0.0`. Comparing by value here would make `0.0 ==
            // -0.0 == "-0.0"` while `0.0 != "-0.0"`, which is not transitive.
            #[cfg(feature = "arbitrary_precision")]
            (Repr::F64(left), Repr::F64(right)) => left.to_bits() == right.to_bits(),
            (Repr::Text(left), Repr::Text(right)) => digits(left) == digits(right),
            (Repr::WidePos { .. }, Repr::WidePos { .. })
            | (Repr::WideNeg { .. }, Repr::WideNeg { .. }) => {
                self.0.wide_parts() == other.0.wide_parts()
            }
            #[cfg(feature = "arbitrary_precision")]
            (Repr::Text(text), Repr::F64(value)) | (Repr::F64(value), Repr::Text(text)) => {
                **text == *zmij::Buffer::new().format_finite(*value)
            }
            _ => false,
        }
    }
}

impl Eq for Number {}

/// Consistent with [`PartialEq`]: numbers that are equal hash the same (so
/// `0.0` and `-0.0` do without `arbitrary_precision`, and with it a float
/// hashes as the text it prints as, like an equal number kept as text).
impl core::hash::Hash for Number {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        match &self.0 {
            Repr::I64(value) => {
                state.write_u8(0);
                value.hash(state);
            }
            Repr::U64(value) => {
                state.write_u8(1);
                value.hash(state);
            }
            #[cfg(not(feature = "arbitrary_precision"))]
            Repr::F64(value) => {
                state.write_u8(2);
                // `0.0` and `-0.0` are equal, so they hash alike.
                let value = if *value == 0.0 { 0.0_f64 } else { *value };
                value.to_bits().hash(state);
            }
            #[cfg(feature = "arbitrary_precision")]
            Repr::F64(value) => {
                state.write_u8(4);
                zmij::Buffer::new().format_finite(*value).hash(state);
            }
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                state.write_u8(3);
                self.0.wide_parts().hash(state);
            }
            Repr::Text(text) => {
                state.write_u8(4);
                digits(text).hash(state);
            }
        }
    }
}

impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::I64(value) => value.fmt(formatter),
            Repr::U64(value) => value.fmt(formatter),
            Repr::F64(value) => formatter.write_str(zmij::Buffer::new().format_finite(*value)),
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                let (negative, magnitude) = self.0.wide_parts().unwrap_or_default();
                formatter.write_str(itoa::Buffer::new().format(wide_i128(negative, magnitude)))
            }
            Repr::Text(text) => formatter.write_str(digits(text)),
        }
    }
}

/// Parses exactly one JSON number, with no surrounding whitespace.
///
/// The number is classified as the parser classifies it for [`crate::Value`]:
/// `-0` and any number with a fraction or exponent is a float (`1e400`, which
/// is not finite, is a `Data` error), and an integer outside the `i64`/`u64`
/// range is kept exactly as its digits. With the `arbitrary_precision`
/// feature, floats and `-0` are kept as text too.
impl FromStr for Number {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        crate::de::number_from_str(text)
    }
}

impl Serialize for Number {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Repr::I64(value) => serializer.serialize_i64(*value),
            Repr::U64(value) => serializer.serialize_u64(*value),
            Repr::F64(value) => serializer.serialize_f64(*value),
            Repr::WidePos { .. } | Repr::WideNeg { .. } => {
                let (negative, magnitude) = self.0.wide_parts().unwrap_or_default();
                serialize_wide(negative, magnitude, serializer)
            }
            Repr::Text(text) => serialize_text(digits(text), serializer),
        }
    }
}

/// Serializes an integer kept as sign and magnitude. Without
/// `arbitrary_precision` it goes out as a native `u128`/`i128`, which serde's
/// data model carries and `serde_json`, CBOR, `postcard` and `bincode` write
/// exactly. With the feature it goes out as the token struct, as every text
/// number does, so the output does not depend on how the integer is stored.
#[cold]
#[inline(never)]
fn serialize_wide<S: serde::Serializer>(
    negative: bool,
    magnitude: u128,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let value = wide_i128(negative, magnitude);
    #[cfg(feature = "arbitrary_precision")]
    {
        serialize_token(itoa::Buffer::new().format(value), serializer)
    }
    #[cfg(not(feature = "arbitrary_precision"))]
    if negative {
        serializer.serialize_i128(value)
    } else {
        serializer.serialize_u128(magnitude)
    }
}

/// Serializes a number kept as text. Without `arbitrary_precision` that is an
/// integer outside the 64-bit range: it goes out as a native `u128`/`i128`
/// when it fits one (serde's data model carries those, and `serde_json`,
/// CBOR, `postcard` and `bincode` write them exactly), and as the token
/// struct otherwise. This crate's serializers write the digits either way.
#[cold]
#[inline(never)]
pub(crate) fn serialize_text<S: serde::Serializer>(
    text: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    #[cfg(not(feature = "arbitrary_precision"))]
    {
        if let Some(value) = text_u128(text) {
            return serializer.serialize_u128(value);
        }
        if let Some(value) = text_i128(text) {
            return serializer.serialize_i128(value);
        }
    }
    serialize_token(text, serializer)
}

/// Serializes a number token as `serde_json`'s arbitrary-precision struct,
/// which JSON serializers write verbatim.
fn serialize_token<S: serde::Serializer>(text: &str, serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;

    let mut number = serializer.serialize_struct(NUMBER_TOKEN, 1)?;
    number.serialize_field(NUMBER_TOKEN, text)?;
    number.end()
}

/// The visitor behind `Number`'s `Deserialize`; the text parser also uses it
/// for [`Number::from_str`].
pub(crate) struct NumberVisitor;

impl<'de> serde::de::Visitor<'de> for NumberVisitor {
    type Value = Number;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON number")
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Number::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(Number::from(value))
    }

    fn visit_i128<E: serde::de::Error>(self, value: i128) -> Result<Self::Value, E> {
        Ok(Number::from(value))
    }

    fn visit_u128<E: serde::de::Error>(self, value: u128) -> Result<Self::Value, E> {
        Ok(Number::from(value))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Number::from_f64(value).ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        if map.next_key_seed(NumberKey)? != Some(true) {
            return Err(serde::de::Error::invalid_type(
                serde::de::Unexpected::Map,
                &self,
            ));
        }
        let number = map.next_value_seed(NumberTextSeed)?;
        finish_token_map(map)?;
        Ok(number)
    }
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NumberVisitor)
    }
}

/// The token map must hold the token alone.
pub(crate) fn finish_token_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
        return Err(serde::de::Error::custom("invalid JSON number"));
    }
    Ok(())
}

/// Reads a map key and tells whether it is the number token.
struct NumberKey;

impl<'de> DeserializeSeed<'de> for NumberKey {
    type Value = bool;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for NumberKey {
    type Value = bool;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the number marker")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<bool, E> {
        Ok(value == NUMBER_TOKEN)
    }
}

/// Reads the token map's value: the number's text, which is validated.
pub(crate) struct NumberTextSeed;

impl<'de> DeserializeSeed<'de> for NumberTextSeed {
    type Value = Number;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Number, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for NumberTextSeed {
    type Value = Number;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON number as a string")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Number, E> {
        Number::from_token_text(value).ok_or_else(|| E::custom("invalid JSON number"))
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Number, E> {
        Number::from_token_text(&value).ok_or_else(|| E::custom("invalid JSON number"))
    }
}

/// A one-entry map `{NUMBER_TOKEN: text}`, how a number kept as text is
/// handed to a visitor (as `serde_json` does with `arbitrary_precision`).
pub(crate) struct NumberTokenMap<'de> {
    text: Option<Cow<'de, str>>,
    key_emitted: bool,
}

impl<'de> NumberTokenMap<'de> {
    pub(crate) const fn new(text: Cow<'de, str>) -> Self {
        Self {
            text: Some(text),
            key_emitted: false,
        }
    }
}

impl<'de> MapAccess<'de> for NumberTokenMap<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> crate::Result<Option<K::Value>> {
        if self.key_emitted {
            return Ok(None);
        }
        self.key_emitted = true;
        seed.deserialize(serde::de::value::BorrowedStrDeserializer::<Error>::new(
            NUMBER_TOKEN,
        ))
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> crate::Result<V::Value> {
        match self.text.take() {
            Some(Cow::Borrowed(text)) => seed.deserialize(
                serde::de::value::BorrowedStrDeserializer::<Error>::new(text),
            ),
            Some(Cow::Owned(text)) => {
                seed.deserialize(serde::de::value::StringDeserializer::<Error>::new(text))
            }
            None => Err(Error::message("number value was already consumed")),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(usize::from(!self.key_emitted))
    }
}

/// The same one-entry map, for a number that was read already and is carried as
/// a `u128` (`Plain::pack`) instead of as text: what `Decimal` is given for a
/// number of the common shape, so that it is not read twice. A visitor that
/// asks for a string gets the `u128` all the same, so only `Decimal`'s token
/// seed, which knows it, takes this map.
pub(crate) struct PackedTokenMap {
    packed: Option<u128>,
    key_emitted: bool,
}

impl PackedTokenMap {
    pub(crate) const fn new(packed: u128) -> Self {
        Self {
            packed: Some(packed),
            key_emitted: false,
        }
    }
}

impl<'de> MapAccess<'de> for PackedTokenMap {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> crate::Result<Option<K::Value>> {
        if self.key_emitted {
            return Ok(None);
        }
        self.key_emitted = true;
        seed.deserialize(serde::de::value::BorrowedStrDeserializer::<Error>::new(
            NUMBER_TOKEN,
        ))
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> crate::Result<V::Value> {
        match self.packed.take() {
            Some(packed) => {
                seed.deserialize(serde::de::value::U128Deserializer::<Error>::new(packed))
            }
            None => Err(Error::message("number value was already consumed")),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(usize::from(!self.key_emitted))
    }
}

macro_rules! from_signed {
    ($($type:ty),+ $(,)?) => {
        $(
            impl From<$type> for Number {
                fn from(value: $type) -> Self {
                    let value = i64::try_from(value).expect("signed primitive fits in i64");
                    if value < 0 {
                        Self(Repr::I64(value))
                    } else {
                        Self(Repr::U64(
                            u64::try_from(value).expect("nonnegative i64 fits in u64"),
                        ))
                    }
                }
            }
        )+
    };
}

macro_rules! from_unsigned {
    ($($type:ty),+ $(,)?) => {
        $(
            impl From<$type> for Number {
                fn from(value: $type) -> Self {
                    Self(Repr::U64(u64::try_from(value).expect("unsigned primitive fits in u64")))
                }
            }
        )+
    };
}

from_signed!(i8, i16, i32, i64, isize);
from_unsigned!(u8, u16, u32, u64, usize);

/// Every 128-bit integer is a JSON integer: outside the `i64`/`u64` range it
/// is kept as the integer itself up to 120 bits, and as its decimal digits
/// beyond.
impl From<i128> for Number {
    fn from(value: i128) -> Self {
        if let Ok(value) = u64::try_from(value) {
            Self(Repr::U64(value))
        } else if let Ok(value) = i64::try_from(value) {
            Self(Repr::I64(value))
        } else if let Some(repr) = Repr::wide(value < 0, value.unsigned_abs()) {
            Self(repr)
        } else {
            Self(Repr::Text(text_box(Cow::Borrowed(
                itoa::Buffer::new().format(value),
            ))))
        }
    }
}

/// Every 128-bit integer is a JSON integer: outside the `u64` range it is kept
/// as the integer itself up to 120 bits, and as its decimal digits beyond.
impl From<u128> for Number {
    fn from(value: u128) -> Self {
        if let Ok(value) = u64::try_from(value) {
            Self(Repr::U64(value))
        } else if let Some(repr) = Repr::wide(false, value) {
            Self(repr)
        } else {
            Self(Repr::Text(text_box(Cow::Borrowed(
                itoa::Buffer::new().format(value),
            ))))
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_pointer_width = "64")]
    use super::eight_digits;
    use super::{digits_magnitude, digits_u64, wide_f64};
    use alloc::string::String;

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn eight_digits_reads_every_digit_in_every_place_and_refuses_any_other_byte() {
        for place in 0..8 {
            for digit in 0..=9_u8 {
                let mut bytes = *b"00000000";
                bytes[place] = b'0' + digit;
                let expected = u32::from(digit) * 10_u32.pow(7 - u32::try_from(place).unwrap());
                assert_eq!(eight_digits(u64::from_le_bytes(bytes)), Some(expected));
            }
            for byte in 0..=u8::MAX {
                if byte.is_ascii_digit() {
                    continue;
                }
                let mut bytes = *b"12345678";
                bytes[place] = byte;
                assert_eq!(eight_digits(u64::from_le_bytes(bytes)), None, "{byte:#04x}");
            }
        }
        assert_eq!(
            eight_digits(u64::from_le_bytes(*b"99999999")),
            Some(99_999_999)
        );
    }

    #[test]
    fn a_run_of_digits_reads_as_std_reads_it() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        for length in 0..=19_usize {
            for _ in 0..200 {
                let text: String = (0..length)
                    .map(|_| {
                        state = state
                            .wrapping_mul(6_364_136_223_846_793_005)
                            .wrapping_add(1_442_695_040_888_963_407);
                        char::from(b'0' + u8::try_from((state >> 33) % 10).unwrap())
                    })
                    .collect();
                let expected = if length == 0 {
                    0
                } else {
                    text.parse::<u64>().unwrap()
                };
                assert_eq!(digits_u64(text.as_bytes()), Some(expected), "{text}");
                if length > 0 {
                    for place in 0..length {
                        let mut bytes = text.clone().into_bytes();
                        bytes[place] = b'/';
                        assert_eq!(digits_u64(&bytes), None);
                        bytes[place] = b':';
                        assert_eq!(digits_u64(&bytes), None);
                    }
                }
            }
        }
        assert_eq!(
            digits_u64(b"9999999999999999999"),
            Some(9_999_999_999_999_999_999)
        );
    }

    #[test]
    #[allow(clippy::cast_precision_loss)]
    fn a_wide_magnitude_rounds_to_a_float_as_the_hardware_does() {
        let mut state = 0x2545_f491_4f6c_dd1d_u64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let check = |magnitude: u128| {
            assert_eq!(
                wide_f64(magnitude).to_bits(),
                (magnitude as f64).to_bits(),
                "{magnitude}"
            );
        };
        for bits in 1..120_u32 {
            let base = 1_u128 << bits;
            // Around every power of two, and the ties and near-ties of the
            // 53-bit significand: halfway, a hair under, and a hair over.
            for around in [base - 1, base, base + 1] {
                check(around);
            }
            if bits > 53 {
                let half = 1_u128 << (bits - 54);
                for tie in [
                    base + half,
                    base + half - 1,
                    base + half + 1,
                    base + 3 * half,
                ] {
                    check(tie);
                }
                // The same with a lower bit set far below the rounding position.
                check(base + half + 1 + (u128::from(next()) & ((1 << (bits - 54)) - 1)));
            }
            for _ in 0..50 {
                let wide = (u128::from(next()) << 64) | u128::from(next());
                check(wide & (base | (base - 1)));
            }
        }
        check(u128::from(u64::MAX));
        check((1_u128 << 120) - 1);
    }

    #[test]
    fn a_wide_magnitude_reads_as_std_reads_it() {
        for text in [
            "1",
            "18446744073709551616",
            "99999999999999999999999999999999999",
            "123456789012345678901234567890123456",
            "1329227995784915872903807060280344575",
            "9999999999999999999999999999999999999",
        ] {
            assert_eq!(digits_magnitude(text.as_bytes()), text.parse::<u128>().ok());
            let mut bytes = text.as_bytes().to_vec();
            let last = bytes.len() - 1;
            bytes[last] = b'x';
            assert_eq!(digits_magnitude(&bytes), None);
        }
    }
}
