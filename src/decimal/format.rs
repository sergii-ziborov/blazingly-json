//! Plain-notation text of a [`Decimal`]: a stack buffer and `Display`.

use core::fmt::{self, Alignment, Write};
use core::ops::Deref;

use super::{Decimal, RoundingMode};

/// The longest text of a [`Decimal`]: a sign, `0.` and 38 digits.
const MAX_TEXT: usize = 41;

/// The text of a [`Decimal`] in plain notation (never an exponent), held in a
/// 41-byte stack buffer. Made by [`Decimal::to_text`]; it dereferences to
/// `str`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct DecimalText {
    bytes: [u8; MAX_TEXT],
    len: u8,
}

impl DecimalText {
    /// The text, for example `-0.0150`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // The buffer holds ASCII only; the fallback is unreachable.
        core::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or("")
    }
}

impl Deref for DecimalText {
    type Target = str;

    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl AsRef<str> for DecimalText {
    fn as_ref(&self) -> &str {
        self.as_str()
    }
}

impl fmt::Display for DecimalText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.pad(self.as_str())
    }
}

impl fmt::Debug for DecimalText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

struct Cursor {
    bytes: [u8; MAX_TEXT],
    len: usize,
}

impl Cursor {
    fn put(&mut self, part: &[u8]) {
        self.bytes[self.len..self.len + part.len()].copy_from_slice(part);
        self.len += part.len();
    }
}

impl Decimal {
    /// The plain-notation text with the exact scale (`19.90`, `-0.0150`, `100`),
    /// in a stack buffer: this call never allocates. (The crate as a whole still
    /// needs the `alloc` feature and a global allocator in a `no_std` binary.)
    ///
    /// This is the text [`Display`](fmt::Display) prints without flags and
    /// that [`FromStr`](core::str::FromStr) reads back to an identical value
    /// ([`is_identical`](Self::is_identical)).
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Decimal;
    ///
    /// let amount = Decimal::new(-15, 4).unwrap();
    /// assert_eq!(&*amount.to_text(), "-0.0015");
    /// ```
    #[must_use]
    pub fn to_text(self) -> DecimalText {
        let mut digits = itoa::Buffer::new();
        let digits = digits.format(self.mag()).as_bytes();
        let scale = self.scale() as usize;
        let mut out = Cursor {
            bytes: [0; MAX_TEXT],
            len: 0,
        };
        if self.is_negative() {
            out.put(b"-");
        }
        if scale == 0 {
            out.put(digits);
        } else if digits.len() > scale {
            let point = digits.len() - scale;
            out.put(&digits[..point]);
            out.put(b".");
            out.put(&digits[point..]);
        } else {
            out.put(b"0.");
            for _ in digits.len()..scale {
                out.put(b"0");
            }
            out.put(digits);
        }
        DecimalText {
            bytes: out.bytes,
            // At most 41 by construction.
            len: u8::try_from(out.len).unwrap_or(0),
        }
    }
}

impl fmt::Display for Decimal {
    /// Plain notation with the exact scale, honouring width, fill, alignment,
    /// the `+` and `0` flags and the precision.
    ///
    /// A precision larger than the scale pads with zeros (`{:.4}` of `1.5` is
    /// `1.5000`); a smaller one rounds half to even, like `f64`'s formatting
    /// (`{:.1}` of `1.25` is `1.2`). Use [`round_dp`](Decimal::round_dp) to
    /// pick another mode. Rounding to zero never prints a minus sign, as there
    /// is no negative zero.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = *self;
        let mut extra = 0_usize;
        if let Some(precision) = f.precision() {
            if precision < shown.scale() as usize {
                shown = shown.round_dp(precision as u32, RoundingMode::HalfEven);
            } else {
                extra = precision - shown.scale() as usize;
            }
        }
        let text = shown.to_text();
        let text = text.as_str();
        let (sign, body) = match text.strip_prefix('-') {
            Some(body) => ("-", body),
            None if f.sign_plus() => ("+", text),
            None => ("", text),
        };
        // A precision that adds digits to a whole number also adds the point.
        let point = usize::from(extra > 0 && shown.scale() == 0);
        let total = sign.len() + body.len() + point + extra;
        let padding = f.width().map_or(0, |width| width.saturating_sub(total));
        let fill = f.fill();
        let (before, after) = if f.sign_aware_zero_pad() {
            f.write_str(sign)?;
            write_repeated(f, '0', padding)?;
            (0, 0)
        } else {
            match f.align() {
                Some(Alignment::Left) => (0, padding),
                Some(Alignment::Center) => (padding / 2, padding - padding / 2),
                Some(Alignment::Right) | None => (padding, 0),
            }
        };
        if !f.sign_aware_zero_pad() {
            write_repeated(f, fill, before)?;
            f.write_str(sign)?;
        }
        f.write_str(body)?;
        if point == 1 {
            f.write_char('.')?;
        }
        write_repeated(f, '0', extra)?;
        write_repeated(f, fill, after)
    }
}

fn write_repeated(f: &mut fmt::Formatter<'_>, ch: char, count: usize) -> fmt::Result {
    for _ in 0..count {
        f.write_char(ch)?;
    }
    Ok(())
}

impl fmt::Debug for Decimal {
    /// The same text as [`Display`](fmt::Display).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}
