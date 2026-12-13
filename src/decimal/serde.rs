//! Serde support for [`Decimal`]: how it is read and written, and the opt-in
//! `with` modules [`number`] and [`lenient`].
//!
//! # Writing
//!
//! A `Decimal` is written as a **JSON string with its scale kept**
//! (`"19.90"`) by every serializer: this crate's, `serde_json`, TOML, CBOR and
//! the rest. A string cannot lose digits in a JavaScript client, and the same
//! struct has one wire format whatever serializes it. [`number`] writes a bare
//! JSON number instead (`19.90`) through this crate's serializers, and a string
//! through any other.
//!
//! # Reading
//!
//! Reading is **strict**: a `Decimal` never comes from an `f64`.
//!
//! | The value arrives as | Result |
//! |---|---|
//! | the number token of this crate's text deserializer (`19.90`, `1.5e-2`) | exact, digits and scale as written |
//! | `serde_json`'s `arbitrary_precision` token, or this crate's under `arbitrary_precision` | exact |
//! | an integer (`i64`, `u64`, `i128`, `u128`) | exact, at scale 0 |
//! | a string in plain notation (`"19.90"`) | exact |
//! | a binary float (`f64`) | an error ([`DecimalErrorKind::InexactFloat`]); [`lenient`] accepts it through a 15-digit guard below 2^53 |
//!
//! Where a value is first buffered by serde (`#[serde(flatten)]`,
//! `#[serde(tag = "...")]`, `#[serde(untagged)]`), by [`from_value`](crate::from_value),
//! by `serde_json` without its `arbitrary_precision`, or by a float-only
//! format, a fractional JSON number has already become an `f64` by the time
//! the `Decimal` sees it. That is an error here, never a silently changed
//! amount; send such amounts as strings. The README has the full table.
//!
//! A number that `serde_json` with `arbitrary_precision` keeps as text arrives
//! as a one-entry object, `{"$serde_json::private::Number":"19.90"}`, and a
//! `Decimal` reads it as the number it holds. serde's buffer cannot tell that
//! object from the same object written in a JSON document, so where a field is
//! read from a buffer (`flatten`, `tag`, `untagged`, `from_value` into such a
//! target) a document that spells an amount that way is read as that amount:
//! exact, the digits it spells, never a different one. Where this crate reads
//! the field directly it is an error ("expected a decimal number"), as is any
//! other object, so the same document can be accepted on one path and refused
//! on another. Do not use that object shape as a way to write an amount.
//!
//! A string is read as plain notation only (`"19.90"`, `"-0.5"`): an exponent
//! in a string (`"1e5"`) is a syntax error, so a string is never a way around
//! the number grammar. A bare number may carry an exponent.
//!
//! # Object keys
//!
//! A `Decimal` map key is its string form, read in plain notation. Keys that
//! are equal by value but spelled differently (`"1.5"`, `"1.50"`) collide in a
//! `HashMap<Decimal, _>` or `BTreeMap<Decimal, _>`: the last one read wins and
//! the others are dropped without an error. Use `String` keys when the text of
//! the key matters.

use core::fmt;

use ::serde::de::{self, DeserializeSeed, MapAccess, Visitor};
use ::serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{Decimal, DecimalError, DecimalErrorKind};
use crate::number::NUMBER_TOKEN;

/// The name a `Decimal` hands to `serialize_newtype_struct` and
/// `deserialize_newtype_struct`. Private, like `RawJson`'s: this crate's
/// deserializers answer it with the exact number token, and `ValueSerializer`
/// with the right `Value`.
pub(crate) const DECIMAL_TOKEN: &str = "$blazingly_json::private::Decimal";

/// The name [`number::serialize`] hands to `serialize_newtype_struct`: this
/// crate's text serializer writes the text as a bare JSON number, every other
/// serializer sees a newtype around a string.
pub(crate) const DECIMAL_NUMBER_TOKEN: &str = "$blazingly_json::private::DecimalNumber";

/// The most significant digits an `f64` is trusted to carry (`DBL_DIG`).
const F64_TRUSTED_DIGITS: u32 = 15;

impl From<DecimalError> for crate::Error {
    /// A `Data` category error carrying the message of `error`.
    fn from(error: DecimalError) -> Self {
        Self::message(error.message())
    }
}

/// A string in plain notation: the JSON number grammar without an exponent.
pub(crate) fn parse_plain(text: &str) -> Result<Decimal, DecimalError> {
    // The common shape has no exponent by construction.
    if let Some(value) = Decimal::from_plain(text.as_bytes()) {
        return Ok(value);
    }
    if text.bytes().any(|byte| matches!(byte, b'e' | b'E')) {
        return Err(DecimalError::new(DecimalErrorKind::Syntax));
    }
    Decimal::from_json_number(text.as_bytes())
}

/// The significant digits of the shortest text of `value`: its mantissa
/// without trailing zeros.
fn significant_digits(value: Decimal) -> u32 {
    let mut magnitude = value.mag();
    if magnitude == 0 {
        return 1;
    }
    while magnitude % 10 == 0 {
        magnitude /= 10;
    }
    magnitude.ilog10() + 1
}

/// The first `f64` that is not exact for every integer: from 2^53 on, a double
/// stands for a run of integers, so one that arrives as a float may have been
/// any of them (a reader without exact numbers turns `10000000000000000000001`
/// into `1e22`, which prints with one digit).
const F64_EXACT_INTEGERS: f64 = 9_007_199_254_740_992.0;

/// A `Decimal` from an `f64` that carries at most 15 significant digits and is
/// below 2^53 in magnitude.
///
/// With at most 15 digits the shortest text of the double is the number that
/// was written, so the value is exact (the scale is not recoverable: `19.90`
/// is `19.9`). With 16 or 17 the double cannot tell which number was written
/// and the result is [`DecimalErrorKind::InexactFloat`]; so is any double of
/// 2^53 (about 9.007e15) or more, whatever it prints as, since a big integer
/// that was turned into a float lands there. A fraction written with 16 or more
/// digits whose double happens to print with 15 or fewer (such as
/// `0.1000000000000000000001`) cannot be detected: that is why this guard is
/// only used where the caller asks for it.
pub(crate) fn from_f64_guarded(value: f64) -> Result<Decimal, DecimalError> {
    // Not `value.abs()`: `f64::abs` is in `core` only from Rust 1.85, and the MSRV
    // is 1.78 without `std`. NaN is false either way.
    if value >= F64_EXACT_INTEGERS || value <= -F64_EXACT_INTEGERS {
        return Err(DecimalError::new(DecimalErrorKind::InexactFloat));
    }
    let decimal =
        Decimal::from_f64_lossy(value).ok_or(DecimalError::new(DecimalErrorKind::OutOfRange))?;
    if significant_digits(decimal) > F64_TRUSTED_DIGITS {
        return Err(DecimalError::new(DecimalErrorKind::InexactFloat));
    }
    Ok(decimal)
}

impl Serialize for Decimal {
    /// A JSON string in plain notation with the scale kept (`"19.90"`), in every
    /// serializer. [`number`] writes a bare number instead.
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(DECIMAL_TOKEN, self.to_text().as_str())
    }
}

impl<'de> Deserialize<'de> for Decimal {
    /// Strict: exact from a number token, an integer or a string in plain
    /// notation; an error from an `f64`. See the [module](self) documentation.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_newtype_struct(DECIMAL_TOKEN, DecimalVisitor { lenient: false })
    }
}

/// Reads and writes a [`Decimal`] as a bare JSON number.
///
/// For `#[serde(with = "blazingly_json::decimal::serde::number")]`, and
/// `...::number::option` for an `Option<Decimal>` field. Reading is the
/// default strict read.
///
/// This crate's serializers write the number exactly as the value prints
/// (`19.90`). Any other serializer (`serde_json`, TOML, ...) has no way to
/// write an exact bare number and writes the string `"19.90"`, as the default
/// does. A bare number loses digits in a JavaScript client past 15 to 17
/// digits, so prefer the string unless the receiver needs a number.
///
/// ```
/// use blazingly_json::Decimal;
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Price {
///     #[serde(with = "blazingly_json::decimal::serde::number")]
///     amount: Decimal,
/// }
///
/// let price: Price = blazingly_json::from_str(r#"{"amount":19.90}"#)?;
/// assert_eq!(blazingly_json::to_string(&price)?, r#"{"amount":19.90}"#);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod number {
    use super::{Decimal, DECIMAL_NUMBER_TOKEN};
    use ::serde::{Deserialize, Deserializer, Serializer};

    /// Writes `value` as a bare JSON number in this crate's serializers and as
    /// a string in every other.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_newtype_struct(DECIMAL_NUMBER_TOKEN, value.to_text().as_str())
    }

    /// Reads a `Decimal` as [`Decimal::deserialize`] does (strict).
    ///
    /// # Errors
    ///
    /// Returns an error for a value that is not an exact decimal.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
        Decimal::deserialize(deserializer)
    }

    /// The same for an `Option<Decimal>` field (`null` is `None`).
    pub mod option {
        use super::{Decimal, DECIMAL_NUMBER_TOKEN};
        use ::serde::{Deserialize, Deserializer, Serializer};

        /// Writes `None` as `null` and `Some` as [`number::serialize`](super::serialize) does.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<S: Serializer>(
            value: &Option<Decimal>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match value {
                Some(value) => serializer.serialize_some(&Number(value.to_text().as_str())),
                None => serializer.serialize_none(),
            }
        }

        /// Reads `null` as `None` and anything else as a strict `Decimal`.
        ///
        /// # Errors
        ///
        /// Returns an error for a value that is not an exact decimal.
        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Decimal>, D::Error> {
            Option::<Decimal>::deserialize(deserializer)
        }

        /// A text that serializes as the bare-number newtype.
        struct Number<'a>(&'a str);

        impl ::serde::Serialize for Number<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_newtype_struct(DECIMAL_NUMBER_TOKEN, self.0)
            }
        }
    }
}

/// Reads a [`Decimal`] from an `f64` too, through a 15-digit guard, and writes
/// it as the default does (a string).
///
/// For `#[serde(with = "blazingly_json::decimal::serde::lenient")]`, and
/// `...::lenient::option` for an `Option<Decimal>` field.
///
/// A binary float arrives wherever a fractional JSON number was buffered by
/// serde (`flatten`, `tag`, `untagged`), by [`from_value`](crate::from_value),
/// by `serde_json` without `arbitrary_precision`, or from a float-only format.
/// This module accepts it when its shortest text has at most 15 significant
/// digits, which is exact for any number written with at most 15 digits
/// (`19.9`), but gives the scale `19.9` for what was written `19.90`.
/// More digits are an error, and so is any `f64` of 2^53 (about 9.007e15) or
/// more: a big integer that a reader turned into a float (`serde_json` without
/// `arbitrary_precision` does that above `u64`) would otherwise pass as
/// `1e22`. **It cannot see** a fraction written with 16 or more digits whose
/// double prints in 15 or fewer: `0.1000000000000000000001` becomes `0.1`
/// without an error. Only use it where the data cannot have that many digits.
///
/// To write a bare number as well, combine the two with
/// `serialize_with = "blazingly_json::decimal::serde::number::serialize"` and
/// `deserialize_with = "blazingly_json::decimal::serde::lenient::deserialize"`.
///
/// ```
/// use blazingly_json::Decimal;
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Price {
///     #[serde(with = "blazingly_json::decimal::serde::lenient")]
///     amount: Decimal,
/// }
///
/// // From a `Value`, a fractional number is an f64: the default read refuses it.
/// let value: blazingly_json::Value = blazingly_json::from_str(r#"{"amount":19.9}"#)?;
/// let price: Price = blazingly_json::from_value(value)?;
/// assert_eq!(price.amount.to_string(), "19.9");
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod lenient {
    use super::{Decimal, DecimalVisitor, DECIMAL_TOKEN};
    use ::serde::{Deserializer, Serialize, Serializer};

    /// Writes `value` as [`Decimal::serialize`] does (a string).
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
        value.serialize(serializer)
    }

    /// Reads a `Decimal`, accepting an `f64` of at most 15 significant digits
    /// and below 2^53.
    ///
    /// # Errors
    ///
    /// Returns an error for a value that is not a decimal, or an `f64` with
    /// more than 15 significant digits or of 2^53 or more.
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Decimal, D::Error> {
        deserializer.deserialize_newtype_struct(DECIMAL_TOKEN, DecimalVisitor { lenient: true })
    }

    /// The same for an `Option<Decimal>` field (`null` is `None`).
    pub mod option {
        use super::{Decimal, DecimalVisitor, DECIMAL_TOKEN};
        use ::serde::de::Visitor;
        use ::serde::{Deserializer, Serialize, Serializer};
        use core::fmt;

        /// Writes `None` as `null` and `Some` as a string.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<S: Serializer>(
            value: &Option<Decimal>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            value.serialize(serializer)
        }

        /// Reads `null` as `None` and anything else as [`super::deserialize`] does.
        ///
        /// # Errors
        ///
        /// Returns an error for a value that is not a decimal.
        pub fn deserialize<'de, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Decimal>, D::Error> {
            deserializer.deserialize_option(OptionVisitor)
        }

        struct OptionVisitor;

        impl<'de> Visitor<'de> for OptionVisitor {
            type Value = Option<Decimal>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a decimal number or null")
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                deserializer
                    .deserialize_newtype_struct(DECIMAL_TOKEN, DecimalVisitor { lenient: true })
                    .map(Some)
            }
        }
    }
}

/// What every `Decimal` read goes through. `lenient` accepts an `f64`.
#[derive(Clone, Copy)]
pub(crate) struct DecimalVisitor {
    lenient: bool,
}

fn custom<E: de::Error>(error: DecimalError) -> E {
    E::custom(error.message())
}

impl<'de> Visitor<'de> for DecimalVisitor {
    type Value = Decimal;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a decimal number or a string holding one")
    }

    /// A foreign format: a self-describing, human-readable one carries numbers
    /// and strings; a compact one got the string this crate's `Serialize`
    /// writes.
    fn visit_newtype_struct<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<Decimal, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_any(self)
        } else {
            deserializer.deserialize_str(self)
        }
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Decimal, E> {
        Ok(Decimal::from(value))
    }

    fn visit_i128<E: de::Error>(self, value: i128) -> Result<Decimal, E> {
        Decimal::try_from(value).map_err(custom)
    }

    fn visit_u128<E: de::Error>(self, value: u128) -> Result<Decimal, E> {
        Decimal::try_from(value).map_err(custom)
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Decimal, E> {
        if self.lenient {
            from_f64_guarded(value).map_err(custom)
        } else {
            Err(custom(DecimalError::new(DecimalErrorKind::InexactFloat)))
        }
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Decimal, E> {
        parse_plain(value).map_err(custom)
    }

    /// The number token, as this crate's and `serde_json`'s
    /// `arbitrary_precision` deserializers hand over a number kept as text.
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Decimal, A::Error> {
        if map.next_key_seed(TokenKey)?.is_none() {
            return Err(de::Error::custom("expected a decimal number"));
        }
        let value = map.next_value_seed(TokenText)?;
        crate::number::finish_token_map(map)?;
        Ok(value)
    }
}

/// The token map's key: `NUMBER_TOKEN`, nothing else.
struct TokenKey;

impl<'de> DeserializeSeed<'de> for TokenKey {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for TokenKey {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("the number token")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        // This crate hands over its own constant, so the pointer test usually
        // settles it without comparing the text.
        if core::ptr::eq(value, NUMBER_TOKEN) || value == NUMBER_TOKEN {
            Ok(())
        } else {
            Err(E::custom("expected a decimal number"))
        }
    }
}

/// The token map's value: the number's text, in the full number grammar
/// (an exponent is allowed in a number).
struct TokenText;

impl<'de> DeserializeSeed<'de> for TokenText {
    type Value = Decimal;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Decimal, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for TokenText {
    type Value = Decimal;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a number as a string")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Decimal, E> {
        Decimal::from_json_number(value.as_bytes()).map_err(custom)
    }

    /// A number that this crate's deserializer has read already, packed into a
    /// `u128` that carries a private tag. Any other `u128` is what it always
    /// was here: the wrong type (named without its digits, which would link
    /// 128-bit formatting into every firmware that reads a `Decimal`).
    fn visit_u128<E: de::Error>(self, value: u128) -> Result<Decimal, E> {
        Decimal::from_packed(value)
            .ok_or_else(|| E::invalid_type(de::Unexpected::Other("128-bit integer"), &self))
    }
}
