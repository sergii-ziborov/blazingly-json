use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Serialize};

use crate::Error;

#[cfg(feature = "arbitrary_precision")]
use crate::prelude::*;
#[cfg(feature = "arbitrary_precision")]
use serde::de::{DeserializeSeed, MapAccess};

/// Serde's private name for a number carried as its JSON text.
///
/// It is `serde_json`'s `arbitrary_precision` token, so a number kept as text
/// passes between this crate's and `serde_json`'s serializers, deserializers
/// and `Value`s in both directions.
#[cfg(feature = "arbitrary_precision")]
pub(crate) const NUMBER_TOKEN: &str = "$serde_json::private::Number";

/// A finite JSON number represented without losing signed or unsigned integers.
///
/// Integers that fit `i64` or `u64` are stored as such, other numbers as an
/// `f64`. `Number` is `Clone` but not `Copy` (since 0.2.0), so that the
/// `arbitrary_precision` feature can keep a number's text without changing
/// the type's traits.
///
/// With the `arbitrary_precision` feature, a parsed number that has a
/// fraction or an exponent, `-0`, and an integer outside the `i64`/`u64`
/// range keep their JSON text exactly as written and are serialized back
/// verbatim. Integers in range are still stored as `i64`/`u64` whatever their
/// source, so they have one spelling and never allocate. Two text numbers are
/// equal when their text is (`1.0 != 1.00`), as in `serde_json`.
#[derive(Clone, Debug)]
pub struct Number(Repr);

#[derive(Clone, Debug)]
#[cfg_attr(not(feature = "arbitrary_precision"), derive(Copy))]
enum Repr {
    I64(i64),
    U64(u64),
    F64(f64),
    /// A valid JSON number token that is not an integer in the `i64`/`u64`
    /// range: it has a fraction or an exponent, is `-0`, or is too large.
    #[cfg(feature = "arbitrary_precision")]
    Text(Box<str>),
}

impl Number {
    /// Creates a JSON number from a finite float.
    #[must_use]
    pub fn from_f64(value: f64) -> Option<Self> {
        value.is_finite().then_some(Self(Repr::F64(value)))
    }

    /// Creates a JSON number from an `i128`.
    ///
    /// Returns `None` when the value fits neither `i64` nor `u64`, unless the
    /// `arbitrary_precision` feature is on: then every `i128` is accepted.
    #[must_use]
    pub fn from_i128(value: i128) -> Option<Self> {
        if let Ok(value) = u64::try_from(value) {
            Some(Self(Repr::U64(value)))
        } else if let Ok(value) = i64::try_from(value) {
            Some(Self(Repr::I64(value)))
        } else {
            Self::wide_integer(itoa::Buffer::new().format(value))
        }
    }

    /// Creates a JSON number from a `u128`.
    ///
    /// Returns `None` when the value does not fit `u64`, unless the
    /// `arbitrary_precision` feature is on: then every `u128` is accepted.
    #[must_use]
    pub fn from_u128(value: u128) -> Option<Self> {
        match u64::try_from(value) {
            Ok(value) => Some(Self(Repr::U64(value))),
            Err(_) => Self::wide_integer(itoa::Buffer::new().format(value)),
        }
    }

    /// An integer outside the 64-bit range, as decimal digits.
    #[cfg(feature = "arbitrary_precision")]
    #[allow(clippy::unnecessary_wraps)]
    fn wide_integer(digits: &str) -> Option<Self> {
        Some(Self(Repr::Text(digits.into())))
    }

    #[cfg(not(feature = "arbitrary_precision"))]
    fn wide_integer(_digits: &str) -> Option<Self> {
        None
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
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => !is_integer_text(text) && self.as_f64().is_some(),
            Repr::I64(_) | Repr::U64(_) => false,
        }
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.0 {
            Repr::I64(value) => Some(value),
            Repr::U64(value) => i64::try_from(value).ok(),
            Repr::F64(_) => None,
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(_) => None,
        }
    }

    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        match &self.0 {
            Repr::I64(value) => Some(i128::from(*value)),
            Repr::U64(value) => Some(i128::from(*value)),
            Repr::F64(_) => None,
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => integer_text(text)?.parse().ok(),
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self.0 {
            Repr::I64(value) => u64::try_from(value).ok(),
            Repr::U64(value) => Some(value),
            Repr::F64(_) => None,
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(_) => None,
        }
    }

    /// The number as a `u128`, when it is a nonnegative integer.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match &self.0 {
            Repr::I64(value) => u128::try_from(*value).ok(),
            Repr::U64(value) => Some(u128::from(*value)),
            Repr::F64(_) => None,
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => integer_text(text)?.parse().ok(),
        }
    }

    /// The number as an `f64`. With `arbitrary_precision`, a number kept as
    /// text is converted with correct rounding, and one too large for `f64`
    /// (`1e400`) gives `None`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_f64(&self) -> Option<f64> {
        match &self.0 {
            Repr::I64(value) => Some(*value as f64),
            Repr::U64(value) => Some(*value as f64),
            Repr::F64(value) => Some(*value),
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => text_f64(text),
        }
    }

    /// The number's JSON text: borrowed when it is kept as text, formatted
    /// otherwise (as [`fmt::Display`] does).
    #[cfg(feature = "arbitrary_precision")]
    #[must_use]
    pub fn as_str(&self) -> Cow<'_, str> {
        match &self.0 {
            Repr::Text(text) => Cow::Borrowed(text),
            _ => Cow::Owned(self.to_string()),
        }
    }

    /// The text of a number kept as text.
    #[cfg(feature = "arbitrary_precision")]
    pub(crate) fn text(&self) -> Option<&str> {
        match &self.0 {
            Repr::Text(text) => Some(text),
            _ => None,
        }
    }
    /// Builds a number from a valid JSON number token, keeping its text
    /// unless it is an integer in the 64-bit range.
    #[cfg(feature = "arbitrary_precision")]
    pub(crate) fn from_valid_text(text: Cow<'_, str>) -> Self {
        if let Some(integer) = integer_text(&text) {
            if integer.starts_with('-') {
                if let Ok(value) = integer.parse::<i64>() {
                    return Self::from(value);
                }
            } else if let Ok(value) = integer.parse::<u64>() {
                return Self(Repr::U64(value));
            }
        }
        Self(Repr::Text(text.into_owned().into_boxed_str()))
    }

    /// Like [`Self::from_valid_text`], after checking that `text` is one JSON
    /// number token.
    #[cfg(feature = "arbitrary_precision")]
    pub(crate) fn from_text(text: Cow<'_, str>) -> Option<Self> {
        is_number_token(text.as_bytes()).then(|| Self::from_valid_text(text))
    }

    /// Visits the number as `serde_json`'s `Number` deserializer does: an
    /// integer in range natively, a float as `f64`. With
    /// `arbitrary_precision`, a number kept as text is visited as `u128` or
    /// `i128` when it is an integer that fits one, as `f64` when its text is
    /// exactly how that `f64` is written (so nothing is lost), and through the
    /// private token map otherwise.
    pub(crate) fn visit<'de, V: serde::de::Visitor<'de>>(
        self,
        visitor: V,
    ) -> crate::Result<V::Value> {
        match self.0 {
            Repr::U64(value) => visitor.visit_u64(value),
            Repr::I64(value) => visitor.visit_i64(value),
            Repr::F64(value) => visitor.visit_f64(value),
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => visit_text(text, visitor),
        }
    }
}

#[cfg(feature = "arbitrary_precision")]
fn visit_text<'de, V: serde::de::Visitor<'de>>(
    text: Box<str>,
    visitor: V,
) -> crate::Result<V::Value> {
    if is_integer_text(&text) {
        if let Ok(value) = text.parse::<u128>() {
            return visitor.visit_u128(value);
        }
        if let Ok(value) = text.parse::<i128>() {
            return visitor.visit_i128(value);
        }
    } else if let Some(value) = text_f64(&text) {
        // Only the spelling the serializer writes back, so a `Value` built
        // from the visit is equal to this one and prints the same text.
        if *zmij::Buffer::new().format_finite(value) == *text {
            return visitor.visit_f64(value);
        }
    }
    visitor.visit_map(NumberTokenMap::new(Cow::Owned(text.into_string())))
}

/// `text` without a fraction, an exponent, or the `-0` that the parser
/// reads as a float.
#[cfg(feature = "arbitrary_precision")]
fn integer_text(text: &str) -> Option<&str> {
    is_integer_text(text).then_some(text)
}

#[cfg(feature = "arbitrary_precision")]
fn is_integer_text(text: &str) -> bool {
    text != "-0" && !text.bytes().any(|byte| matches!(byte, b'.' | b'e' | b'E'))
}

/// A valid number token as a finite `f64`, or `None` when it is too large.
#[cfg(feature = "arbitrary_precision")]
pub(crate) fn text_f64(text: &str) -> Option<f64> {
    crate::float::parse_f64(text.as_bytes())
        .filter(|&(value, consumed)| consumed == text.len() && value.is_finite())
        .map(|(value, _)| value)
}

/// Whether `bytes` is exactly one JSON number token.
#[cfg(feature = "arbitrary_precision")]
pub(crate) fn is_number_token(bytes: &[u8]) -> bool {
    crate::de::compact_number_end(bytes, 0) == Some(bytes.len())
}

#[cfg(feature = "arbitrary_precision")]
pub(crate) fn invalid_number() -> Error {
    Error::message("invalid JSON number")
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::I64(left), Repr::I64(right)) => left == right,
            (Repr::U64(left), Repr::U64(right)) => left == right,
            (Repr::F64(left), Repr::F64(right)) => left == right,
            #[cfg(feature = "arbitrary_precision")]
            (Repr::Text(left), Repr::Text(right)) => left == right,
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
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => formatter.write_str(text),
        }
    }
}

/// Parses exactly one JSON number, with no surrounding whitespace.
///
/// The number is classified as the parser classifies it for [`crate::Value`]:
/// `-0` and any number with a fraction or exponent is a float, and an integer
/// outside the `i64`/`u64` range is a `Data` error. With the
/// `arbitrary_precision` feature those are kept as text instead, so every
/// JSON number is accepted.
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
            #[cfg(feature = "arbitrary_precision")]
            Repr::Text(text) => serialize_text(text, serializer),
        }
    }
}

/// Serializes a number token as `serde_json`'s arbitrary-precision struct,
/// which JSON serializers write verbatim.
#[cfg(feature = "arbitrary_precision")]
pub(crate) fn serialize_text<S: serde::Serializer>(
    text: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeStruct;

    let mut number = serializer.serialize_struct(NUMBER_TOKEN, 1)?;
    number.serialize_field(NUMBER_TOKEN, text)?;
    number.end()
}

/// The visitor behind `Number`'s `Deserialize`; the text parser also uses it
/// for [`Number::from_str`].
pub(crate) struct NumberVisitor;

// `'de` is named for `visit_map`, which exists only with arbitrary_precision.
#[cfg_attr(
    not(feature = "arbitrary_precision"),
    allow(clippy::elidable_lifetime_names)
)]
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
        Number::from_i128(value).ok_or_else(|| E::custom("integer is out of range"))
    }

    fn visit_u128<E: serde::de::Error>(self, value: u128) -> Result<Self::Value, E> {
        Number::from_u128(value).ok_or_else(|| E::custom("integer is out of range"))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Number::from_f64(value).ok_or_else(|| E::custom("non-finite JSON number"))
    }

    #[cfg(feature = "arbitrary_precision")]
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
#[cfg(feature = "arbitrary_precision")]
pub(crate) fn finish_token_map<'de, A: MapAccess<'de>>(mut map: A) -> Result<(), A::Error> {
    if map.next_key::<serde::de::IgnoredAny>()?.is_some() {
        return Err(serde::de::Error::custom("invalid JSON number"));
    }
    Ok(())
}

/// Reads a map key and tells whether it is the number token.
#[cfg(feature = "arbitrary_precision")]
struct NumberKey;

#[cfg(feature = "arbitrary_precision")]
impl<'de> DeserializeSeed<'de> for NumberKey {
    type Value = bool;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<bool, D::Error> {
        deserializer.deserialize_str(self)
    }
}

#[cfg(feature = "arbitrary_precision")]
impl serde::de::Visitor<'_> for NumberKey {
    type Value = bool;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the number marker")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<bool, E> {
        Ok(value == NUMBER_TOKEN)
    }
}

/// The first key of a map given to the `Value` visitor: the number token, or
/// an ordinary key.
#[cfg(feature = "arbitrary_precision")]
pub(crate) enum KeyClass {
    Number,
    Map(String),
}

#[cfg(feature = "arbitrary_precision")]
pub(crate) struct KeyClassifier;

#[cfg(feature = "arbitrary_precision")]
impl<'de> DeserializeSeed<'de> for KeyClassifier {
    type Value = KeyClass;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<KeyClass, D::Error> {
        deserializer.deserialize_str(self)
    }
}

#[cfg(feature = "arbitrary_precision")]
impl serde::de::Visitor<'_> for KeyClassifier {
    type Value = KeyClass;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string key")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<KeyClass, E> {
        Ok(if value == NUMBER_TOKEN {
            KeyClass::Number
        } else {
            KeyClass::Map(value.to_owned())
        })
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<KeyClass, E> {
        Ok(if value == NUMBER_TOKEN {
            KeyClass::Number
        } else {
            KeyClass::Map(value)
        })
    }
}

/// Reads the token map's value: the number's text, which is validated.
#[cfg(feature = "arbitrary_precision")]
pub(crate) struct NumberTextSeed;

#[cfg(feature = "arbitrary_precision")]
impl<'de> DeserializeSeed<'de> for NumberTextSeed {
    type Value = Number;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Number, D::Error> {
        deserializer.deserialize_str(self)
    }
}

#[cfg(feature = "arbitrary_precision")]
impl serde::de::Visitor<'_> for NumberTextSeed {
    type Value = Number;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a JSON number as a string")
    }

    fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Number, E> {
        Number::from_text(Cow::Borrowed(value)).ok_or_else(|| E::custom("invalid JSON number"))
    }

    fn visit_string<E: serde::de::Error>(self, value: String) -> Result<Number, E> {
        Number::from_text(Cow::Owned(value)).ok_or_else(|| E::custom("invalid JSON number"))
    }
}

/// A one-entry map `{NUMBER_TOKEN: text}`, how a number kept as text is
/// handed to a visitor (as `serde_json` does with `arbitrary_precision`).
#[cfg(feature = "arbitrary_precision")]
pub(crate) struct NumberTokenMap<'de> {
    text: Option<Cow<'de, str>>,
    key_emitted: bool,
}

#[cfg(feature = "arbitrary_precision")]
impl<'de> NumberTokenMap<'de> {
    pub(crate) const fn new(text: Cow<'de, str>) -> Self {
        Self {
            text: Some(text),
            key_emitted: false,
        }
    }
}

#[cfg(feature = "arbitrary_precision")]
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
