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
/// of a typed struct therefore holds any JSON integer exactly.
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

#[derive(Clone, Debug)]
enum Repr {
    I64(i64),
    U64(u64),
    F64(f64),
    /// A valid JSON number token not stored natively. In every build that is
    /// an integer outside the `i64`/`u64` range, as its canonical decimal
    /// digits (JSON has one spelling per integer). With `arbitrary_precision`
    /// it is also a number with a fraction or an exponent, and `-0`, as
    /// written.
    Text(TextBox),
}

/// How a number kept as text is stored. Without `arbitrary_precision` that is
/// a wide integer, which is rare, so it sits behind a thin pointer and a
/// `Number` stays 16 bytes (a `Box<str>` would make it 24). With the feature
/// a float is stored this way too, and the extra hop would cost every one.
#[cfg(not(feature = "arbitrary_precision"))]
type TextBox = Box<WideText>;
#[cfg(feature = "arbitrary_precision")]
type TextBox = Box<str>;

/// The digits of a wide integer, in one allocation: a 128-bit integer is at
/// most 40 characters, so the text is kept inside the box. Only a longer one
/// owns a second allocation.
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
    /// kept as its decimal digits (one allocation). The `Option` is kept for
    /// compatibility with 0.2.0, where it was `None` for such a value unless
    /// the `arbitrary_precision` feature was on.
    #[must_use]
    pub fn from_i128(value: i128) -> Option<Self> {
        Some(Self::from(value))
    }

    /// Creates a JSON number from a `u128`.
    ///
    /// Always `Some` since 0.2.1: an integer outside the `u64` range is kept as
    /// its decimal digits (one allocation). The `Option` is kept for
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
            Repr::I64(_) | Repr::U64(_) => false,
        }
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.0 {
            Repr::I64(value) => Some(value),
            Repr::U64(value) => i64::try_from(value).ok(),
            Repr::F64(_) | Repr::Text(_) => None,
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
            Repr::Text(text) => text_i128(text),
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self.0 {
            Repr::I64(value) => u64::try_from(value).ok(),
            Repr::U64(value) => Some(value),
            Repr::F64(_) | Repr::Text(_) => None,
        }
    }

    /// The number as a `u128`, when it is a nonnegative integer that fits,
    /// however it is stored.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match &self.0 {
            Repr::I64(value) => u128::try_from(*value).ok(),
            Repr::U64(value) => Some(u128::from(*value)),
            Repr::F64(_) => None,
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

    /// The number's JSON text: borrowed when it is kept as text (the digits
    /// of an integer outside the 64-bit range), formatted otherwise (as
    /// [`fmt::Display`] does).
    #[must_use]
    pub fn as_str(&self) -> Cow<'_, str> {
        match &self.0 {
            Repr::Text(text) => Cow::Borrowed(text),
            _ => Cow::Owned(self.to_string()),
        }
    }

    /// The text of a number kept as text.
    pub(crate) fn text(&self) -> Option<&str> {
        match &self.0 {
            Repr::Text(text) => Some(text),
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
            if integer.starts_with('-') {
                if let Ok(value) = integer.parse::<i64>() {
                    return Self::from(value);
                }
            } else if let Ok(value) = integer.parse::<u64>() {
                return Self(Repr::U64(value));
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
    pub(crate) fn from_token_text(text: Cow<'_, str>) -> Option<Self> {
        #[cfg(not(feature = "arbitrary_precision"))]
        {
            is_wide_integer_text(&text).then(|| Self::from_wide_text(text))
        }
        #[cfg(feature = "arbitrary_precision")]
        Self::from_text(text)
    }

    /// Keeps `text` as the digits of a number, which the caller has checked
    /// with [`is_wide_integer_text`]: no second validation, one allocation.
    #[cfg(not(feature = "arbitrary_precision"))]
    pub(crate) fn from_wide_text(text: Cow<'_, str>) -> Self {
        debug_assert!(is_wide_integer_text(&text));
        Self(Repr::Text(text_box(text)))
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
            Repr::Text(text) => visit_text(text, visitor),
        }
    }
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

/// Whether `text` is a JSON integer token that fits neither `i64` nor `u64`,
/// which is the one kind of text a `Number` keeps without
/// `arbitrary_precision`. One pass over the digits.
#[cfg(not(feature = "arbitrary_precision"))]
pub(crate) fn is_wide_integer_text(text: &str) -> bool {
    let negative = text.starts_with('-');
    let digits = text.as_bytes();
    let digits = if negative { &digits[1..] } else { digits };
    // 18 digits always fit `i64`; and a JSON integer has no leading zero.
    if digits.len() < 19
        || !matches!(digits[0], b'1'..=b'9')
        || !digits.iter().all(u8::is_ascii_digit)
    {
        return false;
    }
    // 21 digits or more exceed `u64` (and `-i64::MIN`); 19 or 20 may still fit.
    digits.len() > 20
        || if negative {
            text.parse::<i64>().is_err()
        } else {
            text.parse::<u64>().is_err()
        }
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

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::I64(left), Repr::I64(right)) => left == right,
            (Repr::U64(left), Repr::U64(right)) => left == right,
            (Repr::F64(left), Repr::F64(right)) => left == right,
            (Repr::Text(left), Repr::Text(right)) => digits(left) == digits(right),
            #[cfg(feature = "arbitrary_precision")]
            (Repr::Text(text), Repr::F64(value)) | (Repr::F64(value), Repr::Text(text)) => {
                **text == *zmij::Buffer::new().format_finite(*value)
            }
            _ => false,
        }
    }
}

impl Eq for Number {}

impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Repr::I64(value) => value.fmt(formatter),
            Repr::U64(value) => value.fmt(formatter),
            Repr::F64(value) => formatter.write_str(zmij::Buffer::new().format_finite(*value)),
            Repr::Text(text) => formatter.write_str(text),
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
            Repr::Text(text) => serialize_text(text, serializer),
        }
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
        Number::from_token_text(Cow::Borrowed(value))
            .ok_or_else(|| E::custom("invalid JSON number"))
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Number, E> {
        Number::from_token_text(Cow::Owned(value)).ok_or_else(|| E::custom("invalid JSON number"))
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
/// is kept as its decimal digits.
impl From<i128> for Number {
    fn from(value: i128) -> Self {
        if let Ok(value) = u64::try_from(value) {
            Self(Repr::U64(value))
        } else if let Ok(value) = i64::try_from(value) {
            Self(Repr::I64(value))
        } else {
            Self(Repr::Text(text_box(Cow::Borrowed(
                itoa::Buffer::new().format(value),
            ))))
        }
    }
}

/// Every 128-bit integer is a JSON integer: outside the `u64` range it is kept
/// as its decimal digits.
impl From<u128> for Number {
    fn from(value: u128) -> Self {
        match u64::try_from(value) {
            Ok(value) => Self(Repr::U64(value)),
            Err(_) => Self(Repr::Text(text_box(Cow::Borrowed(
                itoa::Buffer::new().format(value),
            )))),
        }
    }
}
