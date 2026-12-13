//! Exact decimal numbers for money and other values that must not pass through
//! binary floating point.
//!
//! [`Decimal`] holds up to 38 significant digits with a scale of 0..=38 (like
//! SQL `DECIMAL(38, s)`), is `Copy`, 20 bytes and allocation free, and works
//! in `no_std` builds. Arithmetic is checked and rounding is always an explicit
//! [`RoundingMode`].
#![warn(missing_docs)]
// Narrowing and sign casts here are between values proven in range (a scale is
// at most 38, a power of ten index at most 76, a digit at most 9).
#![allow(
    clippy::cast_lossless,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

use core::cmp::Ordering;
use core::hash::{Hash, Hasher};
use core::num::NonZeroU8;
use core::ops::Neg;

mod arith;
mod error;
mod format;
mod parse;
mod round;
pub mod serde;
#[cfg(test)]
mod tests;
mod wide;

pub use error::{DecimalError, DecimalErrorKind};
pub use format::DecimalText;
pub(crate) use parse::scan_plain;
pub use round::RoundingMode;

pub(crate) use self::serde::{DECIMAL_NUMBER_TOKEN, DECIMAL_TOKEN};

/// The most significant digits a [`Decimal`] holds.
const MAX_DIGITS: u32 = 38;
/// The largest scale of a [`Decimal`].
const MAX_SCALE: u32 = 38;

/// `10^0` to `10^38`.
const POW10: [u128; 39] = {
    let mut table = [1_u128; 39];
    let mut index = 1;
    while index < 39 {
        table[index] = table[index - 1] * 10;
        index += 1;
    }
    table
};
/// 38 nines: the largest magnitude of a mantissa.
const MAX_MAG: u128 = POW10[38] - 1;

/// An exact decimal number: a signed integer mantissa of at most 38 digits and
/// a scale of 0..=38, so the value is `mantissa / 10^scale`. `Copy`, 20 bytes,
/// no heap, and `Option<Decimal>` is also 20 bytes.
///
/// The scale is part of the value as written: `1.50` keeps two fraction
/// digits, parses and prints as `1.50`, and equals `1.5`. **Equality, ordering
/// and hashing are by numeric value** (`1.50 == 1.5`, `0 == 0.00`, equal values
/// hash alike); [`is_identical`](Self::is_identical) also compares the scale,
/// for audit trails and signatures. There is no negative zero and no NaN or
/// infinity.
///
/// Values come from [`FromStr`](core::str::FromStr) /
/// [`from_json_number`](Self::from_json_number) (the strict JSON number
/// grammar), from integers, from [`new`](Self::new) and
/// [`from_minor_units`](Self::from_minor_units). There is deliberately no
/// `From<f64>`: [`from_f64_lossy`](Self::from_f64_lossy) says what it does.
///
/// Arithmetic is exact and checked (`checked_add`, `checked_sub`,
/// `checked_mul`, `checked_sum`); division and rounding take an explicit
/// [`RoundingMode`] and a scale. There are no panicking operators.
///
/// # Examples
///
/// ```
/// use blazingly_json::{Decimal, RoundingMode};
///
/// let price: Decimal = "19.90".parse()?;
/// assert_eq!(price.to_string(), "19.90");
/// assert_eq!(price, "19.9".parse()?); // equal by value
/// assert!(!price.is_identical("19.9".parse()?)); // but not the same scale
///
/// let net: Decimal = "2.50".parse()?;
/// let vat = net.checked_mul_round("0.05".parse()?, 2, RoundingMode::HalfEven);
/// assert_eq!(vat.unwrap().to_string(), "0.12");
/// # Ok::<(), blazingly_json::DecimalError>(())
/// ```
#[derive(Clone, Copy)]
pub struct Decimal {
    /// The mantissa as a little-endian two's-complement `i128`, in words so
    /// the type is 4-byte aligned on every target.
    words: [u32; 4],
    /// `scale + 1`: never zero, which gives `Option<Decimal>` a niche.
    scale1: NonZeroU8,
}

impl Decimal {
    /// The most significant digits of a mantissa: 38.
    pub const MAX_DIGITS: u32 = MAX_DIGITS;
    /// The largest scale: 38.
    pub const MAX_SCALE: u32 = MAX_SCALE;
    /// Zero, with scale 0.
    pub const ZERO: Self = Self::raw(0, 0);
    /// One, with scale 0.
    pub const ONE: Self = Self::raw(1, 0);
    /// The largest value: 38 nines, scale 0.
    pub const MAX: Self = Self::raw(MAX_MAG as i128, 0);
    /// The smallest value: minus 38 nines, scale 0.
    pub const MIN: Self = Self::raw(-(MAX_MAG as i128), 0);

    /// Builds a value without checking the range: `|mantissa| <= MAX_MAG` and
    /// `scale <= 38`.
    const fn raw(mantissa: i128, scale: u32) -> Self {
        let bits = mantissa as u128;
        let scale1 = match NonZeroU8::new((scale as u8).wrapping_add(1)) {
            Some(scale1) => scale1,
            None => NonZeroU8::MIN,
        };
        Self {
            words: [
                bits as u32,
                (bits >> 32) as u32,
                (bits >> 64) as u32,
                (bits >> 96) as u32,
            ],
            scale1,
        }
    }

    /// A value from a sign and a magnitude, which must be within range.
    const fn from_parts(negative: bool, mag: u128, scale: u32) -> Self {
        let mantissa = mag as i128;
        Self::raw(if negative { -mantissa } else { mantissa }, scale)
    }

    /// [`from_parts`](Self::from_parts) for a magnitude of 64 bits, with the
    /// two's complement done on the words (no 128-bit negation). `scale` is at
    /// most 38.
    const fn from_u64_parts(negative: bool, mag: u64, scale: u32) -> Self {
        // All ones for a negative number, zero for the rest.
        let sign = (negative as u64).wrapping_neg();
        let low = (mag ^ sign).wrapping_sub(sign);
        // The upper words of `-mag`: all ones, unless it is zero.
        let high = ((mag != 0) as u32).wrapping_neg() & sign as u32;
        let scale1 = match NonZeroU8::new((scale as u8).wrapping_add(1)) {
            Some(scale1) => scale1,
            None => NonZeroU8::MIN,
        };
        Self {
            words: [low as u32, (low >> 32) as u32, high, high],
            scale1,
        }
    }

    /// The magnitude of the mantissa.
    const fn mag(self) -> u128 {
        self.mantissa().unsigned_abs()
    }

    /// `mantissa / 10^scale`; `None` if `|mantissa| >= 10^38` or `scale > 38`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// const PRICE: Decimal = match Decimal::new(1990, 2) {
    ///     Some(price) => price,
    ///     None => panic!("in range"),
    /// };
    /// assert_eq!(PRICE.to_string(), "19.90");
    /// assert_eq!(Decimal::new(1, 39), None);
    /// ```
    #[must_use]
    pub const fn new(mantissa: i128, scale: u32) -> Option<Self> {
        if scale > MAX_SCALE || mantissa.unsigned_abs() > MAX_MAG {
            None
        } else {
            Some(Self::raw(mantissa, scale))
        }
    }

    /// `units` of the smallest currency unit at `scale` digits: with scale 2,
    /// `1999` is `19.99`. `None` if `scale > 38`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// assert_eq!(Decimal::from_minor_units(1999, 2).unwrap().to_string(), "19.99");
    /// assert_eq!(Decimal::from_minor_units(-5, 3).unwrap().to_string(), "-0.005");
    /// ```
    #[must_use]
    pub const fn from_minor_units(units: i64, scale: u32) -> Option<Self> {
        Self::new(units as i128, scale)
    }

    /// The shortest decimal text that parses back to `value` (as printed by
    /// `{}` for an `f64`), normalized: no trailing fraction zeros, so `100.0`
    /// is `100` and `0.5` is `0.5`. `None` if `value` is not finite or does
    /// not fit (more than 38 digits or a scale above 38).
    ///
    /// Lossy by nature: a float already holds a rounding error, so
    /// `0.1 + 0.2` gives `0.30000000000000004`. Prefer parsing the text the
    /// number came from.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// assert_eq!(Decimal::from_f64_lossy(100.0).unwrap().to_string(), "100");
    /// assert_eq!(Decimal::from_f64_lossy(19.9).unwrap().to_string(), "19.9");
    /// assert_eq!(Decimal::from_f64_lossy(f64::NAN), None);
    /// ```
    #[must_use]
    pub fn from_f64_lossy(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        let mut buffer = zmij::Buffer::new();
        let text = buffer.format_finite(value);
        Self::from_json_number(text.as_bytes())
            .ok()
            .map(Self::normalize)
    }

    /// The mantissa: the value times `10^scale`, with up to 38 digits.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let price: Decimal = "-19.90".parse()?;
    /// assert_eq!((price.mantissa(), price.scale()), (-1990, 2));
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub const fn mantissa(self) -> i128 {
        let w = self.words;
        ((w[0] as u128) | ((w[1] as u128) << 32) | ((w[2] as u128) << 64) | ((w[3] as u128) << 96))
            as i128
    }

    /// The number of fraction digits, 0..=38.
    #[must_use]
    pub const fn scale(self) -> u32 {
        (self.scale1.get() - 1) as u32
    }

    /// The number of digits of the mantissa (1 for zero): the `totalDigits` of
    /// ISO 20022.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// assert_eq!("0.0150".parse::<Decimal>()?.digits(), 3);
    /// assert_eq!(Decimal::ZERO.digits(), 1);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub const fn digits(self) -> u32 {
        match self.mag().checked_ilog10() {
            Some(log) => log + 1,
            None => 1,
        }
    }

    /// Whether the value is zero (at any scale).
    #[must_use]
    pub const fn is_zero(self) -> bool {
        self.mantissa() == 0
    }

    /// Whether the value is below zero; `false` for zero, as there is no
    /// negative zero.
    #[must_use]
    pub const fn is_sign_negative(self) -> bool {
        self.mantissa() < 0
    }

    /// Whether the sign is not negative: `true` for zero, like `f64` and
    /// `rust_decimal`, so `if amount.is_sign_positive()` keeps its meaning when
    /// migrating. Use [`is_positive`](Self::is_positive) to exclude zero.
    #[must_use]
    pub const fn is_sign_positive(self) -> bool {
        !self.is_sign_negative()
    }

    /// Whether the value is greater than zero (`false` for zero).
    #[must_use]
    pub const fn is_positive(self) -> bool {
        self.mantissa() > 0
    }

    /// Whether the value is less than zero (`false` for zero).
    #[must_use]
    pub const fn is_negative(self) -> bool {
        self.mantissa() < 0
    }

    /// `-1`, `0` or `1` for a negative, zero or positive value.
    #[must_use]
    pub const fn signum(self) -> i32 {
        self.mantissa().signum() as i32
    }

    /// Whether the value is a whole number (`2.00` is).
    #[must_use]
    pub const fn is_integer(self) -> bool {
        self.scale() == 0 || self.mag() % POW10[self.scale() as usize] == 0
    }

    /// The absolute value, with the same scale.
    #[must_use]
    pub const fn abs(self) -> Self {
        Self::from_parts(false, self.mag(), self.scale())
    }

    /// Whether both the mantissa and the scale are the same: `1.50` is equal
    /// to `1.5` but not identical to it. For audit trails, signatures and
    /// canonical-form checks.
    #[must_use]
    pub const fn is_identical(self, other: Self) -> bool {
        self.mantissa() == other.mantissa() && self.scale() == other.scale()
    }

    /// The same value without trailing fraction zeros (`1.500` is `1.5`,
    /// `2.0` is `2`, `0.00` is `0`); whole-number zeros are kept (`100`).
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let price: Decimal = "1.500".parse()?;
    /// assert_eq!(price.normalize().to_string(), "1.5");
    /// assert!(price.normalize().is_identical("1.5".parse()?));
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn normalize(self) -> Self {
        let (mut mag, mut scale) = (self.mag(), self.scale());
        if mag == 0 {
            return Self::ZERO;
        }
        while scale > 0 && mag % 10 == 0 {
            mag /= 10;
            scale -= 1;
        }
        Self::from_parts(self.is_negative(), mag, scale)
    }

    /// The nearest `f64`, correctly rounded (through this crate's float
    /// parser). Lossy as the name says: most decimals have no exact `f64`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// assert_eq!("0.1".parse::<Decimal>()?.to_f64_lossy(), 0.1);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn to_f64_lossy(self) -> f64 {
        let text = self.to_text();
        crate::float::parse_f64_outlined(text.as_str().as_bytes()).map_or(0.0, |(value, _)| value)
    }

    /// The value as a whole number if it has no fraction.
    fn to_integer(self) -> Option<i128> {
        let scale = self.scale() as usize;
        if scale == 0 {
            return Some(self.mantissa());
        }
        let mag = self.mag();
        (mag % POW10[scale] == 0).then(|| {
            let whole = (mag / POW10[scale]) as i128;
            if self.is_negative() {
                -whole
            } else {
                whole
            }
        })
    }
}

impl Default for Decimal {
    /// [`Decimal::ZERO`].
    fn default() -> Self {
        Self::ZERO
    }
}

impl Neg for Decimal {
    type Output = Self;

    /// The negation, with the same scale (zero stays zero).
    fn neg(self) -> Self {
        Self::raw(-self.mantissa(), self.scale())
    }
}

impl PartialEq for Decimal {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Decimal {}

impl PartialOrd for Decimal {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Decimal {
    /// By numeric value, across scales.
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (self.mantissa(), other.mantissa());
        let (sa, sb) = (self.scale(), other.scale());
        if sa == sb {
            return a.cmp(&b);
        }
        let sign = a.signum().cmp(&b.signum());
        if sign != Ordering::Equal || a == 0 {
            return sign;
        }
        // Same sign, both non-zero: scale the operand with the smaller scale
        // up. If that overflows 128 bits it is larger than any 38-digit mantissa.
        let (ma, mb) = (a.unsigned_abs(), b.unsigned_abs());
        let magnitude = if sa < sb {
            ma.checked_mul(POW10[(sb - sa) as usize])
                .map_or(Ordering::Greater, |scaled| scaled.cmp(&mb))
        } else {
            mb.checked_mul(POW10[(sa - sb) as usize])
                .map_or(Ordering::Less, |scaled| ma.cmp(&scaled))
        };
        if a < 0 {
            magnitude.reverse()
        } else {
            magnitude
        }
    }
}

impl Hash for Decimal {
    /// Hashes the [normalized](Self::normalize) value, so equal values (`1.5`
    /// and `1.50`) hash alike.
    fn hash<H: Hasher>(&self, state: &mut H) {
        let normal = self.normalize();
        normal.mantissa().hash(state);
        normal.scale().hash(state);
    }
}

macro_rules! from_int {
    ($($int:ty),*) => {$(
        impl From<$int> for Decimal {
            /// Exact, at scale 0.
            fn from(value: $int) -> Self {
                Self::raw(value as i128, 0)
            }
        }
    )*};
}
from_int!(i8, i16, i32, i64, isize, u8, u16, u32, u64, usize);

impl TryFrom<i128> for Decimal {
    type Error = DecimalError;

    /// Exact, at scale 0; out of range at 10^38 and above.
    fn try_from(value: i128) -> Result<Self, DecimalError> {
        Self::new(value, 0).ok_or(DecimalError::new(DecimalErrorKind::OutOfRange))
    }
}

impl TryFrom<u128> for Decimal {
    type Error = DecimalError;

    /// Exact, at scale 0; out of range at 10^38 and above.
    fn try_from(value: u128) -> Result<Self, DecimalError> {
        i128::try_from(value)
            .ok()
            .and_then(|value| Self::new(value, 0))
            .ok_or(DecimalError::new(DecimalErrorKind::OutOfRange))
    }
}

macro_rules! try_into_int {
    ($($int:ty),*) => {$(
        impl TryFrom<Decimal> for $int {
            type Error = DecimalError;

            /// Exact only: a value with a non-zero fraction, or one outside
            /// the integer type, is an
            /// [`OutOfRange`](DecimalErrorKind::OutOfRange) error. `2.00`
            /// converts to `2`.
            fn try_from(value: Decimal) -> Result<Self, DecimalError> {
                value
                    .to_integer()
                    .and_then(|whole| <$int>::try_from(whole).ok())
                    .ok_or(DecimalError::new(DecimalErrorKind::OutOfRange))
            }
        }
    )*};
}
try_into_int!(i64, i128, u64, u128);

// For Complex<f32> parts (declared last so that no line above moves).
pub(crate) use parse::unpack_plain;
