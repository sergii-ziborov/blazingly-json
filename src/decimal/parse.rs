//! The JSON number grammar into a [`Decimal`]: one pass over the bytes, no
//! allocation and no loop whose length depends on the value of the exponent.

use super::{Decimal, DecimalError, DecimalErrorKind, MAX_MAG, MAX_SCALE, POW10};

#[inline]
fn push_digit(mag: &mut u128, over: &mut bool, digit: u8) {
    // `mag * 10 + digit <= MAX_MAG` exactly when `mag <= MAX_MAG / 10`, since
    // MAX_MAG is 38 nines. Shifts and adds keep 128-bit multiplication out.
    if *mag <= MAX_MAG / 10 {
        *mag = (*mag << 3) + (*mag << 1) + u128::from(digit - b'0');
    } else {
        *over = true;
    }
}

const fn syntax() -> DecimalError {
    DecimalError::new(DecimalErrorKind::Syntax)
}

const fn out_of_range() -> DecimalError {
    DecimalError::new(DecimalErrorKind::OutOfRange)
}

impl Decimal {
    /// Parses exactly one JSON number token, such as `19.90`, `-0.5` or
    /// `1.50e-2`, keeping every digit and the scale as written.
    ///
    /// The grammar is the JSON one: `-? (0 | [1-9][0-9]*) (\.[0-9]+)?
    /// ([eE][+-]?[0-9]+)?`. No `+` sign, no whitespace, no `.5`, `5.` or `1_000`,
    /// and no `NaN` or `Infinity`.
    ///
    /// The scale is the number of fraction digits minus the exponent. A
    /// negative result is applied to the digits (`1.5e2` is `150` at scale 0,
    /// `1e3` is `1000`); a scale above 38 is out of range even for zero
    /// (`0e-50`), and so is a value of more than 38 digits, trailing zeros
    /// included. `-0`, `-0.00` and `-0e5` are zero (there is no negative zero)
    /// and keep the scale they were written with.
    ///
    /// The work is linear in `text.len()` and never allocates; the exponent
    /// saturates instead of being counted, so `1e999999999` is an immediate
    /// [`OutOfRange`](DecimalErrorKind::OutOfRange) error.
    ///
    /// # Errors
    ///
    /// [`Syntax`](DecimalErrorKind::Syntax) when `text` is not exactly a JSON
    /// number, [`OutOfRange`](DecimalErrorKind::OutOfRange) when it does not fit.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let price = Decimal::from_json_number(b"19.90")?;
    /// assert_eq!((price.mantissa(), price.scale()), (1990, 2));
    /// assert_eq!(Decimal::from_json_number(b"1.50e-2")?.to_string(), "0.0150");
    /// assert!(Decimal::from_json_number(b"+1").is_err());
    /// assert!(Decimal::from_json_number(b"1e999999999").is_err());
    /// # Ok::<(), blazingly_json::DecimalError>(())
    /// ```
    pub fn from_json_number(text: &[u8]) -> Result<Self, DecimalError> {
        let mut index = 0;
        let negative = text.first() == Some(&b'-');
        if negative {
            index = 1;
        }
        let mut mag: u128 = 0;
        let mut over = false;
        match text.get(index) {
            Some(b'0') => {
                index += 1;
                if text.get(index).is_some_and(u8::is_ascii_digit) {
                    return Err(syntax());
                }
            }
            Some(b'1'..=b'9') => {
                while let Some(&digit @ b'0'..=b'9') = text.get(index) {
                    push_digit(&mut mag, &mut over, digit);
                    index += 1;
                }
            }
            _ => return Err(syntax()),
        }
        let mut fraction: usize = 0;
        if text.get(index) == Some(&b'.') {
            index += 1;
            let start = index;
            while let Some(&digit @ b'0'..=b'9') = text.get(index) {
                push_digit(&mut mag, &mut over, digit);
                index += 1;
            }
            fraction = index - start;
            if fraction == 0 {
                return Err(syntax());
            }
        }
        let mut exponent: i64 = 0;
        if matches!(text.get(index), Some(b'e' | b'E')) {
            index += 1;
            let exponent_negative = match text.get(index) {
                Some(b'-') => {
                    index += 1;
                    true
                }
                Some(b'+') => {
                    index += 1;
                    false
                }
                _ => false,
            };
            let start = index;
            while let Some(&digit @ b'0'..=b'9') = text.get(index) {
                exponent = exponent
                    .saturating_mul(10)
                    .saturating_add(i64::from(digit - b'0'));
                index += 1;
            }
            if index == start {
                return Err(syntax());
            }
            if exponent_negative {
                exponent = -exponent;
            }
        }
        if index != text.len() {
            return Err(syntax());
        }
        if over {
            return Err(out_of_range());
        }
        // `fraction <= isize::MAX < i64::MAX`, so the saturating subtraction
        // classifies every huge exponent correctly.
        let fraction = i64::try_from(fraction).unwrap_or(i64::MAX);
        let scale = fraction.saturating_sub(exponent);
        if scale < 0 {
            if mag == 0 {
                return Ok(Self::ZERO);
            }
            let shift = scale.unsigned_abs();
            if shift > 38 {
                return Err(out_of_range());
            }
            let mag = mag
                .checked_mul(POW10[shift as usize])
                .filter(|m| *m <= MAX_MAG)
                .ok_or_else(out_of_range)?;
            return Ok(Self::from_parts(negative, mag, 0));
        }
        if scale > i64::from(MAX_SCALE) {
            return Err(out_of_range());
        }
        Ok(Self::from_parts(negative, mag, scale as u32))
    }
}

impl core::str::FromStr for Decimal {
    type Err = DecimalError;

    /// Parses a JSON number, see [`Decimal::from_json_number`].
    fn from_str(text: &str) -> Result<Self, DecimalError> {
        Self::from_json_number(text.as_bytes())
    }
}
