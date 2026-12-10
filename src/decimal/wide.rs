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

    /// The four 64-bit limbs, least significant first.
    const fn limbs(self) -> [u64; 4] {
        [
            self.lo as u64,
            (self.lo >> 64) as u64,
            self.hi as u64,
            (self.hi >> 64) as u64,
        ]
    }

    const fn from_limbs(limbs: [u64; 4]) -> Self {
        Self {
            hi: ((limbs[3] as u128) << 64) | limbs[2] as u128,
            lo: ((limbs[1] as u128) << 64) | limbs[0] as u128,
        }
    }

    /// Quotient and remainder. `divisor` must not be zero.
    ///
    /// A value that fits 128 bits (the usual money-sized case) is a plain
    /// division. Otherwise a restoring shift-subtract division over 64-bit
    /// limbs, at most 256 steps: small in flash, and only the rare large
    /// products and quotients take it.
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
        let (num, den) = (self.limbs(), divisor.limbs());
        let mut quotient = [0_u64; 4];
        let mut rem = [0_u64; 4];
        let mut index = if self.hi == 0 {
            128 - self.lo.leading_zeros()
        } else {
            256 - self.hi.leading_zeros()
        };
        while index > 0 {
            index -= 1;
            // rem = rem << 1 | the next bit of the dividend.
            let mut carry = (num[(index / 64) as usize] >> (index % 64)) & 1;
            for limb in &mut rem {
                let next = *limb >> 63;
                *limb = (*limb << 1) | carry;
                carry = next;
            }
            // rem >= den: a bit shifted out of 256 bits means yes, else compare
            // from the top limb.
            let mut at_least = true;
            for at in (0..4).rev() {
                if rem[at] != den[at] {
                    at_least = rem[at] > den[at];
                    break;
                }
            }
            if at_least || carry != 0 {
                let mut borrow = false;
                for at in 0..4 {
                    let (diff, b0) = rem[at].overflowing_sub(den[at]);
                    let (diff, b1) = diff.overflowing_sub(u64::from(borrow));
                    rem[at] = diff;
                    borrow = b0 | b1;
                }
                quotient[(index / 64) as usize] |= 1 << (index % 64);
            }
        }
        (Self::from_limbs(quotient), Self::from_limbs(rem))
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
