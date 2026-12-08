use core::fmt;
use core::str::FromStr;
use serde::{Deserialize, Serialize};

use crate::Error;

/// A finite JSON number represented without losing signed or unsigned integers.
///
/// Integers that fit `i64` or `u64` are stored as such, other numbers as an
/// `f64`. `Number` is `Clone` but not `Copy` (since 0.2.0), so that the
/// `arbitrary_precision` feature can keep a number's text without changing
/// the type's traits.
#[derive(Clone, Debug)]
pub struct Number(Repr);

#[derive(Clone, Copy, Debug)]
enum Repr {
    I64(i64),
    U64(u64),
    F64(f64),
}

impl Number {
    /// Creates a JSON number from a finite float.
    #[must_use]
    pub fn from_f64(value: f64) -> Option<Self> {
        value.is_finite().then_some(Self(Repr::F64(value)))
    }

    /// Creates a JSON number from an `i128`.
    ///
    /// Returns `None` when the value fits neither `i64` nor `u64`.
    #[must_use]
    pub fn from_i128(value: i128) -> Option<Self> {
        if let Ok(value) = u64::try_from(value) {
            Some(Self(Repr::U64(value)))
        } else if let Ok(value) = i64::try_from(value) {
            Some(Self(Repr::I64(value)))
        } else {
            None
        }
    }

    /// Creates a JSON number from a `u128`.
    ///
    /// Returns `None` when the value does not fit `u64`.
    #[must_use]
    pub fn from_u128(value: u128) -> Option<Self> {
        u64::try_from(value)
            .ok()
            .map(|value| Self(Repr::U64(value)))
    }

    #[must_use]
    pub fn is_i64(&self) -> bool {
        self.as_i64().is_some()
    }

    #[must_use]
    pub const fn is_u64(&self) -> bool {
        matches!(self.0, Repr::U64(_))
    }

    #[must_use]
    pub fn is_f64(&self) -> bool {
        matches!(self.0, Repr::F64(_))
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.0 {
            Repr::I64(value) => Some(value),
            Repr::U64(value) => i64::try_from(value).ok(),
            Repr::F64(_) => None,
        }
    }

    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        match self.0 {
            Repr::I64(value) => Some(i128::from(value)),
            Repr::U64(value) => Some(i128::from(value)),
            Repr::F64(_) => None,
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self.0 {
            Repr::I64(value) => u64::try_from(value).ok(),
            Repr::U64(value) => Some(value),
            Repr::F64(_) => None,
        }
    }

    /// The number as a `u128`, when it is a nonnegative integer.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match self.0 {
            Repr::I64(value) => u128::try_from(value).ok(),
            Repr::U64(value) => Some(u128::from(value)),
            Repr::F64(_) => None,
        }
    }

    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_f64(&self) -> Option<f64> {
        match self.0 {
            Repr::I64(value) => Some(value as f64),
            Repr::U64(value) => Some(value as f64),
            Repr::F64(value) => Some(value),
        }
    }
}

impl PartialEq for Number {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Repr::I64(left), Repr::I64(right)) => left == right,
            (Repr::U64(left), Repr::U64(right)) => left == right,
            (Repr::F64(left), Repr::F64(right)) => left == right,
            _ => false,
        }
    }
}

impl Eq for Number {}

impl fmt::Display for Number {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Repr::I64(value) => value.fmt(formatter),
            Repr::U64(value) => value.fmt(formatter),
            Repr::F64(value) => formatter.write_str(zmij::Buffer::new().format_finite(value)),
        }
    }
}

/// Parses exactly one JSON number, with no surrounding whitespace.
///
/// The number is classified as the parser classifies it for [`crate::Value`]:
/// `-0` and any number with a fraction or exponent is a float, and an integer
/// outside the `i64`/`u64` range is a `Data` error.
impl FromStr for Number {
    type Err = Error;

    fn from_str(text: &str) -> Result<Self, Error> {
        crate::de::number_from_str(text)
    }
}

impl Serialize for Number {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Repr::I64(value) => serializer.serialize_i64(value),
            Repr::U64(value) => serializer.serialize_u64(value),
            Repr::F64(value) => serializer.serialize_f64(value),
        }
    }
}

/// The visitor behind `Number`'s `Deserialize`; the text parser also uses it
/// for [`Number::from_str`].
pub(crate) struct NumberVisitor;

impl serde::de::Visitor<'_> for NumberVisitor {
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
}

impl<'de> Deserialize<'de> for Number {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(NumberVisitor)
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
