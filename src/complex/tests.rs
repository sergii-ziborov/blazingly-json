//! Internal checks: the packed-number path of `f32` parts agrees with the
//! full parser, and the text grammar's corners.
#![allow(clippy::float_cmp, clippy::excessive_precision)]

use super::part::FloatPart;
use super::Complex;
use crate::prelude::*;

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// `±mantissa × 10^-fraction` rounded by the fast paths (or the text
/// fallback) equals the full parser on the same text, for both widths.
#[test]
fn packed_parts_match_the_parser() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for _ in 0..200_000 {
        let digits = 1 + rng.next() % 19;
        let mantissa = rng.next() % 10_u64.pow(u32::try_from(digits).unwrap());
        let fraction = u32::try_from(rng.next() % 39).unwrap();
        let negative = rng.next() % 2 == 0;
        let text = if fraction == 0 {
            format!("{}{mantissa}", if negative { "-" } else { "" })
        } else {
            format!("{}{mantissa}e-{fraction}", if negative { "-" } else { "" })
        };
        let exp10 = -i64::from(fraction);
        let f32_full = <f32 as FloatPart>::parse_token(text.as_bytes()).unwrap();
        let f32_fast = <f32 as FloatPart>::from_parts(negative, mantissa, exp10)
            .or_else(|| super::part::from_plain_text::<f32>(negative, mantissa, fraction))
            .unwrap();
        assert_eq!(f32_full.to_bits(), f32_fast.to_bits(), "{text}");
        assert_eq!(f32_full, text.parse::<f32>().unwrap(), "{text}");
        let f64_full = <f64 as FloatPart>::parse_token(text.as_bytes()).unwrap();
        let f64_fast = <f64 as FloatPart>::from_parts(negative, mantissa, exp10)
            .or_else(|| super::part::from_plain_text::<f64>(negative, mantissa, fraction))
            .unwrap();
        assert_eq!(f64_full.to_bits(), f64_fast.to_bits(), "{text}");
    }
}

#[test]
fn plain_text_fallback_writes_valid_tokens() {
    for (negative, mantissa, fraction, expected) in [
        (false, 0, 0, 0.0_f64),
        (true, 0, 3, -0.0),
        (false, 15, 1, 1.5),
        (
            true,
            9_999_999_999_999_999_999,
            38,
            -9.999_999_999_999_999_999e-20,
        ),
    ] {
        let value = super::part::from_plain_text::<f64>(negative, mantissa, fraction).unwrap();
        assert_eq!(value.to_bits(), expected.to_bits());
    }
}

#[test]
fn f32_parts_through_this_crates_deserializer_are_rounded_once() {
    // Every shape that reaches the shared private name: the packed common
    // shape, a token with an exponent, more than 19 digits, a word.
    let rows: &[&str] = &[
        "0.1",
        "-0",
        "16777217",
        "1.0000000596046447753906250001",
        "3.4028235e38",
        "1e-45",
        "7.006492321624085354618647916449580656401309709382578858785341419448955413429303e-46",
        "123456789012345678901234567890",
    ];
    for text in rows {
        let json = format!("[{text},{text}]");
        let z: Complex<f32> = crate::from_str(&json).unwrap();
        let expected: f32 = text.parse().unwrap();
        assert_eq!(z.re.to_bits(), expected.to_bits(), "{text}");
        assert_eq!(z.im.to_bits(), expected.to_bits(), "{text}");
    }
}
