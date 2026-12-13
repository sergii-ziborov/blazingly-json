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

/// Whether the word-at-a-time reader of [`scan_plain`] is used: where 64-bit
/// arithmetic is cheap. On the 32-bit microcontrollers this crate is built
/// small for it would cost about a kilobyte of flash, so no token takes it
/// there and the compiler drops it.
const FAST_READ: bool = cfg!(any(target_pointer_width = "64", target_arch = "wasm32"));

/// A number token of the common shape, read by [`scan_plain`].
pub(crate) struct Plain {
    pub(crate) negative: bool,
    /// All the digits as an integer (at most 19 of them).
    pub(crate) mantissa: u64,
    /// The number of fraction digits.
    pub(crate) fraction: u32,
    /// The length of the token in bytes.
    pub(crate) len: usize,
}

/// The marker of a [`Plain`] packed into a `u128`, the top bit.
const PACKED: u128 = 1 << 127;

/// A fixed 56-bit tag in the bits a packed number does not use, so that a stray
/// `u128` that a foreign deserializer hands over (`(1 << 127) | 5`) is not taken
/// for a number this crate read.
const TAG: u128 = 0x1a_2b3c_4d5e_6f70 << 70;
const TAG_MASK: u128 = ((1 << 56) - 1) << 70;

impl Plain {
    /// The value, whole, as a `u128`: the marker, the sign, the number of fraction
    /// digits and the digits. How a deserializer that has read a token hands the
    /// number to the visitor without the visitor reading the text again.
    pub(crate) fn pack(&self) -> u128 {
        PACKED
            | TAG
            | (u128::from(self.negative) << 126)
            | (u128::from(self.fraction) << 64)
            | u128::from(self.mantissa)
    }
}

impl Decimal {
    /// The number [`Plain::pack`] made, or `None` for a `u128` that it did not
    /// make (a different marker or tag, a scale above 38).
    pub(crate) fn from_packed(packed: u128) -> Option<Self> {
        let fraction = (packed >> 64) & 0x3f;
        if packed & PACKED == 0 || packed & TAG_MASK != TAG || fraction > u128::from(MAX_SCALE) {
            return None;
        }
        #[allow(clippy::cast_possible_truncation)]
        Some(Self::from_u64_parts(
            packed >> 126 & 1 == 1,
            packed as u64,
            fraction as u32,
        ))
    }
}

/// The run of at most eight ASCII digits that starts at `at`: its value and
/// its length (0 if there is none). `None` if fewer than eight bytes follow
/// `at`.
///
/// One unaligned load and a few word operations, with no loop over the digits.
#[inline]
#[allow(clippy::cast_possible_truncation)]
fn run8(bytes: &[u8], at: usize) -> Option<(u64, usize)> {
    let word = u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?);
    let digits = word ^ 0x3030_3030_3030_3030;
    // High bit of a byte set <=> that byte is not a digit value (>= 10).
    let non_digits = (digits.wrapping_add(0x7676_7676_7676_7676) | digits) & 0x8080_8080_8080_8080;
    let len = (non_digits.trailing_zeros() / 8) as usize;
    if len == 0 {
        return Some((0, 0));
    }
    Some((
        crate::float::parse_eight_digits(digits << (8 * (8 - len))),
        len,
    ))
}

/// Reads `-? (0 | [1-9][0-9]*) (\.[0-9]+)?` of at most 19 digits at the start of
/// `bytes`, whatever follows it: nearly every amount. `None` for anything else
/// (an exponent, a leading zero, more digits, no digits, a bare `-` or `.`, or
/// fewer than 8 bytes after a run of digits), which the digit-at-a-time reader
/// then reads or refuses with the error it has always given.
///
/// The digits are folded eight at a time, so the cost does not depend on how
/// many there are, and a token in a short slice is read from a padded copy.
#[allow(clippy::cast_possible_truncation)]
#[inline]
pub(crate) fn scan_plain(bytes: &[u8]) -> Option<Plain> {
    if !FAST_READ {
        return None;
    }
    if bytes.len() >= PAD {
        scan_wide(bytes)
    } else {
        scan_short(bytes)
    }
}

/// The longest read of [`scan_wide`]: a sign, 16 digits, `.`, 8 digits and one
/// more.
const PAD: usize = 32;

/// [`scan_plain`] for a slice of fewer than 32 bytes: a token that ends the
/// input, or text on its own. Read from a padded copy.
#[inline(never)]
fn scan_short(bytes: &[u8]) -> Option<Plain> {
    let mut padded = [0_u8; PAD];
    padded[..bytes.len()].copy_from_slice(bytes);
    scan_wide(&padded)
}

/// [`scan_plain`] for a slice of at least 32 bytes.
#[inline(always)]
#[allow(clippy::cast_possible_truncation, clippy::inline_always)]
fn scan_wide(bytes: &[u8]) -> Option<Plain> {
    let negative = bytes[0] == b'-';
    let start = usize::from(negative);
    let (mut integer, mut integer_len) = run8(bytes, start)?;
    if integer_len == 8 && bytes[start + 8].is_ascii_digit() {
        let (more, more_len) = run8(bytes, start + 8)?;
        integer = integer * POW10[more_len] as u64 + more;
        integer_len += more_len;
        if more_len == 8 {
            return None;
        }
    }
    // No digit, or a leading zero followed by another digit.
    if integer_len == 0 || (integer_len > 1 && bytes[start] == b'0') {
        return None;
    }
    let mut at = start + integer_len;
    let mut mantissa = integer;
    let mut fraction = 0;
    if bytes[at] == b'.' {
        let (mut digits, mut digits_len) = run8(bytes, at + 1)?;
        if digits_len == 8 && bytes[at + 9].is_ascii_digit() {
            let (more, more_len) = run8(bytes, at + 9)?;
            digits = digits * POW10[more_len] as u64 + more;
            digits_len += more_len;
            if more_len == 8 {
                return None;
            }
        }
        if digits_len == 0 || integer_len + digits_len > 19 {
            return None;
        }
        mantissa = integer * POW10[digits_len] as u64 + digits;
        fraction = digits_len;
        at += 1 + digits_len;
    }
    if matches!(bytes[at], b'e' | b'E') {
        return None;
    }
    Some(Plain {
        negative,
        mantissa,
        fraction: fraction as u32,
        len: at,
    })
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
        // The common shape is read a word at a time; everything else, errors
        // included, by the digit-at-a-time reader below.
        match Self::from_plain(text) {
            Some(value) => Ok(value),
            None => Self::from_json_number_exact(text),
        }
    }

    /// `text` as a whole when it has the common shape (see [`scan_plain`]): no
    /// exponent, at most 19 digits. `None` for anything else, which is not
    /// necessarily an error.
    #[inline]
    pub(crate) fn from_plain(text: &[u8]) -> Option<Self> {
        let plain = scan_plain(text)?;
        (plain.len == text.len())
            .then(|| Self::from_u64_parts(plain.negative, plain.mantissa, plain.fraction))
    }

    /// [`from_json_number`](Self::from_json_number) one digit at a time, in 128 bits.
    pub(super) fn from_json_number_exact(text: &[u8]) -> Result<Self, DecimalError> {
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

/// The sign, digits and number of fraction digits of a number [`Plain::pack`]
/// made, or `None` for a `u128` that it did not make: how a `Complex<f32>`
/// part, which shares `Decimal`'s private newtype name, reads the number
/// without its text.
pub(crate) fn unpack_plain(packed: u128) -> Option<(bool, u64, u32)> {
    let fraction = (packed >> 64) & 0x3f;
    if packed & PACKED == 0 || packed & TAG_MASK != TAG || fraction > u128::from(MAX_SCALE) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    Some((packed >> 126 & 1 == 1, packed as u64, fraction as u32))
}
