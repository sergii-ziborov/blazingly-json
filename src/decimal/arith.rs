//! Checked arithmetic and rounding. Every operation either returns the exact
//! (or once-rounded) result or `None`; nothing panics and nothing wraps.

use core::cmp::Ordering;

use super::wide::{Accumulator, U256};
use super::{Decimal, RoundingMode, MAX_MAG, MAX_SCALE, POW10};

impl Decimal {
    /// `mag` with the sign, if it is within 38 digits.
    fn finish(negative: bool, mag: u128, scale: u32) -> Option<Self> {
        (mag <= MAX_MAG).then(|| Self::from_parts(negative, mag, scale))
    }

    /// The exact sum, at scale `max(self.scale(), rhs.scale())`; `None` exactly
    /// when that sum needs more than 38 digits.
    ///
    /// The operands are aligned in 256 bits when needed, so an overflow in the
    /// alignment alone never turns a representable sum into `None`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let a: Decimal = "19.99".parse()?;
    /// let b: Decimal = "0.1".parse()?;
    /// assert_eq!(a.checked_add(b).unwrap().to_string(), "20.09");
    /// assert_eq!(Decimal::MAX.checked_add(Decimal::ONE), None);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn checked_add(self, rhs: Self) -> Option<Self> {
        let (sa, sb) = (self.scale(), rhs.scale());
        if sa == sb {
            return Self::new(self.mantissa().checked_add(rhs.mantissa())?, sa);
        }
        let scale = sa.max(sb);
        let a = self
            .mantissa()
            .checked_mul(POW10[(scale - sa) as usize] as i128);
        let b = rhs
            .mantissa()
            .checked_mul(POW10[(scale - sb) as usize] as i128);
        match (a, b) {
            (Some(a), Some(b)) => Self::new(a.checked_add(b)?, scale),
            _ => Self::wide_add(self, rhs, scale),
        }
    }

    /// Cold: one operand does not fit 127 bits at the common scale, but the
    /// exact sum may still fit 38 digits.
    #[cold]
    #[inline(never)]
    fn wide_add(a: Self, b: Self, scale: u32) -> Option<Self> {
        let wa = U256::mul(a.mag(), POW10[(scale - a.scale()) as usize]);
        let wb = U256::mul(b.mag(), POW10[(scale - b.scale()) as usize]);
        let (negative, mag) = if a.is_negative() == b.is_negative() {
            (a.is_negative(), wa.checked_add(wb)?)
        } else if wa >= wb {
            (a.is_negative(), wa.sub(wb))
        } else {
            (b.is_negative(), wb.sub(wa))
        };
        Self::finish(negative, mag.to_u128()?, scale)
    }

    /// The exact difference, at scale `max(self.scale(), rhs.scale())`; `None`
    /// exactly when it needs more than 38 digits. See [`checked_add`](Self::checked_add).
    #[must_use]
    pub fn checked_sub(self, rhs: Self) -> Option<Self> {
        self.checked_add(-rhs)
    }

    /// The exact product, at scale `self.scale() + rhs.scale()`; `None` when
    /// that scale is above 38 or the product needs more than 38 digits.
    ///
    /// Two prices with many fraction digits can exceed scale 38 without any
    /// real overflow; [`checked_mul_round`](Self::checked_mul_round) takes the
    /// scale to keep and is the usual choice.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let net: Decimal = "2.50".parse()?;
    /// let rate: Decimal = "0.05".parse()?;
    /// assert_eq!(net.checked_mul(rate).unwrap().to_string(), "0.1250");
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn checked_mul(self, rhs: Self) -> Option<Self> {
        let scale = self.scale() + rhs.scale();
        if scale > MAX_SCALE {
            return None;
        }
        let (a, b) = (self.mag(), rhs.mag());
        let mag = if (a | b) >> 64 == 0 {
            a * b
        } else {
            U256::mul(a, b).to_u128()?
        };
        Self::finish(self.is_negative() != rhs.is_negative(), mag, scale)
    }

    /// The exact product rounded once to `scale` fraction digits with `mode`.
    ///
    /// `None` when `scale` is above 38 or the rounded result needs more than
    /// 38 digits.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, RoundingMode};
    ///
    /// let net: Decimal = "2.50".parse()?;
    /// let vat: Decimal = "0.05".parse()?;
    /// let tax = net.checked_mul_round(vat, 2, RoundingMode::HalfEven).unwrap();
    /// assert_eq!(tax.to_string(), "0.12");
    /// let tax = net.checked_mul_round(vat, 2, RoundingMode::HalfAwayFromZero).unwrap();
    /// assert_eq!(tax.to_string(), "0.13");
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn checked_mul_round(self, rhs: Self, scale: u32, mode: RoundingMode) -> Option<Self> {
        if scale > MAX_SCALE {
            return None;
        }
        let negative = self.is_negative() != rhs.is_negative();
        let product = U256::mul(self.mag(), rhs.mag());
        let from = self.scale() + rhs.scale();
        if scale >= from {
            let up = POW10[(scale - from) as usize];
            return Self::finish(negative, product.to_u128()?.checked_mul(up)?, scale);
        }
        let divisor = U256::pow10(from - scale);
        let (quotient, rem) = product.divrem(divisor);
        let half = rem
            .checked_add(rem)
            .map_or(Ordering::Greater, |twice| twice.cmp(&divisor));
        let quotient = quotient.to_u128()?;
        let up = mode.increments(negative, quotient & 1 == 1, rem.is_zero(), half);
        Self::finish(negative, quotient.saturating_add(u128::from(up)), scale)
    }

    /// The quotient `self / rhs` correctly rounded once to `scale` fraction
    /// digits with `mode`.
    ///
    /// `None` for a zero divisor, a `scale` above 38, or a result of more than
    /// 38 digits. The rounding looks at the exact remainder, never at a
    /// truncated intermediate, so the result is the same for every mode as if
    /// the quotient were computed with unlimited digits and rounded once.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, RoundingMode};
    ///
    /// let total: Decimal = "100.00".parse()?;
    /// let parts: Decimal = "3".parse()?;
    /// let share = total.checked_div_round(parts, 2, RoundingMode::HalfEven).unwrap();
    /// assert_eq!(share.to_string(), "33.33");
    /// assert_eq!(total.checked_div_round(Decimal::ZERO, 2, RoundingMode::HalfEven), None);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn checked_div_round(self, rhs: Self, scale: u32, mode: RoundingMode) -> Option<Self> {
        if rhs.is_zero() || scale > MAX_SCALE {
            return None;
        }
        let negative = self.is_negative() != rhs.is_negative();
        // quotient = N * 10^shift / D with N, D the magnitudes.
        let shift = i64::from(scale) + i64::from(rhs.scale()) - i64::from(self.scale());
        let num = self.mag();
        let den = rhs.mag();
        let (quotient, exact, half) = if shift >= 0 {
            // N * 10^shift can need 380 bits: long division in steps of at
            // most 38 digits, carrying the remainder (< D <= 10^38) between them.
            let mut left = shift as u32;
            let mut quo = num / den;
            let mut rem = num % den;
            while left > 0 {
                let step = left.min(38);
                left -= step;
                let power = POW10[step as usize];
                quo = quo.checked_mul(power).filter(|quo| *quo <= MAX_MAG)?;
                let (carry, next) = U256::mul(rem, power).divrem(U256::from_u128(den));
                quo = quo
                    .checked_add(carry.to_u128()?)
                    .filter(|quo| *quo <= MAX_MAG)?;
                rem = next.to_u128()?;
            }
            // rem < den <= 10^38, so 2 * rem fits 128 bits.
            (quo, rem == 0, (rem * 2).cmp(&den))
        } else {
            let wide_den = U256::mul(den, POW10[shift.unsigned_abs() as usize]);
            let (quo, rem) = U256::from_u128(num).divrem(wide_den);
            let half = rem
                .checked_add(rem)
                .map_or(Ordering::Greater, |twice| twice.cmp(&wide_den));
            (quo.to_u128()?, rem.is_zero(), half)
        };
        let odd = quotient & 1 == 1;
        let up = mode.increments(negative, odd, exact, half);
        Self::finish(negative, quotient.saturating_add(u128::from(up)), scale)
    }

    /// The sum of all items, exact, at the largest scale among them (zero at
    /// scale 0 for no items); `None` exactly when the exact total needs more
    /// than 38 digits.
    ///
    /// The total is kept in a wide accumulator, so the result does not depend
    /// on the order of the items: `[MAX, 1, -1]` and `[MAX, -1, 1]` both give
    /// `MAX`, where adding one by one would overflow on the first order.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let items = ["19.99", "0.01", "100.00"].map(|s| s.parse::<Decimal>().unwrap());
    /// assert_eq!(Decimal::checked_sum(items).unwrap().to_string(), "120.00");
    /// ```
    #[must_use]
    pub fn checked_sum<I: IntoIterator<Item = Self>>(items: I) -> Option<Self> {
        let mut total = Accumulator::new();
        let mut scale = 0;
        for item in items {
            let item_scale = item.scale();
            scale = scale.max(item_scale);
            // Aligned to scale 38: below 10^38 * 10^38 < 2^253.
            total.add(
                U256::mul(item.mag(), POW10[(MAX_SCALE - item_scale) as usize]),
                item.is_negative(),
            );
        }
        let (negative, wide) = total.finish()?;
        let (mag, rem) = wide.divrem(U256::from_u128(POW10[(MAX_SCALE - scale) as usize]));
        debug_assert!(rem.is_zero());
        Self::finish(negative, mag.to_u128()?, scale)
    }

    /// Rounds to at most `scale` fraction digits with `mode`; a value that
    /// already has `scale` digits or fewer is returned unchanged (never
    /// padded). Cannot fail: dropping at least one digit adds at most one
    /// back.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, RoundingMode};
    ///
    /// let price: Decimal = "19.995".parse()?;
    /// assert_eq!(price.round_dp(2, RoundingMode::HalfEven).to_string(), "20.00");
    /// assert_eq!(price.round_dp(2, RoundingMode::TowardZero).to_string(), "19.99");
    /// assert_eq!(price.round_dp(5, RoundingMode::HalfEven).to_string(), "19.995");
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn round_dp(self, scale: u32, mode: RoundingMode) -> Self {
        let own = self.scale();
        if scale >= own {
            return self;
        }
        let divisor = POW10[(own - scale) as usize];
        let mag = self.mag();
        let (quotient, rem) = (mag / divisor, mag % divisor);
        let half = rem.cmp(&(divisor - rem));
        let up = mode.increments(self.is_negative(), quotient & 1 == 1, rem == 0, half);
        Self::from_parts(
            self.is_negative(),
            quotient.saturating_add(u128::from(up)),
            scale,
        )
    }

    /// Sets exactly `scale` fraction digits: pads with zeros, or rounds with
    /// `mode` when there are more. `None` when `scale` is above 38 or the
    /// padded value needs more than 38 digits.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, RoundingMode};
    ///
    /// let price: Decimal = "19.9".parse()?;
    /// assert_eq!(price.rescale(2, RoundingMode::HalfEven).unwrap().to_string(), "19.90");
    /// assert_eq!(price.rescale(0, RoundingMode::HalfEven).unwrap().to_string(), "20");
    /// assert_eq!(Decimal::MAX.rescale(1, RoundingMode::HalfEven), None);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn rescale(self, scale: u32, mode: RoundingMode) -> Option<Self> {
        if scale > MAX_SCALE {
            return None;
        }
        let own = self.scale();
        if scale <= own {
            return Some(self.round_dp(scale, mode));
        }
        let mag = self.mag().checked_mul(POW10[(scale - own) as usize])?;
        Self::finish(self.is_negative(), mag, scale)
    }

    /// Sets exactly `scale` fraction digits without rounding: pads with
    /// zeros, or drops trailing zeros; `None` if a non-zero digit would be
    /// lost, the padded value needs more than 38 digits, or `scale` is above
    /// 38. This is Java's `RoundingMode.UNNECESSARY`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let price: Decimal = "19.900".parse()?;
    /// assert_eq!(price.rescale_exact(2).unwrap().to_string(), "19.90");
    /// assert_eq!(price.rescale_exact(0), None);
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn rescale_exact(self, scale: u32) -> Option<Self> {
        if scale > MAX_SCALE {
            return None;
        }
        let own = self.scale();
        if scale >= own {
            return self.rescale(scale, RoundingMode::TowardZero);
        }
        let divisor = POW10[(own - scale) as usize];
        let mag = self.mag();
        (mag % divisor == 0).then(|| Self::from_parts(self.is_negative(), mag / divisor, scale))
    }

    /// The value as a whole number of units at `scale`, such as cents for
    /// scale 2 (what payment APIs like Stripe take), rounded with `mode`.
    /// `None` if `scale` is above 38 or the count does not fit an `i64`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::{Decimal, RoundingMode};
    ///
    /// let price: Decimal = "19.999".parse()?;
    /// assert_eq!(price.to_minor_units(2, RoundingMode::HalfEven), Some(2000));
    /// assert_eq!(price.to_minor_units(2, RoundingMode::TowardZero), Some(1999));
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    #[must_use]
    pub fn to_minor_units(self, scale: u32, mode: RoundingMode) -> Option<i64> {
        i64::try_from(self.rescale(scale, mode)?.mantissa()).ok()
    }
}
