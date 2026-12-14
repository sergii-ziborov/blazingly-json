//! [`ComplexPart`]: the part types a [`Complex`](super::Complex) can be read,
//! written and parsed with, and how each one is.

use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{self, DeserializeSeed, Deserializer, MapAccess, Unexpected, Visitor};
use ::serde::ser::{Serialize, Serializer};

use super::text::{Magnitude, ParseComplexErrorKind};
use crate::number::NUMBER_TOKEN;
use crate::{Decimal, DocValue, Value};

/// The name a `Complex<f32>` part hands to `deserialize_newtype_struct`:
/// `Decimal`'s. This crate's deserializers answer it with the number as it
/// was written (its digits, packed, or its text) or with the string, never
/// with an `f64`, so the part is rounded once, straight to `f32`; every other
/// deserializer sees a plain newtype. Sharing the name keeps the
/// deserializers' newtype dispatch, which every newtype struct of every
/// program goes through, exactly as it was. (An `f64` part is read through
/// `deserialize_any`, rounded once all the same. Inside `[re, im]` read by
/// this crate's text deserializer, both requests are answered by its float
/// fast path; see `serde::ANY_TOKEN`.) A static, so that the deserializer
/// can tell it by its address.
pub(crate) const F32_PART_TOKEN: &str = crate::decimal::DECIMAL_TOKEN;

mod sealed {
    pub trait Sealed {}
}

/// How a part is read: the strictness of the `with` module in use, as a type,
/// so that a program that reads strictly does not carry the lenient code.
#[doc(hidden)]
pub trait ReadMode: sealed::Sealed {
    /// `lenient`: words in any case, text, bare numbers, aliases.
    const LENIENT: bool;
    /// `finite`: no NaN or infinity.
    const FINITE: bool;
    /// Whether a float `Complex` names itself to the deserializer (see
    /// `serde::ANY_TOKEN`): every mode but `lenient` and `object`, which read
    /// every shape through every deserializer.
    const NAMED: bool;
}

/// The [`ReadMode`] with the given flags.
#[doc(hidden)]
#[derive(Clone, Copy, Debug)]
pub struct Mode<const LENIENT: bool, const FINITE: bool, const NAMED: bool>;

impl<const LENIENT: bool, const FINITE: bool, const NAMED: bool> sealed::Sealed
    for Mode<LENIENT, FINITE, NAMED>
{
}

impl<const LENIENT: bool, const FINITE: bool, const NAMED: bool> ReadMode
    for Mode<LENIENT, FINITE, NAMED>
{
    const LENIENT: bool = LENIENT;
    const FINITE: bool = FINITE;
    const NAMED: bool = NAMED;
}

/// The default.
pub(crate) type Strict = Mode<false, false, true>;
/// `with = "...::lenient"`.
pub(crate) type Lenient = Mode<true, false, false>;
/// `with = "...::finite"`.
pub(crate) type Finite = Mode<false, true, true>;
/// `with = "...::object"`: strict, and every shape through every deserializer.
pub(crate) type Shapes = Mode<false, false, false>;

/// How a part is written.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WriteMode {
    /// `finite`: a NaN or infinite part is an error.
    pub(crate) finite: bool,
}

/// A type that can be a part of a [`Complex`](super::Complex) that is read,
/// written, parsed or printed: `f32`, `f64`, `i8` to `i128`, `u8` to `u128`
/// and [`Decimal`].
///
/// Sealed: the crate relies on knowing every part type (a float part reads
/// and writes the NaN and infinity words, a `Decimal` part is exact). The
/// methods are hidden support, not an API.
pub trait ComplexPart: Copy + PartialEq + fmt::Debug + sealed::Sealed {
    /// Zero.
    #[doc(hidden)]
    const ZERO: Self;
    /// One.
    #[doc(hidden)]
    const ONE: Self;
    /// `f32` or `f64`: read through this crate's float fast path.
    #[doc(hidden)]
    const FLOAT: bool;

    /// Whether the value is finite (always for integers and `Decimal`).
    #[doc(hidden)]
    fn is_finite_part(self) -> bool;

    /// Reads one part.
    #[doc(hidden)]
    fn deserialize_part<'de, M: ReadMode, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error>;

    /// Writes one part.
    #[doc(hidden)]
    fn serialize_part<S: Serializer>(
        self,
        serializer: S,
        mode: WriteMode,
    ) -> Result<S::Ok, S::Error>;

    /// The value of a magnitude in the text grammar, with its sign.
    #[doc(hidden)]
    fn from_magnitude(
        negative: bool,
        magnitude: Magnitude<'_>,
    ) -> Result<Self, ParseComplexErrorKind>;

    /// Writes `+|self|` or `-|self|` for the imaginary part of `Display`.
    #[doc(hidden)]
    fn fmt_imaginary(self, f: &mut fmt::Formatter<'_>) -> fmt::Result;

    /// The part held by a [`Value`], read as strictly as the default.
    #[doc(hidden)]
    fn from_value_part(value: &Value) -> Option<Self>;

    /// The part held by a [`DocValue`], read as strictly as the default.
    #[doc(hidden)]
    fn from_doc_part(value: &DocValue<'_>) -> Option<Self>;
}

/// The magnitude written with the formatter's precision, if any.
fn write_magnitude<T: fmt::Display>(f: &mut fmt::Formatter<'_>, magnitude: T) -> fmt::Result {
    match f.precision() {
        Some(precision) => write!(f, "{magnitude:.precision$}"),
        None => write!(f, "{magnitude}"),
    }
}

// ---------------------------------------------------------------- floats

/// What the float parts share.
pub(crate) trait FloatPart: ComplexPart {
    const NAN: Self;
    const INFINITY: Self;
    const NEG_INFINITY: Self;
    const IS_F32: bool;
    fn from_f64_part(value: f64) -> Self;
    fn from_f32_part(value: f32) -> Self;
    #[allow(clippy::wrong_self_convention)]
    fn from_u64_part(value: u64) -> Self;
    fn from_i64_part(value: i64) -> Self;
    fn from_u128_part(value: u128) -> Self;
    fn from_i128_part(value: i128) -> Self;

    /// Parses a JSON number token, rounding once.
    fn parse_token(text: &[u8]) -> Option<Self>;
    /// `±mantissa × 10^exp10` with every digit in `mantissa`, or `None`
    /// when the fast paths cannot tell.
    fn from_parts(negative: bool, mantissa: u64, exp10: i64) -> Option<Self>;
    fn negate(self) -> Self;
}

macro_rules! float_part {
    ($t:ty, $parse:path, $parts:path, $f32:literal) => {
        impl sealed::Sealed for $t {}

        impl FloatPart for $t {
            const NAN: Self = <$t>::NAN;
            const INFINITY: Self = <$t>::INFINITY;
            const NEG_INFINITY: Self = <$t>::NEG_INFINITY;
            const IS_F32: bool = $f32;
            #[inline]
            #[allow(clippy::cast_possible_truncation, trivial_numeric_casts)]
            fn from_f64_part(value: f64) -> Self {
                value as $t
            }
            #[inline]
            #[allow(trivial_numeric_casts)]
            fn from_f32_part(value: f32) -> Self {
                value as $t
            }
            #[inline]
            #[allow(clippy::cast_precision_loss)]
            fn from_u64_part(value: u64) -> Self {
                value as $t
            }
            #[inline]
            #[allow(clippy::cast_precision_loss)]
            fn from_i64_part(value: i64) -> Self {
                value as $t
            }
            #[inline]
            #[allow(clippy::cast_precision_loss)]
            fn from_u128_part(value: u128) -> Self {
                value as $t
            }
            #[inline]
            #[allow(clippy::cast_precision_loss)]
            fn from_i128_part(value: i128) -> Self {
                value as $t
            }

            #[inline]
            fn parse_token(text: &[u8]) -> Option<Self> {
                match $parse(text) {
                    Some((value, consumed)) if consumed == text.len() => Some(value),
                    _ => None,
                }
            }
            #[inline]
            fn from_parts(negative: bool, mantissa: u64, exp10: i64) -> Option<Self> {
                $parts(negative, mantissa, exp10)
            }
            #[inline]
            fn negate(self) -> Self {
                -self
            }
        }

        impl ComplexPart for $t {
            const ZERO: Self = 0.0;
            const ONE: Self = 1.0;
            const FLOAT: bool = true;

            #[inline]
            fn is_finite_part(self) -> bool {
                self.is_finite()
            }

            #[inline]
            fn deserialize_part<'de, M: ReadMode, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                let visitor = FloatVisitor::<$t, M>(PhantomData);
                if $f32 {
                    deserializer.deserialize_newtype_struct(F32_PART_TOKEN, visitor)
                } else if deserializer.is_human_readable() {
                    deserializer.deserialize_any(visitor)
                } else {
                    deserializer.deserialize_f64(visitor)
                }
            }

            #[inline]
            fn serialize_part<S: Serializer>(
                self,
                serializer: S,
                mode: WriteMode,
            ) -> Result<S::Ok, S::Error> {
                if self.is_finite() || !serializer.is_human_readable() && !mode.finite {
                    return float_serialize(self, serializer);
                }
                if mode.finite {
                    return Err(::serde::ser::Error::custom(NOT_FINITE));
                }
                serializer.serialize_str(zarr_word(self.is_nan(), self.is_sign_negative()))
            }

            fn from_magnitude(
                negative: bool,
                magnitude: Magnitude<'_>,
            ) -> Result<Self, ParseComplexErrorKind> {
                let value = match magnitude {
                    Magnitude::Number(text) => {
                        let value = <$t as FloatPart>::parse_token(text.as_bytes())
                            .ok_or(ParseComplexErrorKind::Syntax)?;
                        if !value.is_finite() {
                            return Err(ParseComplexErrorKind::OutOfRange);
                        }
                        value
                    }
                    Magnitude::Nan => <$t>::NAN,
                    Magnitude::Infinity => <$t>::INFINITY,
                    Magnitude::One => 1.0,
                };
                Ok(if negative { -value } else { value })
            }

            fn fmt_imaginary(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                if self.is_sign_negative() {
                    f.write_str("-")?;
                    write_magnitude(f, -self)
                } else {
                    f.write_str("+")?;
                    write_magnitude(f, self)
                }
            }

            fn from_value_part(value: &Value) -> Option<Self> {
                match value {
                    Value::Number(number) => {
                        let value = match number.text() {
                            Some(text) => <$t as FloatPart>::parse_token(text.as_bytes())?,
                            None => <$t as FloatPart>::from_f64_part(number.as_f64()?),
                        };
                        value.is_finite().then_some(value)
                    }
                    Value::String(text) => zarr_value::<$t>(text),
                    _ => None,
                }
            }

            fn from_doc_part(value: &DocValue<'_>) -> Option<Self> {
                if let Some(text) = value.as_str() {
                    return zarr_value::<$t>(text);
                }
                let value = match value.number_text() {
                    Some(text) => <$t as FloatPart>::parse_token(text.as_bytes())?,
                    None => <$t as FloatPart>::from_f64_part(value.as_f64()?),
                };
                value.is_finite().then_some(value)
            }
        }
    };
}

float_part!(
    f64,
    crate::float::parse_f64,
    crate::float::f64_from_parts,
    false
);
float_part!(
    f32,
    crate::float::parse_f32,
    crate::float::f32_from_parts,
    true
);

/// The error for a NaN or infinite part where `finite` is in use.
pub(crate) const NOT_FINITE: &str = "a complex part is NaN or infinite";

/// The Zarr v3 word for a non-finite value.
pub(crate) fn zarr_word(nan: bool, negative: bool) -> &'static str {
    if nan {
        "NaN"
    } else if negative {
        "-Infinity"
    } else {
        "Infinity"
    }
}

/// The value of a Zarr v3 word, exactly as written.
fn zarr_value<F: FloatPart>(text: &str) -> Option<F> {
    match text {
        "NaN" => Some(F::NAN),
        "Infinity" => Some(F::INFINITY),
        "-Infinity" => Some(F::NEG_INFINITY),
        _ => None,
    }
}

trait FloatSerialize {
    fn serialize_float<S: Serializer>(self, serializer: S) -> Result<S::Ok, S::Error>;
}

impl FloatSerialize for f64 {
    #[inline]
    fn serialize_float<S: Serializer>(self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(self)
    }
}

impl FloatSerialize for f32 {
    #[inline]
    fn serialize_float<S: Serializer>(self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f32(self)
    }
}

#[inline]
fn float_serialize<F: FloatSerialize, S: Serializer>(
    value: F,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    value.serialize_float(serializer)
}

/// Reads a float part from any deserializer.
pub(crate) struct FloatVisitor<F, M>(PhantomData<(F, M)>);

impl<F, M> Clone for FloatVisitor<F, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<F, M> Copy for FloatVisitor<F, M> {}

impl<F: FloatPart, M: ReadMode> FloatVisitor<F, M> {
    #[inline]
    fn finite<E: de::Error>(value: F) -> Result<F, E> {
        if value.is_finite_part() {
            Ok(value)
        } else {
            Err(E::custom("number is out of range"))
        }
    }

    /// A word for a non-finite value: `NaN`, `Infinity`, `-Infinity` exactly
    /// (the Zarr v3 spelling), and with `lenient` also any case of `nan`,
    /// `inf`, `infinity` with an optional sign.
    fn word<E: de::Error>(self, text: &str) -> Result<F, E> {
        let value = zarr_value::<F>(text).or_else(|| {
            if M::LENIENT {
                lenient_word::<F>(text)
            } else {
                None
            }
        });
        match value {
            Some(value) if M::FINITE => {
                let _ = value;
                Err(E::custom(NOT_FINITE))
            }
            Some(value) => Ok(value),
            None if text.starts_with("0x") || text.starts_with("0X") => Err(E::custom(
                "a NaN payload in hex (\"0x...\") is not supported; write \"NaN\"",
            )),
            None => Err(E::invalid_value(Unexpected::Str(text), &self)),
        }
    }
}

/// `nan`, `inf`, `infinity` in any case, with an optional sign.
pub(crate) fn lenient_word<F: FloatPart>(text: &str) -> Option<F> {
    let (negative, rest) = match text.as_bytes().first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    let value = if rest.eq_ignore_ascii_case("nan") {
        F::NAN
    } else if rest.eq_ignore_ascii_case("inf") || rest.eq_ignore_ascii_case("infinity") {
        F::INFINITY
    } else {
        return None;
    };
    Some(if negative { value.negate() } else { value })
}

impl<'de, F: FloatPart, M: ReadMode> Visitor<'de> for FloatVisitor<F, M> {
    type Value = F;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if M::FINITE {
            formatter.write_str("a finite number")
        } else {
            formatter.write_str("a number, or \"NaN\", \"Infinity\" or \"-Infinity\"")
        }
    }

    fn visit_newtype_struct<D: Deserializer<'de>>(self, deserializer: D) -> Result<F, D::Error> {
        if deserializer.is_human_readable() {
            deserializer.deserialize_any(self)
        } else if F::IS_F32 {
            deserializer.deserialize_f32(self)
        } else {
            deserializer.deserialize_f64(self)
        }
    }

    #[inline]
    fn visit_f64<E: de::Error>(self, value: f64) -> Result<F, E> {
        if value.is_finite() {
            Self::finite(F::from_f64_part(value))
        } else if M::FINITE {
            Err(E::custom(NOT_FINITE))
        } else {
            Ok(F::from_f64_part(value))
        }
    }

    fn visit_f32<E: de::Error>(self, value: f32) -> Result<F, E> {
        if !value.is_finite() && M::FINITE {
            return Err(E::custom(NOT_FINITE));
        }
        Ok(F::from_f32_part(value))
    }

    #[inline]
    fn visit_i64<E: de::Error>(self, value: i64) -> Result<F, E> {
        Ok(F::from_i64_part(value))
    }

    #[inline]
    fn visit_u64<E: de::Error>(self, value: u64) -> Result<F, E> {
        Ok(F::from_u64_part(value))
    }

    fn visit_i128<E: de::Error>(self, value: i128) -> Result<F, E> {
        Self::finite(F::from_i128_part(value))
    }

    fn visit_u128<E: de::Error>(self, value: u128) -> Result<F, E> {
        Self::finite(F::from_u128_part(value))
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<F, E> {
        self.word(value)
    }

    /// A number kept as text (`arbitrary_precision`, or an integer outside
    /// the 64-bit range): rounded once, from the digits.
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<F, A::Error> {
        if map.next_key_seed(TokenKey)?.is_none() {
            return Err(de::Error::invalid_type(Unexpected::Map, &self));
        }
        let value = map.next_value_seed(TokenText::<F>(PhantomData))?;
        crate::number::finish_token_map(map)?;
        Self::finite(value)
    }
}

/// The token map's key: `NUMBER_TOKEN`, nothing else.
pub(crate) struct TokenKey;

impl<'de> DeserializeSeed<'de> for TokenKey {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for TokenKey {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a number")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        if core::ptr::eq(value, NUMBER_TOKEN) || value == NUMBER_TOKEN {
            Ok(())
        } else {
            Err(E::invalid_type(Unexpected::Map, &self))
        }
    }
}

/// The token map's value, rounded once to `F`.
struct TokenText<F>(PhantomData<F>);

impl<'de, F: FloatPart> DeserializeSeed<'de> for TokenText<F> {
    type Value = F;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<F, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<F: FloatPart> Visitor<'_> for TokenText<F> {
    type Value = F;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a number as a string")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<F, E> {
        F::parse_token(value.as_bytes()).ok_or_else(|| E::custom("invalid JSON number"))
    }

    /// A number this crate's deserializer has read already (for the shared
    /// `Decimal` name), packed into a `u128` that carries a private tag.
    fn visit_u128<E: de::Error>(self, value: u128) -> Result<F, E> {
        let (negative, mantissa, fraction) = crate::decimal::unpack_plain(value)
            .ok_or_else(|| E::invalid_type(Unexpected::Other("a 128-bit integer"), &self))?;
        F::from_parts(negative, mantissa, -i64::from(fraction))
            .or_else(|| from_plain_text(negative, mantissa, fraction))
            .ok_or_else(|| E::custom("invalid JSON number"))
    }
}

/// `±mantissa × 10^-fraction` through the full parser: the rare value the
/// fast paths cannot round with certainty.
#[cold]
pub(super) fn from_plain_text<F: FloatPart>(
    negative: bool,
    mantissa: u64,
    fraction: u32,
) -> Option<F> {
    let mut text = [0_u8; 32];
    let mut len = 0;
    let mut push = |bytes: &[u8]| {
        text[len..len + bytes.len()].copy_from_slice(bytes);
        len += bytes.len();
    };
    if negative {
        push(b"-");
    }
    push(itoa::Buffer::new().format(mantissa).as_bytes());
    if fraction != 0 {
        push(b"e-");
        push(itoa::Buffer::new().format(fraction).as_bytes());
    }
    F::parse_token(&text[..len])
}

// ---------------------------------------------------------------- integers

macro_rules! int_part {
    ($($t:ty),*) => {$(
        impl sealed::Sealed for $t {}

        impl ComplexPart for $t {
            const ZERO: Self = 0;
            const ONE: Self = 1;
            const FLOAT: bool = false;

            #[inline]
            fn is_finite_part(self) -> bool {
                true
            }

            #[inline]
            fn deserialize_part<'de, M: ReadMode, D: Deserializer<'de>>(
                deserializer: D,
            ) -> Result<Self, D::Error> {
                <$t as ::serde::Deserialize<'de>>::deserialize(deserializer)
            }

            #[inline]
            fn serialize_part<S: Serializer>(
                self,
                serializer: S,
                _mode: WriteMode,
            ) -> Result<S::Ok, S::Error> {
                self.serialize(serializer)
            }

            fn from_magnitude(
                negative: bool,
                magnitude: Magnitude<'_>,
            ) -> Result<Self, ParseComplexErrorKind> {
                let digits: u128 = match magnitude {
                    Magnitude::One => 1,
                    Magnitude::Nan | Magnitude::Infinity => {
                        return Err(ParseComplexErrorKind::NotFinite)
                    }
                    Magnitude::Number(text) => integer_digits(text)?,
                };
                let value = if negative {
                    if digits > (i128::MAX as u128) + 1 {
                        return Err(ParseComplexErrorKind::OutOfRange);
                    }
                    // Two's complement: -(2^127) is i128::MIN.
                    #[allow(clippy::cast_possible_wrap)]
                    let value = (digits as i128).wrapping_neg();
                    <$t>::try_from(value).map_err(|_| ParseComplexErrorKind::OutOfRange)?
                } else {
                    <$t>::try_from(digits).map_err(|_| ParseComplexErrorKind::OutOfRange)?
                };
                Ok(value)
            }

            #[allow(unused_comparisons)]
            fn fmt_imaginary(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                if self < 0 {
                    f.write_str("-")?;
                    write_magnitude(f, self.unsigned_abs_part())
                } else {
                    f.write_str("+")?;
                    write_magnitude(f, self)
                }
            }

            fn from_value_part(value: &Value) -> Option<Self> {
                match value {
                    Value::Number(number) => {
                        if number.is_f64() {
                            return None;
                        }
                        match number.as_i128() {
                            Some(value) => <$t>::try_from(value).ok(),
                            None => <$t>::try_from(number.as_u128()?).ok(),
                        }
                    }
                    _ => None,
                }
            }

            fn from_doc_part(value: &DocValue<'_>) -> Option<Self> {
                match value.as_i128() {
                    Some(value) => <$t>::try_from(value).ok(),
                    None => <$t>::try_from(value.as_u128()?).ok(),
                }
            }
        }
    )*};
}

/// The magnitude of an integer, for printing.
trait UnsignedAbs {
    type Magnitude: fmt::Display;
    fn unsigned_abs_part(self) -> Self::Magnitude;
}

macro_rules! signed_abs {
    ($($t:ty),*) => {$(
        impl UnsignedAbs for $t {
            type Magnitude = <$t as UnsignedMagnitude>::Unsigned;
            #[inline]
            fn unsigned_abs_part(self) -> Self::Magnitude {
                self.unsigned_abs()
            }
        }
    )*};
}

macro_rules! unsigned_abs {
    ($($t:ty),*) => {$(
        impl UnsignedAbs for $t {
            type Magnitude = $t;
            #[inline]
            fn unsigned_abs_part(self) -> Self::Magnitude {
                self
            }
        }
    )*};
}

trait UnsignedMagnitude {
    type Unsigned: fmt::Display;
}

macro_rules! unsigned_of {
    ($($s:ty => $u:ty),*) => {$(
        impl UnsignedMagnitude for $s {
            type Unsigned = $u;
        }
    )*};
}

unsigned_of!(i8 => u8, i16 => u16, i32 => u32, i64 => u64, i128 => u128, isize => usize);
signed_abs!(i8, i16, i32, i64, i128, isize);
unsigned_abs!(u8, u16, u32, u64, u128, usize);
int_part!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

/// The digits of a JSON number token that is an integer (no fraction, no
/// exponent), as a `u128`.
fn integer_digits(text: &str) -> Result<u128, ParseComplexErrorKind> {
    let mut value: u128 = 0;
    for byte in text.bytes() {
        if !byte.is_ascii_digit() {
            return Err(ParseComplexErrorKind::NotAnInteger);
        }
        value = value
            .checked_mul(10)
            .and_then(|value| value.checked_add(u128::from(byte - b'0')))
            .ok_or(ParseComplexErrorKind::OutOfRange)?;
    }
    Ok(value)
}

// ---------------------------------------------------------------- Decimal

impl sealed::Sealed for Decimal {}

impl ComplexPart for Decimal {
    const ZERO: Self = Decimal::ZERO;
    const ONE: Self = Decimal::ONE;
    const FLOAT: bool = false;

    #[inline]
    fn is_finite_part(self) -> bool {
        true
    }

    #[inline]
    fn deserialize_part<'de, M: ReadMode, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        if M::LENIENT {
            crate::decimal::serde::lenient::deserialize(deserializer)
        } else {
            <Decimal as ::serde::Deserialize<'de>>::deserialize(deserializer)
        }
    }

    #[inline]
    fn serialize_part<S: Serializer>(
        self,
        serializer: S,
        _mode: WriteMode,
    ) -> Result<S::Ok, S::Error> {
        self.serialize(serializer)
    }

    fn from_magnitude(
        negative: bool,
        magnitude: Magnitude<'_>,
    ) -> Result<Self, ParseComplexErrorKind> {
        let value = match magnitude {
            Magnitude::One => Decimal::ONE,
            Magnitude::Nan | Magnitude::Infinity => return Err(ParseComplexErrorKind::NotFinite),
            Magnitude::Number(text) => {
                Decimal::from_json_number(text.as_bytes()).map_err(|error| match error.kind() {
                    crate::DecimalErrorKind::OutOfRange => ParseComplexErrorKind::OutOfRange,
                    _ => ParseComplexErrorKind::Syntax,
                })?
            }
        };
        Ok(if negative { -value } else { value })
    }

    fn fmt_imaginary(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_sign_negative() {
            f.write_str("-")?;
            write_magnitude(f, self.abs())
        } else {
            f.write_str("+")?;
            write_magnitude(f, self)
        }
    }

    fn from_value_part(value: &Value) -> Option<Self> {
        value.as_decimal()
    }

    fn from_doc_part(value: &DocValue<'_>) -> Option<Self> {
        value.as_decimal()
    }
}
