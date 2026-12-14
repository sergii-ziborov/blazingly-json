//! Complex numbers: the [`Complex`] type, its arithmetic, its text form, and
//! how it is read and written as JSON.
//!
//! # Quick tour
//!
//! ```
//! use blazingly_json::Complex;
//!
//! let z: Complex<f64> = blazingly_json::from_str("[1.5, -2]")?;
//! assert_eq!(z, Complex::new(1.5, -2.0));
//! assert_eq!(blazingly_json::to_string(&z)?, "[1.5,-2.0]");
//!
//! // The object forms are read too: {"re","im"} in any order, and mathjs.
//! let w: Complex<f64> = blazingly_json::from_str(r#"{"im":4,"re":3}"#)?;
//! assert_eq!(z * w, Complex::new(12.5, 0.0));
//! assert_eq!(w.to_string(), "3+4i");
//! assert_eq!("3+4i".parse::<Complex<f64>>()?, w);
//!
//! // Non-finite parts are never written as `null`: the Zarr v3 strings
//! // keep them, and they read back.
//! let nan = Complex::new(f64::NAN, f64::NEG_INFINITY);
//! assert_eq!(blazingly_json::to_string(&nan)?, r#"["NaN","-Infinity"]"#);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Wire format
//!
//! A `Complex<T>` is written as the two-element array `[re, im]`: the bytes
//! `num_complex::Complex` writes through serde for finite values, and exactly
//! its bytes in compact formats (postcard, bincode). Reading is strict by
//! default; see [`serde`](mod@self::serde) for the accepted shapes, the error
//! for every other one, and the opt-in `with` modules ([`finite`](self::serde::finite),
//! [`object`](self::serde::object), [`pair`](self::serde::pair),
//! [`lenient`](self::serde::lenient), [`interleaved`](self::serde::interleaved)).
//!
//! # Part types
//!
//! A part is any [`ComplexPart`]: `f32`, `f64`, the integer types and
//! [`Decimal`](crate::Decimal). Each part keeps its own type's rules: a
//! `Complex<i32>` refuses `1.5` (and `1.0`) as an `i32` does, a
//! `Complex<Decimal>` is exact, and a `Complex<f32>` is rounded once, directly
//! from the decimal digits, where this crate reads the text (never through an
//! `f64`).
//!
//! # Arithmetic
//!
//! `+`, `-`, unary `-` and `*` (and their `*Assign` forms, and with a scalar)
//! work for every part type with those operators; `*` gives the same bits as
//! `num_complex`. Division of `f32`/`f64` values uses Smith's algorithm with
//! the Baudin-Smith refinement, so a quotient whose parts are representable
//! does not overflow to NaN in the middle: `(1e200+1e200i)/(1e200+1e200i)` is
//! `1`, where the textbook formula (and `num_complex`) gives NaN. Integer and
//! `Decimal` values have checked forms (`checked_add`, `checked_mul`, ...), and
//! `Complex<Decimal>` divides with one explicit rounding per part
//! ([`Complex::checked_div_round`]).
#![warn(missing_docs)]

use core::fmt;
use core::ops::{Add, AddAssign, Div, DivAssign, Mul, MulAssign, Neg, Rem, Sub, SubAssign};

mod access;
mod arith;
mod bridge;
#[cfg(feature = "num-complex")]
mod num;
mod part;
pub mod serde;
mod slice;
#[cfg(test)]
mod tests;
mod text;

pub use arith::CheckedPart;
#[doc(hidden)]
pub use bridge::ComplexOrObject;
pub use part::ComplexPart;
pub use slice::{
    extend_from_interleaved, extend_interleaved, from_interleaved, interleave, to_interleaved,
    Interleave, OddLength,
};
pub use text::{ParseComplexError, ParseComplexErrorKind};

/// A complex number `re + im·i` with parts of type `T`.
///
/// `#[repr(C)]` with `re` first: the same layout as `num_complex::Complex<T>`
/// and as C's and Fortran's complex types (`[T; 2]`), for code that shares
/// buffers through `bytemuck` or FFI. This crate itself never casts.
///
/// Equality and hashing are per part, by `T`'s own rules: a part that is NaN
/// is unequal to everything, and `Complex<Decimal>` compares by value
/// (`1.5 == 1.50`).
///
/// # Examples
///
/// ```
/// use blazingly_json::Complex;
///
/// let z = Complex::new(3.0_f64, 4.0);
/// assert_eq!(z.norm_sqr(), 25.0);
/// assert_eq!(z.conj(), Complex::new(3.0, -4.0));
/// assert_eq!(z / z, Complex::new(1.0, 0.0));
/// assert_eq!(format!("{z}"), "3+4i");
/// assert_eq!(format!("{:.1}", Complex::new(1.0_f64, -0.5)), "1.0-0.5i");
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
#[repr(C)]
pub struct Complex<T> {
    /// The real part.
    pub re: T,
    /// The imaginary part.
    pub im: T,
}

/// `Complex<f64>`, the common case.
pub type Complex64 = Complex<f64>;
/// `Complex<f32>`.
pub type Complex32 = Complex<f32>;

impl<T> Complex<T> {
    /// The complex number `re + im·i`.
    #[inline]
    pub const fn new(re: T, im: T) -> Self {
        Self { re, im }
    }
}

impl<T: ComplexPart> Complex<T> {
    /// `0 + 0i`.
    pub const ZERO: Self = Self::new(T::ZERO, T::ZERO);
    /// `1 + 0i`.
    pub const ONE: Self = Self::new(T::ONE, T::ZERO);
    /// The imaginary unit `0 + 1i`.
    pub const I: Self = Self::new(T::ZERO, T::ONE);

    /// Whether both parts are finite: always `true` for integer and
    /// `Decimal` parts.
    #[inline]
    #[must_use]
    pub fn is_finite(self) -> bool {
        self.re.is_finite_part() && self.im.is_finite_part()
    }
}

impl<T: Copy + Neg<Output = T>> Complex<T> {
    /// The complex conjugate `re - im·i`.
    #[inline]
    #[must_use]
    pub fn conj(self) -> Self {
        Self::new(self.re, -self.im)
    }
}

impl<T: Copy + Add<Output = T> + Mul<Output = T>> Complex<T> {
    /// `re² + im²`, the square of the modulus, as `num_complex` computes it.
    /// It overflows for parts above the square root of `T`'s range; use
    /// `norm` (with `std`) for the modulus itself.
    #[inline]
    #[must_use]
    pub fn norm_sqr(self) -> T {
        self.re * self.re + self.im * self.im
    }

    /// Multiplies both parts by `t`.
    #[inline]
    #[must_use]
    pub fn scale(self, t: T) -> Self {
        Self::new(self.re * t, self.im * t)
    }
}

impl<T: Copy + Div<Output = T>> Complex<T> {
    /// Divides both parts by `t`.
    #[inline]
    #[must_use]
    pub fn unscale(self, t: T) -> Self {
        Self::new(self.re / t, self.im / t)
    }
}

impl<T: ComplexPart> From<T> for Complex<T> {
    /// `re + 0i`.
    #[inline]
    fn from(re: T) -> Self {
        Self::new(re, T::ZERO)
    }
}

impl<T> From<(T, T)> for Complex<T> {
    /// `(re, im)`.
    #[inline]
    fn from((re, im): (T, T)) -> Self {
        Self::new(re, im)
    }
}

impl<T> From<[T; 2]> for Complex<T> {
    /// `[re, im]`.
    #[inline]
    fn from([re, im]: [T; 2]) -> Self {
        Self::new(re, im)
    }
}

impl<T> From<Complex<T>> for (T, T) {
    /// `(re, im)`.
    #[inline]
    fn from(value: Complex<T>) -> Self {
        (value.re, value.im)
    }
}

impl<T> From<Complex<T>> for [T; 2] {
    /// `[re, im]`.
    #[inline]
    fn from(value: Complex<T>) -> Self {
        [value.re, value.im]
    }
}

// ---------------------------------------------------------------- operators

impl<T: Add<Output = T>> Add for Complex<T> {
    type Output = Self;
    #[inline]
    fn add(self, rhs: Self) -> Self {
        Self::new(self.re + rhs.re, self.im + rhs.im)
    }
}

impl<T: Sub<Output = T>> Sub for Complex<T> {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: Self) -> Self {
        Self::new(self.re - rhs.re, self.im - rhs.im)
    }
}

impl<T: Neg<Output = T>> Neg for Complex<T> {
    type Output = Self;
    #[inline]
    fn neg(self) -> Self {
        Self::new(-self.re, -self.im)
    }
}

impl<T: Copy + Add<Output = T> + Sub<Output = T> + Mul<Output = T>> Mul for Complex<T> {
    type Output = Self;
    /// `(ac − bd) + (ad + bc)i`, the same operations in the same order as
    /// `num_complex`, so the bits match.
    #[inline]
    fn mul(self, rhs: Self) -> Self {
        Self::new(
            self.re * rhs.re - self.im * rhs.im,
            self.re * rhs.im + self.im * rhs.re,
        )
    }
}

impl<T: Add<Output = T>> Add<T> for Complex<T> {
    type Output = Self;
    #[inline]
    fn add(self, rhs: T) -> Self {
        Self::new(self.re + rhs, self.im)
    }
}

impl<T: Sub<Output = T>> Sub<T> for Complex<T> {
    type Output = Self;
    #[inline]
    fn sub(self, rhs: T) -> Self {
        Self::new(self.re - rhs, self.im)
    }
}

impl<T: Copy + Mul<Output = T>> Mul<T> for Complex<T> {
    type Output = Self;
    #[inline]
    fn mul(self, rhs: T) -> Self {
        Self::new(self.re * rhs, self.im * rhs)
    }
}

impl<T: Copy + Div<Output = T>> Div<T> for Complex<T> {
    type Output = Self;
    #[inline]
    fn div(self, rhs: T) -> Self {
        Self::new(self.re / rhs, self.im / rhs)
    }
}

impl<T: Copy + Rem<Output = T>> Rem<T> for Complex<T> {
    type Output = Self;
    /// The remainder of each part.
    #[inline]
    fn rem(self, rhs: T) -> Self {
        Self::new(self.re % rhs, self.im % rhs)
    }
}

impl<T: AddAssign> AddAssign for Complex<T> {
    #[inline]
    fn add_assign(&mut self, rhs: Self) {
        self.re += rhs.re;
        self.im += rhs.im;
    }
}

impl<T: SubAssign> SubAssign for Complex<T> {
    #[inline]
    fn sub_assign(&mut self, rhs: Self) {
        self.re -= rhs.re;
        self.im -= rhs.im;
    }
}

impl<T: Copy + Add<Output = T> + Sub<Output = T> + Mul<Output = T>> MulAssign for Complex<T> {
    #[inline]
    fn mul_assign(&mut self, rhs: Self) {
        *self = *self * rhs;
    }
}

impl<T: AddAssign> AddAssign<T> for Complex<T> {
    #[inline]
    fn add_assign(&mut self, rhs: T) {
        self.re += rhs;
    }
}

impl<T: SubAssign> SubAssign<T> for Complex<T> {
    #[inline]
    fn sub_assign(&mut self, rhs: T) {
        self.re -= rhs;
    }
}

impl<T: Copy + MulAssign> MulAssign<T> for Complex<T> {
    #[inline]
    fn mul_assign(&mut self, rhs: T) {
        self.re *= rhs;
        self.im *= rhs;
    }
}

impl<T: Copy + DivAssign> DivAssign<T> for Complex<T> {
    #[inline]
    fn div_assign(&mut self, rhs: T) {
        self.re /= rhs;
        self.im /= rhs;
    }
}

impl<T: Add<Output = T> + Default> core::iter::Sum for Complex<T> {
    fn sum<I: Iterator<Item = Self>>(iter: I) -> Self {
        iter.fold(Self::new(T::default(), T::default()), |acc, z| acc + z)
    }
}

impl<'a, T: Copy + Add<Output = T> + Default + 'a> core::iter::Sum<&'a Complex<T>> for Complex<T> {
    fn sum<I: Iterator<Item = &'a Self>>(iter: I) -> Self {
        iter.fold(Self::new(T::default(), T::default()), |acc, z| acc + *z)
    }
}

// ---------------------------------------------------------------- Display

impl<T: ComplexPart + fmt::Display> fmt::Display for Complex<T> {
    /// `re±|im|i`, as `num_complex` prints it (`1+2i`, `1-2i`, `-0-0i`), with
    /// the formatter's precision and `+` flag applied to both parts. The sign
    /// of the imaginary part comes from its sign bit, so `-0.0` and a negative
    /// NaN print with `-` and read back with [`FromStr`](core::str::FromStr).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.re, f)?;
        self.im.fmt_imaginary(f)?;
        f.write_str("i")
    }
}
