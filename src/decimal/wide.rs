//! A 256-bit unsigned integer, just enough for the exact products, the
//! alignment of two 38-digit operands, the long division and the order-free
//! sum behind [`Decimal`](super::Decimal). Private; every loop is bounded by
//! 256 steps and nothing allocates.

/// `hi * 2^128 + lo`. The derived order compares `hi` first, then `lo`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct U256 {
    pub(super) hi: u128,
    pub(super) lo: u128,
}

const LOW64: u128 = u64::MAX as u128;

impl U256 {
    pub(super) const ZERO: Self = Self { hi: 0, lo: 0 };

    pub(super) const fn from_u128(value: u128) -> Self {
        Self { hi: 0, lo: value }
    }

    /// The full 256-bit product of two 128-bit numbers (schoolbook on 64-bit
    /// halves; no partial product overflows a `u128`).
    pub(super) const fn mul(a: u128, b: u128) -> Self {
        let (a1, a0) = (a >> 64, a & LOW64);
        let (b1, b0) = (b >> 64, b & LOW64);
        let p00 = a0 * b0;
        let p01 = a0 * b1;
        let p10 = a1 * b0;
        let p11 = a1 * b1;
        let mid = (p00 >> 64) + (p01 & LOW64) + (p10 & LOW64);
        let lo = (p00 & LOW64) | (mid << 64);
        let hi = p11 + (p01 >> 64) + (p10 >> 64) + (mid >> 64);
        Self { hi, lo }
    }

    /// `10^k` for `k <= 76` (`10^76 < 2^253`).
    pub(super) fn pow10(k: u32) -> Self {
        if k <= 38 {
            Self::from_u128(super::POW10[k as usize])
        } else {
            Self::mul(super::POW10[38], super::POW10[(k - 38).min(38) as usize])
        }
    }

    pub(super) const fn to_u128(self) -> Option<u128> {
        if self.hi == 0 {
            Some(self.lo)
        } else {
            None
        }
    }

    pub(super) const fn is_zero(self) -> bool {
        self.hi == 0 && self.lo == 0
    }

    pub(super) const fn overflowing_add(self, other: Self) -> (Self, bool) {
        let (lo, c0) = self.lo.overflowing_add(other.lo);
        let (hi, c1) = self.hi.overflowing_add(other.hi);
        let (hi, c2) = hi.overflowing_add(c0 as u128);
        (Self { hi, lo }, c1 | c2)
    }

    /// `self - other` modulo 2^256, and whether it borrowed.
    pub(super) const fn overflowing_sub(self, other: Self) -> (Self, bool) {
        let (lo, b0) = self.lo.overflowing_sub(other.lo);
        let (hi, b1) = self.hi.overflowing_sub(other.hi);
        let (hi, b2) = hi.overflowing_sub(b0 as u128);
        (Self { hi, lo }, b1 | b2)
    }

    pub(super) fn checked_add(self, other: Self) -> Option<Self> {
        let (sum, carry) = self.overflowing_add(other);
        (!carry).then_some(sum)
    }

    /// `self - other`, which must not be negative.
    pub(super) fn sub(self, other: Self) -> Self {
        self.overflowing_sub(other).0
    }

    /// Number of significant bits (0 for zero).
    const fn bit_len(self) -> u32 {
        if self.hi != 0 {
            256 - self.hi.leading_zeros()
        } else {
            128 - self.lo.leading_zeros()
        }
    }

    /// `self << n` for `n < 256` (bits shifted out are dropped).
    const fn shl(self, n: u32) -> Self {
        if n == 0 {
            self
        } else if n >= 128 {
            Self {
                hi: self.lo << (n - 128),
                lo: 0,
            }
        } else {
            Self {
                hi: (self.hi << n) | (self.lo >> (128 - n)),
                lo: self.lo << n,
            }
        }
    }

    const fn shr1(self) -> Self {
        Self {
            hi: self.hi >> 1,
            lo: (self.lo >> 1) | (self.hi << 127),
        }
    }

    /// Quotient and remainder. `divisor` must not be zero.
    ///
    /// Restoring shift-subtract division over only the
    /// `bit_len(self) - bit_len(divisor) + 1` quotient bits, so the usual
    /// money-sized case is a handful of steps; at most 256 in the worst case.
    pub(super) fn divrem(self, divisor: Self) -> (Self, Self) {
        if self.hi == 0 && divisor.hi == 0 {
            return (
                Self::from_u128(self.lo / divisor.lo),
                Self::from_u128(self.lo % divisor.lo),
            );
        }
        if self < divisor {
            return (Self::ZERO, self);
        }
        let shift = self.bit_len() - divisor.bit_len();
        let mut shifted = divisor.shl(shift);
        let mut rem = self;
        let mut quotient = Self::ZERO;
        let mut index = shift + 1;
        while index > 0 {
            index -= 1;
            if rem >= shifted {
                rem = rem.sub(shifted);
                if index >= 128 {
                    quotient.hi |= 1 << (index - 128);
                } else {
                    quotient.lo |= 1 << index;
                }
            }
            shifted = shifted.shr1();
        }
        (quotient, rem)
    }
}

/// A signed running total of [`U256`] magnitudes that cannot overflow in any
/// realistic input: `top * 2^256 + low` with `top` a signed `i128` counter of
/// the carries and borrows out of `low`.
#[derive(Clone, Copy)]
pub(super) struct Accumulator {
    low: U256,
    top: i128,
}

impl Accumulator {
    pub(super) const fn new() -> Self {
        Self {
            low: U256::ZERO,
            top: 0,
        }
    }

    pub(super) fn add(&mut self, value: U256, negative: bool) {
        if negative {
            let (low, borrow) = self.low.overflowing_sub(value);
            self.low = low;
            self.top -= i128::from(borrow);
        } else {
            let (low, carry) = self.low.overflowing_add(value);
            self.low = low;
            self.top += i128::from(carry);
        }
    }

    /// The total as a sign and a magnitude, or `None` when the magnitude does
    /// not fit 256 bits.
    pub(super) fn finish(self) -> Option<(bool, U256)> {
        match self.top {
            0 => Some((false, self.low)),
            -1 => {
                // total = low - 2^256: its magnitude is 2^256 - low.
                if self.low.is_zero() {
                    None
                } else {
                    Some((true, U256::ZERO.overflowing_sub(self.low).0))
                }
            }
            _ => None,
        }
    }
}
