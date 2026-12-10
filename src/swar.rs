//! Word-at-a-time scanning shared by the parser and the writer.
//!
//! Both directions ask the same question of a JSON string — where is the first
//! byte that is not ordinary text — so both should ask it the same way. The
//! parser has scanned eight bytes at a time since it was written; the writer
//! walked one byte at a time through a 256-entry table until this module
//! existed to be shared.

// The scanning word is the machine word: eight bytes on a 64-bit target, four
// on a 32-bit one. A `u64` lane test costs two or three instructions per
// operation on a 32-bit core (the subtraction carries between the halves), so
// the same loop over `u32` is the faster one there, and on a 64-bit target the
// code is exactly what it was. Both widths are always compiled and tested, so
// the one a 64-bit host never runs is checked on the host too.

/// A word-at-a-time scanner over one unsigned integer type.
macro_rules! word_scanner {
    ($module:ident, $word:ty, $bytes:expr) => {
        // The width of the other pointer size is only exercised by the tests.
        #[cfg_attr(not(test), allow(dead_code))]
        pub(crate) mod $module {
            /// Bytes per word.
            pub(crate) const BYTES: usize = $bytes;
            const ONE_BYTES: $word = <$word>::MAX / 255;
            const HIGH_BYTES: $word = ONE_BYTES << 7;

            /// High bit set in each lane that may hold a control byte, `"` or `\`.
            /// Only the lowest set lane is exact: a borrow out of one lane can
            /// disturb the lane above it.
            #[inline(always)]
            #[allow(clippy::inline_always)]
            pub(crate) const fn special_lanes(word: $word) -> $word {
                let control = word.wrapping_sub(ONE_BYTES * 0x20) & !word;
                let quote = word ^ (ONE_BYTES * b'"' as $word);
                let quote = quote.wrapping_sub(ONE_BYTES) & !quote;
                let backslash = word ^ (ONE_BYTES * b'\\' as $word);
                let backslash = backslash.wrapping_sub(ONE_BYTES) & !backslash;
                (control | quote | backslash) & HIGH_BYTES
            }

            /// The little-endian word at the start of `bytes` (at least
            /// `BYTES` long).
            #[inline(always)]
            #[allow(clippy::inline_always)]
            pub(crate) fn load(bytes: &[u8]) -> $word {
                <$word>::from_le_bytes(bytes[..BYTES].try_into().unwrap_or([0; BYTES]))
            }

            /// High bit set in each lane that is not an ASCII digit. Only the
            /// lowest set lane is exact, as for [`special_lanes`].
            #[inline(always)]
            #[allow(clippy::inline_always)]
            pub(crate) const fn non_digit_lanes(word: $word) -> $word {
                // A digit is `0x30..=0x39`: below ten once `0x30` is gone, and
                // the sum with `0x76` reaches the high bit exactly from ten up.
                let word = word ^ (ONE_BYTES * 0x30);
                (word.wrapping_add(ONE_BYTES * 0x76) | word) & HIGH_BYTES
            }

            /// The length of the run of ASCII digits at the start of `bytes`.
            #[inline]
            pub(crate) fn digit_run(bytes: &[u8]) -> usize {
                let mut offset = 0;
                let mut chunks = bytes.chunks_exact(BYTES);

                for chunk in &mut chunks {
                    let other = non_digit_lanes(load(chunk));
                    if other != 0 {
                        return offset + other.trailing_zeros() as usize / 8;
                    }
                    offset += BYTES;
                }

                let rest = chunks.remainder();
                offset
                    + rest
                        .iter()
                        .position(|byte| !byte.is_ascii_digit())
                        .unwrap_or(rest.len())
            }

            /// The offset of the first byte a JSON string cannot carry literally.
            #[inline]
            pub(crate) fn find_special(bytes: &[u8]) -> Option<usize> {
                // Below one word there is nothing to widen, and setting up the
                // chunk iterator costs more than the scan it would replace --
                // measured as a 25% regression on four-byte strings before this
                // guard existed.
                if bytes.len() < BYTES {
                    return super::scalar_scan(bytes);
                }

                let mut offset = 0;
                let mut chunks = bytes.chunks_exact(BYTES);

                for chunk in &mut chunks {
                    let special = special_lanes(load(chunk));
                    if special != 0 {
                        return Some(offset + special.trailing_zeros() as usize / 8);
                    }
                    offset += BYTES;
                }

                super::scalar_scan(chunks.remainder()).map(|relative| offset + relative)
            }
        }
    };
}

word_scanner!(word64, u64, 8);
word_scanner!(word32, u32, 4);

#[cfg(not(target_pointer_width = "64"))]
pub(crate) use self::word32 as native;
/// The width of the machine word, for the scanners that run on every target.
#[cfg(target_pointer_width = "64")]
pub(crate) use self::word64 as native;

/// The offset of the first byte a JSON string cannot carry literally.
///
/// That is a control byte below `0x20`, a `"`, or a `\` -- exactly the set
/// `ESCAPE` marks on the writing side and the set the parser stops on.
///
/// Only the FIRST such offset is reported, via `trailing_zeros`. That matters:
/// the per-byte lanes of the control comparison are not independent, because a
/// borrow out of one lane can disturb the lane above it, so the individual mask
/// bits are candidates rather than answers. Taking the lowest set bit is sound
/// because every lane below it is known clean, and a caller that resumed from
/// `offset + 1` re-derives the next answer from scratch.
#[inline]
pub(crate) fn find_string_special(bytes: &[u8]) -> Option<usize> {
    native::find_special(bytes)
}

/// The length of the run of ASCII digits at the start of `bytes`.
#[inline]
pub(crate) fn digit_run(bytes: &[u8]) -> usize {
    native::digit_run(bytes)
}

#[inline]
fn scalar_scan(bytes: &[u8]) -> Option<usize> {
    bytes
        .iter()
        .position(|&byte| byte < 0x20 || matches!(byte, b'"' | b'\\'))
}
#[cfg(test)]
mod tests {
    use super::{find_string_special, word32, word64};
    use crate::prelude::*;

    type Finder = fn(&[u8]) -> Option<usize>;

    /// Every width is checked on every host, so the 32-bit scanner a 64-bit
    /// machine never runs is exercised too.
    const FINDERS: [(&str, Finder); 3] = [
        ("native", find_string_special),
        ("u32", word32::find_special),
        ("u64", word64::find_special),
    ];

    /// The scalar definition the word-at-a-time version has to agree with.
    fn scalar(bytes: &[u8]) -> Option<usize> {
        bytes
            .iter()
            .position(|&byte| byte < 0x20 || matches!(byte, b'"' | b'\\'))
    }

    #[test]
    fn it_agrees_with_the_scalar_scan_at_every_length_and_position() {
        // Every offset in and past one word, so the chunked loop, the boundary,
        // and the remainder are each exercised with the special byte first,
        // last, and in the middle.
        for (name, find) in FINDERS {
            for length in 0..40_usize {
                for position in 0..length {
                    for special in [0x00_u8, 0x01, 0x1f, b'"', b'\\'] {
                        let mut bytes = vec![b'a'; length];
                        bytes[position] = special;
                        assert_eq!(
                            find(&bytes),
                            scalar(&bytes),
                            "{name}: length {length}, position {position}, byte {special:#04x}"
                        );
                    }
                }
                assert_eq!(find(&vec![b'a'; length]), None, "{name}");
            }
        }
    }

    /// The scalar definition of a digit run.
    fn scalar_digits(bytes: &[u8]) -> usize {
        bytes
            .iter()
            .position(|byte| !byte.is_ascii_digit())
            .unwrap_or(bytes.len())
    }

    #[test]
    fn the_digit_run_agrees_with_the_scalar_scan_for_every_byte_and_position() {
        type Run = fn(&[u8]) -> usize;
        let runs: [(&str, Run); 3] = [
            ("native", super::digit_run),
            ("u32", word32::digit_run),
            ("u64", word64::digit_run),
        ];
        for (name, run) in runs {
            for length in 0..24_usize {
                assert_eq!(run(&vec![b'7'; length]), length, "{name}: all digits");
                for position in 0..length {
                    for byte in 0..=u8::MAX {
                        let mut bytes = vec![b'3'; length];
                        bytes[position] = byte;
                        assert_eq!(
                            run(&bytes),
                            scalar_digits(&bytes),
                            "{name}: len {length} pos {position} byte {byte:#04x}"
                        );
                        // A later non-digit and a digit after it change nothing.
                        let mut bytes = vec![b'9'; length];
                        bytes[position] = byte;
                        if position + 1 < length {
                            bytes[position + 1] = b'/';
                        }
                        assert_eq!(run(&bytes), scalar_digits(&bytes), "{name}: second");
                    }
                }
            }
        }
    }

    #[test]
    fn a_high_byte_is_not_special_and_does_not_disturb_its_neighbours() {
        // The borrow in the control-byte comparison propagates upward, so a
        // multi-byte character next to a clean byte is where a naive mask reads
        // a false positive. Every lane of a word is checked against a 0x80-0xff
        // byte, which is what UTF-8 continuation bytes are.
        for (name, find) in FINDERS {
            for high in [0x80_u8, 0xc3, 0xff] {
                for position in 0..16_usize {
                    let mut bytes = vec![b'a'; 16];
                    bytes[position] = high;
                    assert_eq!(find(&bytes), None, "{name}: {high:#04x} @ {position}");

                    // And with a real escape after it: the high byte must not hide
                    // it or shift its reported offset.
                    let mut bytes = vec![b'a'; 16];
                    bytes[position] = high;
                    bytes[15] = b'"';
                    assert_eq!(find(&bytes), Some(15), "{name}");
                }
            }
        }
    }

    #[test]
    fn every_byte_value_classifies_the_same_as_the_scalar_scan() {
        for (name, find) in FINDERS {
            for byte in 0..=u8::MAX {
                let bytes = [byte];
                assert_eq!(find(&bytes), scalar(&bytes), "{name}: {byte:#04x}");
            }

            // Length 1 only exercises the scalar tail. Repeat on full words so
            // every lane of the SWAR path is checked against every byte value.
            for byte in 0..=u8::MAX {
                for length in [4_usize, 8, 16] {
                    for position in 0..length {
                        let mut bytes = vec![b'a'; length];
                        bytes[position] = byte;
                        assert_eq!(
                            find(&bytes),
                            scalar(&bytes),
                            "{name}: len {length} pos {position} byte {byte:#04x}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn randomized_buffers_match_the_scalar_scan() {
        let mut state = 0x1234_5678_u64;
        for _ in 0..2_000 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            let length = (state % 64) as usize;
            let mut bytes = vec![0_u8; length];
            for slot in &mut bytes {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                *slot = u8::try_from((state >> 33) & 0xff).unwrap_or(0);
            }
            for (name, find) in FINDERS {
                assert_eq!(find(&bytes), scalar(&bytes), "{name}");
            }
        }
    }
}
