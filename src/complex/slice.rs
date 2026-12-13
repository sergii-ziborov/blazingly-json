//! Interleaved buffers: `[re0, im0, re1, im1, ...]`, the layout of FFT
//! libraries, `NumPy`'s `view(float64)`, audio IQ samples and C's `double[2*n]`.
//! Safe copies with `chunks_exact`; no casts.

use core::fmt;
use core::iter::FusedIterator;

use super::Complex;
use crate::prelude::*;

/// An interleaved buffer had an odd number of values.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OddLength {
    len: usize,
}

impl OddLength {
    /// The length that was odd.
    #[must_use]
    pub const fn length(self) -> usize {
        self.len
    }
}

impl fmt::Display for OddLength {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "an interleaved complex buffer needs an even length, not {}",
            self.len
        )
    }
}

#[cfg(feature = "std")]
impl std::error::Error for OddLength {}

impl From<OddLength> for crate::Error {
    fn from(error: OddLength) -> Self {
        Self::message(crate::error::concat(&[
            "an interleaved complex buffer needs an even length, not ",
            itoa::Buffer::new().format(error.len),
        ]))
    }
}

/// `[re0, im0, re1, im1, ...]` as complex numbers.
///
/// # Errors
///
/// [`OddLength`] when `values` has an odd length.
///
/// ```
/// use blazingly_json::complex::{from_interleaved, to_interleaved};
/// use blazingly_json::Complex;
///
/// let z = from_interleaved(&[1.0, 2.0, 3.0, 4.0])?;
/// assert_eq!(z, [Complex::new(1.0, 2.0), Complex::new(3.0, 4.0)]);
/// assert_eq!(to_interleaved(&z), [1.0, 2.0, 3.0, 4.0]);
/// assert!(from_interleaved(&[1.0, 2.0, 3.0]).is_err());
/// # Ok::<(), blazingly_json::complex::OddLength>(())
/// ```
pub fn from_interleaved<T: Copy>(values: &[T]) -> Result<Vec<Complex<T>>, OddLength> {
    let mut out = Vec::new();
    extend_from_interleaved(&mut out, values)?;
    Ok(out)
}

/// Appends `[re0, im0, re1, im1, ...]` to `out` as complex numbers; nothing
/// is appended when the length is odd.
///
/// # Errors
///
/// [`OddLength`] when `values` has an odd length.
pub fn extend_from_interleaved<T: Copy>(
    out: &mut Vec<Complex<T>>,
    values: &[T],
) -> Result<(), OddLength> {
    if values.len() % 2 != 0 {
        return Err(OddLength { len: values.len() });
    }
    out.reserve(values.len() / 2);
    out.extend(
        values
            .chunks_exact(2)
            .map(|pair| Complex::new(pair[0], pair[1])),
    );
    Ok(())
}

/// The parts of `values`, interleaved: `[re0, im0, re1, im1, ...]`.
#[must_use]
pub fn to_interleaved<T: Copy>(values: &[Complex<T>]) -> Vec<T> {
    let mut out = Vec::new();
    extend_interleaved(&mut out, values);
    out
}

/// Appends the parts of `values` to `out`, interleaved.
pub fn extend_interleaved<T: Copy>(out: &mut Vec<T>, values: &[Complex<T>]) {
    out.reserve(values.len() * 2);
    for value in values {
        out.push(value.re);
        out.push(value.im);
    }
}

/// An iterator over the parts of `values`, interleaved, without allocating.
///
/// ```
/// use blazingly_json::complex::interleave;
/// use blazingly_json::Complex;
///
/// let z = [Complex::new(1, 2), Complex::new(3, 4)];
/// assert!(interleave(&z).eq([1, 2, 3, 4]));
/// ```
#[must_use]
pub fn interleave<T: Copy>(values: &[Complex<T>]) -> Interleave<'_, T> {
    Interleave {
        values,
        index: 0,
        len: values.len() * 2,
    }
}

/// The iterator of [`interleave`].
#[derive(Clone, Debug)]
pub struct Interleave<'a, T> {
    values: &'a [Complex<T>],
    index: usize,
    len: usize,
}

impl<T: Copy> Iterator for Interleave<'_, T> {
    type Item = T;

    #[inline]
    fn next(&mut self) -> Option<T> {
        if self.index >= self.len {
            return None;
        }
        let value = self.values[self.index / 2];
        let part = if self.index % 2 == 0 {
            value.re
        } else {
            value.im
        };
        self.index += 1;
        Some(part)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let rest = self.len - self.index;
        (rest, Some(rest))
    }
}

impl<T: Copy> ExactSizeIterator for Interleave<'_, T> {}
impl<T: Copy> FusedIterator for Interleave<'_, T> {}
