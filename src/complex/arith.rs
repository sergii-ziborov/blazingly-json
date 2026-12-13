//! Float division and predicates, the checked integer and `Decimal`
//! arithmetic, and (with `std`) the modulus, argument and polar form.

use core::ops::{Div, DivAssign};

use super::Complex;
use crate::{Decimal, RoundingMode};

macro_rules! float_complex {
    ($t:ty) => {
        impl Complex<$t> {
            /// Whether either part is NaN.
            #[inline]
            #[must_use]
            pub fn is_nan(self) -> bool {
                self.re.is_nan() || self.im.is_nan()
            }

            /// Whether either part is infinite and neither is NaN.
            #[inline]
            #[must_use]
            pub fn is_infinite(self) -> bool {
                !self.is_nan() && (self.re.is_infinite() || self.im.is_infinite())
            }

            /// `1 / self`, by the same algorithm as `/`.
            #[inline]
            #[must_use]
            pub fn inv(self) -> Self {
                Self::new(1.0, 0.0) / self
            }

            /// `self / rhs` by Smith's algorithm (1962) with the Baudin-Smith
            /// (2012) refinement: no intermediate `c² + d²`, so a quotient
            /// whose parts are representable does not overflow or underflow
            /// to NaN on the way. Division by `0 + 0i` is NaN, as in
            /// `num_complex`.
            #[inline]
            #[must_use]
            pub fn fdiv(self, rhs: Self) -> Self {
                let (a, b, c, d) = (self.re, self.im, rhs.re, rhs.im);
                // `abs` is not in `core` before Rust 1.85 (the MSRV is 1.78).
                let abs = |x: $t| if x < 0.0 { -x } else { x };
                if abs(d) <= abs(c) {
                    let r = d / c;
                    let den = c + d * r;
                    if r == 0.0 {
                        // `d / c` underflowed: keep `d` out of the ratio.
                        Self::new((a + d * (b / c)) / den, (b - d * (a / c)) / den)
                    } else {
                        Self::new((a + b * r) / den, (b - a * r) / den)
                    }
                } else {
                    let r = c / d;
                    let den = c * r + d;
                    if r == 0.0 {
                        Self::new((c * (a / d) + b) / den, (c * (b / d) - a) / den)
                    } else {
                        Self::new((a * r + b) / den, (b * r - a) / den)
                    }
                }
            }
        }

        impl Div for Complex<$t> {
            type Output = Self;
            /// See [`Complex::fdiv`].
            #[inline]
            fn div(self, rhs: Self) -> Self {
                self.fdiv(rhs)
            }
        }

        impl DivAssign for Complex<$t> {
            #[inline]
            fn div_assign(&mut self, rhs: Self) {
                *self = self.fdiv(rhs);
            }
        }

        #[cfg(feature = "std")]
        impl Complex<$t> {
            /// The modulus `|z|`, without overflow or underflow on the way
            /// (`hypot`). Needs `std`.
            #[inline]
            #[must_use]
            pub fn norm(self) -> $t {
                self.re.hypot(self.im)
            }

            /// The argument, in `(-π, π]` (`atan2(im, re)`). Needs `std`.
            #[inline]
            #[must_use]
            pub fn arg(self) -> $t {
                self.im.atan2(self.re)
            }

            /// `(norm, arg)`. Needs `std`.
            #[inline]
            #[must_use]
            pub fn to_polar(self) -> ($t, $t) {
                (self.norm(), self.arg())
            }

            /// `r·(cos θ + i·sin θ)`. Needs `std`.
            #[inline]
            #[must_use]
            pub fn from_polar(r: $t, theta: $t) -> Self {
                let (sin, cos) = theta.sin_cos();
                Self::new(r * cos, r * sin)
            }

            /// `cos θ + i·sin θ`. Needs `std`.
            #[inline]
            #[must_use]
            pub fn cis(theta: $t) -> Self {
                let (sin, cos) = theta.sin_cos();
                Self::new(cos, sin)
            }
        }
    };
}

float_complex!(f64);
float_complex!(f32);

/// The part types with checked arithmetic: the integers and
/// [`Decimal`]. Sealed; the methods are hidden support.
pub trait CheckedPart: super::ComplexPart {
    #[doc(hidden)]
    fn checked_add_part(self, rhs: Self) -> Option<Self>;
    #[doc(hidden)]
    fn checked_sub_part(self, rhs: Self) -> Option<Self>;
    #[doc(hidden)]
    fn checked_mul_part(self, rhs: Self) -> Option<Self>;
    #[doc(hidden)]
    fn checked_neg_part(self) -> Option<Self>;
    /// `a·b + c·d` (`a·b − c·d` when `subtract`), or `None` when it does not
    /// fit. The integers compute it exactly, so only the result has to fit;
    /// the default (`Decimal`) also needs each product to fit.
    #[doc(hidden)]
    #[inline]
    fn checked_dot_part(a: Self, b: Self, c: Self, d: Self, subtract: bool) -> Option<Self> {
        let (left, right) = (a.checked_mul_part(b)?, c.checked_mul_part(d)?);
        if subtract {
            left.checked_sub_part(right)
        } else {
            left.checked_add_part(right)
        }
    }
}

/// A 256-bit sign and magnitude: the exact products of 128-bit parts.
#[derive(Clone, Copy)]
struct Wide {
    negative: bool,
    high: u128,
    low: u128,
}

impl Wide {
    /// The exact product of two signed magnitudes.
    fn product(negative: bool, a: u128, b: u128) -> Self {
        const LOW: u128 = u64::MAX as u128;
        let (a1, a0, b1, b0) = (a >> 64, a & LOW, b >> 64, b & LOW);
        let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
        let middle = (p00 >> 64) + (p01 & LOW) + (p10 & LOW);
        Self {
            negative,
            high: p11 + (p01 >> 64) + (p10 >> 64) + (middle >> 64),
            low: (p00 & LOW) | (middle << 64),
        }
    }

    /// `self + other`, or `None` past 256 bits (then nothing fits anyway).
    fn add(self, other: Self) -> Option<Self> {
        if self.negative == other.negative {
            let (low, carry) = self.low.overflowing_add(other.low);
            let high = self
                .high
                .checked_add(other.high)?
                .checked_add(u128::from(carry))?;
            return Some(Self {
                negative: self.negative,
                high,
                low,
            });
        }
        let (big, small) = if (self.high, self.low) >= (other.high, other.low) {
            (self, other)
        } else {
            (other, self)
        };
        let (low, borrow) = big.low.overflowing_sub(small.low);
        Some(Self {
            negative: big.negative,
            high: big.high - small.high - u128::from(borrow),
            low,
        })
    }

    fn dot(a: Self, b: Self, subtract: bool) -> Option<Self> {
        a.add(Self {
            negative: b.negative != subtract,
            ..b
        })
    }
}

impl CheckedPart for i128 {
    #[inline]
    fn checked_add_part(self, rhs: Self) -> Option<Self> {
        self.checked_add(rhs)
    }
    #[inline]
    fn checked_sub_part(self, rhs: Self) -> Option<Self> {
        self.checked_sub(rhs)
    }
    #[inline]
    fn checked_mul_part(self, rhs: Self) -> Option<Self> {
        self.checked_mul(rhs)
    }
    #[inline]
    fn checked_neg_part(self) -> Option<Self> {
        self.checked_neg()
    }
    fn checked_dot_part(a: Self, b: Self, c: Self, d: Self, subtract: bool) -> Option<Self> {
        let product = |x: i128, y: i128| {
            Wide::product((x < 0) != (y < 0), x.unsigned_abs(), y.unsigned_abs())
        };
        let sum = Wide::dot(product(a, b), product(c, d), subtract)?;
        if sum.high != 0 {
            return None;
        }
        if sum.negative {
            // -2^127 is the one magnitude past `i128::MAX` that fits.
            (sum.low <= 1 << 127).then(|| 0_i128.wrapping_sub_unsigned(sum.low))
        } else {
            i128::try_from(sum.low).ok()
        }
    }
}

impl CheckedPart for u128 {
    #[inline]
    fn checked_add_part(self, rhs: Self) -> Option<Self> {
        self.checked_add(rhs)
    }
    #[inline]
    fn checked_sub_part(self, rhs: Self) -> Option<Self> {
        self.checked_sub(rhs)
    }
    #[inline]
    fn checked_mul_part(self, rhs: Self) -> Option<Self> {
        self.checked_mul(rhs)
    }
    #[inline]
    fn checked_neg_part(self) -> Option<Self> {
        self.checked_neg()
    }
    fn checked_dot_part(a: Self, b: Self, c: Self, d: Self, subtract: bool) -> Option<Self> {
        let sum = Wide::dot(
            Wide::product(false, a, b),
            Wide::product(false, c, d),
            subtract,
        )?;
        (sum.high == 0 && (!sum.negative || sum.low == 0)).then_some(sum.low)
    }
}

macro_rules! checked_part {
    ($wide:ty: $($t:ty),*) => {$(
        impl CheckedPart for $t {
            /// Exact in 128 bits: each product of two parts of at most 64
            /// bits fits, and a sum that does not fit cannot fit `Self`.
            #[inline]
            #[allow(clippy::cast_lossless)]
            fn checked_dot_part(a: Self, b: Self, c: Self, d: Self, subtract: bool) -> Option<Self> {
                let left = a as $wide * b as $wide;
                let right = c as $wide * d as $wide;
                let sum = if subtract {
                    left.checked_sub(right)?
                } else {
                    left.checked_add(right)?
                };
                Self::try_from(sum).ok()
            }
            #[inline]
            fn checked_add_part(self, rhs: Self) -> Option<Self> {
                self.checked_add(rhs)
            }
            #[inline]
            fn checked_sub_part(self, rhs: Self) -> Option<Self> {
                self.checked_sub(rhs)
            }
            #[inline]
            fn checked_mul_part(self, rhs: Self) -> Option<Self> {
                self.checked_mul(rhs)
            }
            #[inline]
            fn checked_neg_part(self) -> Option<Self> {
                self.checked_neg()
            }
        }
    )*};
}

checked_part!(i128: i8, i16, i32, i64, isize);
checked_part!(u128: u8, u16, u32, u64, usize);

impl CheckedPart for Decimal {
    #[inline]
    fn checked_add_part(self, rhs: Self) -> Option<Self> {
        self.checked_add(rhs)
    }
    #[inline]
    fn checked_sub_part(self, rhs: Self) -> Option<Self> {
        self.checked_sub(rhs)
    }
    #[inline]
    fn checked_mul_part(self, rhs: Self) -> Option<Self> {
        self.checked_mul(rhs)
    }
    /// Never fails: the range of a `Decimal` is symmetric.
    #[inline]
    fn checked_neg_part(self) -> Option<Self> {
        Some(-self)
    }
}

impl<T: CheckedPart> Complex<T> {
    /// `self + rhs`, or `None` when a part overflows (for `Decimal`: leaves
    /// the range of 38 digits).
    ///
    /// ```
    /// use blazingly_json::Complex;
    ///
    /// assert_eq!(Complex::new(1, 2).checked_add(Complex::new(3, 4)), Some(Complex::new(4, 6)));
    /// assert_eq!(Complex::new(i32::MAX, 0).checked_add(Complex::new(1, 0)), None);
    /// ```
    #[inline]
    #[must_use]
    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            self.re.checked_add_part(rhs.re)?,
            self.im.checked_add_part(rhs.im)?,
        ))
    }

    /// `self - rhs`, or `None` when a part overflows.
    #[inline]
    #[must_use]
    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            self.re.checked_sub_part(rhs.re)?,
            self.im.checked_sub_part(rhs.im)?,
        ))
    }

    /// `self * rhs`, or `None` when a part of the product does not fit `T`.
    /// For the integers that is the only failure: the parts `ac − bd` and
    /// `ad + bc` are computed exactly, so an intermediate product that would
    /// overflow `T` on its own does not fail a result that fits. For
    /// `Decimal`, each product also has to fit 38 digits.
    ///
    /// ```
    /// use blazingly_json::Complex;
    ///
    /// assert_eq!(Complex::new(3, 4).checked_mul(Complex::new(3, -4)), Some(Complex::new(25, 0)));
    /// assert_eq!(Complex::new(1_u8, 16).checked_mul(Complex::new(1, 16)), None);
    /// ```
    #[must_use]
    pub fn checked_mul(self, rhs: Self) -> Option<Self> {
        Some(Self::new(
            T::checked_dot_part(self.re, rhs.re, self.im, rhs.im, true)?,
            T::checked_dot_part(self.re, rhs.im, self.im, rhs.re, false)?,
        ))
    }

    /// `-self`, or `None` when a part overflows (the minimum of a signed
    /// type, any nonzero part of an unsigned one; never for `Decimal`).
    #[inline]
    #[must_use]
    pub fn checked_neg(self) -> Option<Self> {
        Some(Self::new(
            self.re.checked_neg_part()?,
            self.im.checked_neg_part()?,
        ))
    }

    /// `re² + im²`, exactly, or `None` when it does not fit `T`.
    #[inline]
    #[must_use]
    pub fn checked_norm_sqr(self) -> Option<T> {
        T::checked_dot_part(self.re, self.re, self.im, self.im, false)
    }
}

impl Complex<Decimal> {
    /// `self / rhs`, each part rounded once to `scale` fraction digits with
    /// `mode`: the numerators `ac + bd` and `bc − ad` and the denominator
    /// `c² + d²` are exact, and only the two quotients round. `None` when
    /// `rhs` is zero or an intermediate leaves the range of a `Decimal`.
    ///
    /// ```
    /// use blazingly_json::{Complex, Decimal, RoundingMode};
    ///
    /// let d = |s: &str| s.parse::<Decimal>().unwrap();
    /// let z = Complex::new(d("1"), d("2"));
    /// let w = Complex::new(d("3"), d("4"));
    /// let q = z.checked_div_round(w, 2, RoundingMode::HalfEven).unwrap();
    /// assert_eq!(q.to_string(), "0.44+0.08i"); // (11 + 2i) / 25
    /// ```
    #[must_use]
    pub fn checked_div_round(self, rhs: Self, scale: u32, mode: RoundingMode) -> Option<Self> {
        let (a, b, c, d) = (self.re, self.im, rhs.re, rhs.im);
        let den = c.checked_mul(c)?.checked_add(d.checked_mul(d)?)?;
        let re = a.checked_mul(c)?.checked_add(b.checked_mul(d)?)?;
        let im = b.checked_mul(c)?.checked_sub(a.checked_mul(d)?)?;
        Some(Self::new(
            re.checked_div_round(den, scale, mode)?,
            im.checked_div_round(den, scale, mode)?,
        ))
    }
}
