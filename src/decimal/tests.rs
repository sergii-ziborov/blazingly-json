//! Tests of the private parts: the 256-bit helper, the accumulator and the
//! representation. The public behaviour is tested in `tests/decimal*.rs`.

use super::wide::{Accumulator, U256};
use super::{Decimal, MAX_MAG, POW10};
use crate::prelude::{ToString, Vec};
use core::mem::{align_of, size_of};

/// A small deterministic generator (`SplitMix64`); no dependencies.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn u128(&mut self) -> u128 {
        (u128::from(self.next()) << 64) | u128::from(self.next())
    }

    /// A `u128` with a random number of significant bits.
    fn u128_bits(&mut self) -> u128 {
        let bits = self.next() % 129;
        if bits == 0 {
            0
        } else {
            self.u128() >> (128 - bits)
        }
    }

    fn u256(&mut self) -> U256 {
        let bits = self.next() % 257;
        let value = U256 {
            hi: self.u128(),
            lo: self.u128(),
        };
        if bits == 0 {
            U256::ZERO
        } else if bits <= 128 {
            U256 {
                hi: 0,
                lo: value.lo >> (128 - bits),
            }
        } else {
            U256 {
                hi: value.hi >> (256 - bits),
                lo: value.lo,
            }
        }
    }
}

#[test]
fn layout_is_twenty_bytes_with_a_niche() {
    assert_eq!(size_of::<Decimal>(), 20);
    assert_eq!(align_of::<Decimal>(), 4);
    assert_eq!(size_of::<Option<Decimal>>(), 20);
}

#[test]
fn power_table_and_limit() {
    assert_eq!(POW10[0], 1);
    assert_eq!(POW10[19], 10_000_000_000_000_000_000);
    assert_eq!(MAX_MAG, 99_999_999_999_999_999_999_999_999_999_999_999_999);
    assert_eq!(MAX_MAG.to_string().len(), 38);
    // 10^38 fits an i128, so a mantissa never needs more than 127 bits.
    assert!(POW10[38] < i128::MAX as u128);
}

#[test]
fn mantissa_round_trips_through_the_words() {
    let mut rng = Rng(1);
    for _ in 0..10_000 {
        let mag = rng.u128_bits() % (MAX_MAG + 1);
        let negative = rng.next() & 1 == 1;
        let scale = (rng.next() % 39) as u32;
        let mantissa = if negative {
            -(mag as i128)
        } else {
            mag as i128
        };
        let value = Decimal::new(mantissa, scale).unwrap();
        assert_eq!(value.mantissa(), mantissa);
        assert_eq!(value.scale(), scale);
        assert_eq!(value.mag(), mag);
    }
}

#[test]
fn u256_mul_matches_u128_when_it_fits() {
    let mut rng = Rng(2);
    for _ in 0..20_000 {
        let (a, b) = (rng.u128_bits() >> 64, rng.u128_bits() >> 64);
        assert_eq!(U256::mul(a, b).to_u128(), Some(a * b));
    }
    // (2^128 - 1)^2 = 2^256 - 2^129 + 1.
    let square = U256::mul(u128::MAX, u128::MAX);
    assert_eq!((square.hi, square.lo), (u128::MAX - 1, 1));
    assert_eq!(U256::mul(0, u128::MAX), U256::ZERO);
}

#[test]
fn u256_pow10_is_exact() {
    for k in 1..=76_u32 {
        // 10^k = 10 * 10^(k-1), checked on the 128-bit halves.
        let below = U256::pow10(k - 1);
        let ten_lo = U256::mul(below.lo, 10);
        let ten_hi = U256::mul(below.hi, 10);
        assert_eq!(ten_hi.hi, 0);
        let (sum, overflow) = ten_lo.overflowing_add(U256 {
            hi: ten_hi.lo,
            lo: 0,
        });
        assert!(!overflow);
        assert_eq!(sum, U256::pow10(k), "10^{k}");
    }
    assert_eq!(U256::pow10(38).to_u128(), Some(POW10[38]));
}

#[test]
fn u256_divrem_satisfies_the_division_identity() {
    let mut rng = Rng(3);
    let mut checked = 0;
    for _ in 0..40_000 {
        let n = rng.u256();
        let d = rng.u256();
        if d.is_zero() {
            continue;
        }
        let (q, r) = n.divrem(d);
        assert!(r < d, "remainder below divisor");
        // n = q * d + r; q * d < 2^256, so at most one of q.hi and d.hi is set
        // and the cross terms stay below 2^128.
        assert!(q.hi == 0 || d.hi == 0);
        let low = U256::mul(q.lo, d.lo);
        let cross1 = U256::mul(q.lo, d.hi);
        let cross2 = U256::mul(q.hi, d.lo);
        assert_eq!((cross1.hi, cross2.hi), (0, 0));
        let (mid, o1) = U256 {
            hi: cross1.lo,
            lo: 0,
        }
        .overflowing_add(U256 {
            hi: cross2.lo,
            lo: 0,
        });
        let (product, o2) = low.overflowing_add(mid);
        let (back, o3) = product.overflowing_add(r);
        assert!(!o1 && !o2 && !o3);
        assert_eq!(back, n);
        checked += 1;
    }
    assert!(checked > 30_000);
}

#[test]
fn u256_divrem_small_cases() {
    let (q, r) = U256 { hi: 1, lo: 0 }.divrem(U256::from_u128(3));
    // 2^128 = 3 * 113427455640312821154458202477256070485 + 1.
    assert_eq!(
        q.to_u128(),
        Some(113_427_455_640_312_821_154_458_202_477_256_070_485)
    );
    assert_eq!(r.to_u128(), Some(1));
    let (q, r) = U256::from_u128(7).divrem(U256 { hi: 1, lo: 0 });
    assert_eq!((q, r), (U256::ZERO, U256::from_u128(7)));
    let max = U256 {
        hi: u128::MAX,
        lo: u128::MAX,
    };
    assert_eq!(max.divrem(max), (U256::from_u128(1), U256::ZERO));
    assert_eq!(max.divrem(U256::from_u128(1)), (max, U256::ZERO));
    // A divisor above 2^255: the running remainder shifts a bit out of 256 bits.
    let big = U256 {
        hi: 1 << 127,
        lo: 1,
    };
    let (q, r) = max.divrem(big);
    assert_eq!(q, U256::from_u128(1));
    assert_eq!(r, max.sub(big));
}

#[test]
fn u256_add_sub_carry() {
    let max = U256 {
        hi: u128::MAX,
        lo: u128::MAX,
    };
    assert_eq!(max.overflowing_add(U256::from_u128(1)), (U256::ZERO, true));
    assert_eq!(U256::ZERO.overflowing_sub(U256::from_u128(1)), (max, true));
    let (sum, carry) = U256::from_u128(u128::MAX).overflowing_add(U256::from_u128(1));
    assert_eq!((sum, carry), (U256 { hi: 1, lo: 0 }, false));
    assert_eq!(sum.sub(U256::from_u128(1)), U256::from_u128(u128::MAX));
    assert_eq!(max.checked_add(U256::from_u128(1)), None);
}

fn total(items: &[(U256, bool)]) -> Option<(bool, U256)> {
    let mut acc = Accumulator::new();
    for &(value, negative) in items {
        acc.add(value, negative);
    }
    acc.finish()
}

#[test]
fn accumulator_is_order_free_and_detects_overflow() {
    let mut rng = Rng(4);
    for _ in 0..3_000 {
        let n = (rng.next() % 12) as usize;
        let mut items: Vec<(U256, bool)> = (0..n)
            .map(|_| {
                (
                    U256::mul(rng.u128_bits() % POW10[38], rng.u128_bits() % POW10[38]),
                    rng.next() & 1 == 1,
                )
            })
            .collect();
        let forward = total(&items);
        items.reverse();
        assert_eq!(forward, total(&items));
    }
    // 2^256 - 1 twice cannot be held in 256 bits...
    let max = U256 {
        hi: u128::MAX,
        lo: u128::MAX,
    };
    assert!(total(&[(max, false), (max, false)]).is_none());
    // ...but cancels exactly when the negatives arrive later or earlier.
    let (negative, mag) = total(&[(max, false), (max, false), (max, true), (max, true)]).unwrap();
    assert!(!negative && mag.is_zero());
    let (negative, mag) = total(&[(max, true), (max, false), (max, true)]).unwrap();
    assert!(negative);
    assert_eq!(mag, max);
}

/// A token for the word-at-a-time reader: random digits in random lengths, with
/// the shapes it must refuse mixed in.
fn plain_candidate(rng: &mut Rng) -> crate::prelude::String {
    use crate::prelude::String;
    let mut text = String::new();
    if rng.next() % 5 == 0 {
        text.push('-');
    }
    let digits = |rng: &mut Rng, text: &mut String, count: u64| {
        for _ in 0..count {
            text.push(char::from(b'0' + (rng.next() % 10) as u8));
        }
    };
    match rng.next() % 12 {
        0 => text.push('0'),
        1 => text.push_str("00"),
        _ => {
            let first = 1 + rng.next() % 9;
            text.push(char::from(b'0' + first as u8));
            let more = rng.next() % 20;
            digits(rng, &mut text, more);
        }
    }
    if rng.next() % 4 != 0 {
        text.push('.');
        let count = rng.next() % 21;
        digits(rng, &mut text, count);
    }
    match rng.next() % 16 {
        0 => text.push_str("e2"),
        1 => text.push('.'),
        2 => text.push('x'),
        _ => {}
    }
    text
}

#[test]
fn word_reader_agrees_with_the_digit_reader() {
    let mut rng = Rng(0x00DE_C1A1);
    let mut read = 0;
    for round in 0..200_000_u32 {
        let text = plain_candidate(&mut rng);
        let exact = Decimal::from_json_number_exact(text.as_bytes());
        // As a token that is the whole input, in a short slice.
        if let Some(value) = Decimal::from_plain(text.as_bytes()) {
            read += 1;
            assert_eq!(Ok(value), exact, "{text}");
            assert_eq!(value.scale(), exact.unwrap().scale(), "{text}");
        }
        assert_eq!(Decimal::from_json_number(text.as_bytes()), exact, "{text}");
        // As the start of a long input: the token ends where the digit reader
        // says, whatever follows.
        let mut long = text.clone();
        long.push_str(if round % 2 == 0 { "," } else { " }" });
        long.push_str("                                        ");
        if let Some(plain) = super::scan_plain(long.as_bytes()) {
            let token = &long.as_bytes()[..plain.len];
            assert_eq!(
                Decimal::from_json_number_exact(token),
                Ok(Decimal::from_u64_parts(
                    plain.negative,
                    plain.mantissa,
                    plain.fraction
                )),
                "{text}"
            );
        }
    }
    // Most candidates are of the common shape, so the reader is exercised.
    assert!(read > 50_000, "{read}");
}

#[test]
fn word_reader_refuses_what_it_does_not_read() {
    for text in [
        "",
        "-",
        ".",
        "-.5",
        "1.",
        "1.e5",
        "01",
        "-01",
        "00",
        "1e5",
        "1E5",
        "1.5e",
        "+1",
        "1_0",
        "12345678901234567890",
        "1234567890123456.789",
        "0.12345678901234567890",
        "1234567890123456789012345678901234567890",
    ] {
        assert_eq!(Decimal::from_plain(text.as_bytes()), None, "{text}");
        assert_eq!(
            Decimal::from_json_number(text.as_bytes()),
            Decimal::from_json_number_exact(text.as_bytes()),
            "{text}"
        );
    }
}

#[test]
fn word_reader_reads_the_edges() {
    for (text, mantissa, scale) in [
        ("0", 0, 0),
        ("-0", 0, 0),
        ("0.0", 0, 1),
        ("-0.00", 0, 2),
        ("7", 7, 0),
        ("-7", -7, 0),
        ("12345678", 12_345_678, 0),
        ("123456789", 123_456_789, 0),
        ("1234567890123456789", 1_234_567_890_123_456_789, 0),
        ("0.12345678", 12_345_678, 8),
        ("0.1234567890123456789", 1_234_567_890_123_456_789, 19),
        ("12345678.12345678", 1_234_567_812_345_678, 8),
        ("-123456789.12345678", -12_345_678_912_345_678, 8),
        ("9999999999999999999", 9_999_999_999_999_999_999, 0),
        ("1.000000000000000000", 1_000_000_000_000_000_000, 18),
    ] {
        let value = Decimal::from_json_number(text.as_bytes()).unwrap();
        assert_eq!(
            (value.mantissa(), value.scale()),
            (mantissa, scale),
            "{text}"
        );
    }
}

#[test]
fn packed_numbers_round_trip_and_refuse_strangers() {
    let mut rng = Rng(7);
    for _ in 0..10_000 {
        let text = plain_candidate(&mut rng);
        let mut long = text.clone();
        long.push_str("                                        ");
        let Some(plain) = super::scan_plain(long.as_bytes()) else {
            continue;
        };
        let value = Decimal::from_packed(plain.pack()).unwrap();
        assert_eq!(
            Decimal::from_json_number_exact(&long.as_bytes()[..plain.len]),
            Ok(value),
            "{text}"
        );
    }
    // Not what `pack` makes: no marker, a marker without the tag (what a
    // foreign deserializer's `u128` looks like), a scale above 38, a stray bit.
    let zero = super::parse::Plain {
        negative: false,
        mantissa: 0,
        fraction: 0,
        len: 1,
    }
    .pack();
    assert_eq!(Decimal::from_packed(0), None);
    assert_eq!(Decimal::from_packed(12), None);
    assert_eq!(Decimal::from_packed(u128::MAX), None);
    assert_eq!(Decimal::from_packed(zero & !(1 << 127)), None);
    assert_eq!(Decimal::from_packed(1 << 127), None);
    assert_eq!(Decimal::from_packed(1 << 127 | 5), None);
    assert_eq!(Decimal::from_packed(1 << 127 | 38 << 64 | 5), None);
    assert_eq!(Decimal::from_packed(zero | 39 << 64), None);
    assert_eq!(Decimal::from_packed(zero ^ 1 << 100), None);
    assert_eq!(Decimal::from_packed(zero ^ 1 << 125), None);
    assert_eq!(
        Decimal::from_packed(zero | 38 << 64 | 5).map(|d| (d.mantissa(), d.scale())),
        Some((5, 38))
    );
}
