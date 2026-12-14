//! The `num-complex` feature: conversions both ways with
//! `num_complex::Complex`, which has the same layout and the same serde
//! array form. Use `num_complex` for the transcendental functions (`exp`,
//! `ln`, `sqrt`, `powc`, ...) through `.into()`.

use super::Complex;

impl<T> From<num_complex::Complex<T>> for Complex<T> {
    /// Moves the two parts over.
    #[inline]
    fn from(value: num_complex::Complex<T>) -> Self {
        Self::new(value.re, value.im)
    }
}

impl<T> From<Complex<T>> for num_complex::Complex<T> {
    /// Moves the two parts over.
    #[inline]
    fn from(value: Complex<T>) -> Self {
        Self::new(value.re, value.im)
    }
}
