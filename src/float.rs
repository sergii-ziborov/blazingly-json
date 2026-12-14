//! Correctly rounded JSON number to `f32`/`f64` conversion in safe Rust.
//!
//! The scanner accepts exactly the JSON number grammar (an optional `-`, an
//! integer part without leading zeros, an optional fraction with at least one
//! digit, an optional exponent with at least one digit) and stops at the first
//! byte that cannot continue it. Short numbers take the exact Clinger fast
//! path (a mantissa and a power of ten that are both exactly representable,
//! combined with one correctly rounded IEEE operation); other numbers with at
//! most 19 significant digits and a small exponent take Eisel-Lemire over a
//! 128-bit table; anything uncertain goes to the slow path in `slow`
//! (Eisel-Lemire over the whole range with an error interval, then an exact
//! big-integer comparison), which is correctly rounded for any input without
//! `core`'s float parser.
//!
//! With the `float-table` feature the 128-bit table holds every power of five a
//! finite `f64` can need (`core`'s 651 entries, 10.4 KB, instead of 129 entries),
//! so Eisel-Lemire covers every exponent, the slow path looks `5^q` up instead of
//! composing it, and a token with more than 19 digits is first tried with two
//! Eisel-Lemire runs, as `core` does. The results do not change.

// Every cast below is guarded: the mantissa is checked against 2^53 (2^24)
// before it becomes a float, and the exponent is range-matched before it
// indexes a table.
#![allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

mod slow;

// The full table of powers of five: used with the `float-table` feature, and by the
// tests, which check it against the smaller default table below.
#[cfg(any(test, feature = "float-table"))]
#[cfg_attr(not(feature = "float-table"), allow(dead_code))]
mod table;
#[cfg(feature = "float-table")]
use table::{POW5_128, POW5_HI, POW5_LO};

/// `10^0 ..= 10^22` are exactly representable as `f64`.
const POW10_F64: [f64; 23] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18, 1e19, 1e20, 1e21, 1e22,
];

/// `10^0 ..= 10^10` are exactly representable as `f32`.
const POW10_F32: [f32; 11] = [1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10];

/// The fast path relies on IEEE single/double rounding of one operation. x87
/// (x86 without SSE2) rounds in extended precision first, so it is disabled
/// there, as `core` does.
const FAST_PATH: bool = !cfg!(all(target_arch = "x86", not(target_feature = "sse2")));

struct Scanned {
    negative: bool,
    /// The decimal digits as an integer; meaningful only if `!truncated`.
    mantissa: u64,
    /// The power of ten to apply to all the digits, as the integer they spell
    /// (`mantissa`, if it holds them). Exact for any token that fits in memory
    /// (it saturates only past i64).
    exp10: i64,
    /// More significant digits than fit in a `u64`.
    truncated: bool,
    /// Bytes consumed.
    len: usize,
}

/// Eight digit values (not ASCII), first digit in the lowest byte, as an integer.
#[inline]
pub(crate) fn parse_eight_digits(mut value: u64) -> u64 {
    const MASK: u64 = 0x0000_00FF_0000_00FF;
    const MUL1: u64 = 0x000F_4240_0000_0064; // 100 + (1_000_000 << 32)
    const MUL2: u64 = 0x0000_2710_0000_0001; // 1 + (10_000 << 32)
    value = value.wrapping_mul(10).wrapping_add(value >> 8);
    (((value & MASK).wrapping_mul(MUL1)).wrapping_add(((value >> 16) & MASK).wrapping_mul(MUL2)))
        >> 32
}

const POW10_U64: [u64; 9] = [
    1,
    10,
    100,
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
];

/// Consumes the run of ASCII digits starting at `index` and returns the index
/// after it, folding the digits into `mantissa`. Digits that do not fit set
/// `truncated`; they are still consumed.
///
/// Eight bytes are converted at a time (SWAR); a run shorter than eight digits
/// is converted in one step too, by shifting the digit bytes up.
#[inline]
fn digit_run(bytes: &[u8], mut index: usize, mantissa: &mut u64, truncated: &mut bool) -> usize {
    // Below this bound `mantissa * 10^k + digits` cannot overflow for k <= 8,
    // so the common case needs one comparison instead of checked operations.
    const SAFE_LIMIT: u64 = (u64::MAX - 99_999_999) / 100_000_000;

    while let Some(chunk) = bytes.get(index..index + 8) {
        let digits = u64::from_le_bytes(chunk.try_into().unwrap()) ^ 0x3030_3030_3030_3030;
        // High bit of a byte set <=> that byte is not a digit value (>= 10).
        let non_digits =
            (digits.wrapping_add(0x7676_7676_7676_7676) | digits) & 0x8080_8080_8080_8080;
        if *mantissa > SAFE_LIMIT {
            break;
        }
        if non_digits == 0 {
            *mantissa = *mantissa * 100_000_000 + parse_eight_digits(digits);
            index += 8;
            continue;
        }
        // The run ends inside this chunk, after `len` < 8 digits.
        let len = (non_digits.trailing_zeros() / 8) as usize;
        if len > 0 {
            let aligned = digits << (8 * (8 - len));
            *mantissa = *mantissa * POW10_U64[len] + parse_eight_digits(aligned);
            index += len;
        }
        return index;
    }
    while let Some(&byte) = bytes.get(index) {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            break;
        }
        let Some(value) = mantissa
            .checked_mul(10)
            .and_then(|value| value.checked_add(u64::from(digit)))
        else {
            // The slow path reads the digits again; only the length of the
            // rest of the run matters here.
            *truncated = true;
            return skip_digits(bytes, index + 1);
        };
        *mantissa = value;
        index += 1;
    }
    index
}

/// The index after the run of ASCII digits starting at index.
#[cold]
#[inline(never)]
fn skip_digits(bytes: &[u8], mut index: usize) -> usize {
    while let Some(chunk) = bytes.get(index..index + 8) {
        let digits = u64::from_le_bytes(chunk.try_into().unwrap()) ^ 0x3030_3030_3030_3030;
        let non_digits =
            (digits.wrapping_add(0x7676_7676_7676_7676) | digits) & 0x8080_8080_8080_8080;
        if non_digits != 0 {
            return index + (non_digits.trailing_zeros() / 8) as usize;
        }
        index += 8;
    }
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    index
}
#[inline]
fn scan(bytes: &[u8]) -> Option<Scanned> {
    let mut index = 0;
    let negative = bytes.first() == Some(&b'-');
    if negative {
        index += 1;
    }

    let mut mantissa = 0_u64;
    let mut truncated = false;
    match bytes.get(index).copied()? {
        b'0' => index += 1,
        b'1'..=b'9' => index = digit_run(bytes, index, &mut mantissa, &mut truncated),
        _ => return None,
    }

    let mut fraction_digits = 0_i64;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let start = index;
        index = digit_run(bytes, index, &mut mantissa, &mut truncated);
        if index == start {
            return None;
        }
        fraction_digits = i64::try_from(index - start).unwrap_or(i64::MAX);
    }

    let mut exponent = 0_i64;
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        let exponent_negative = match bytes.get(index) {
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
        while let Some(&byte) = bytes.get(index) {
            let digit = byte.wrapping_sub(b'0');
            if digit > 9 {
                break;
            }
            // Saturating, never capped low: leading fraction zeros can cancel
            // any exponent the input has room for.
            exponent = exponent.saturating_mul(10).saturating_add(i64::from(digit));
            index += 1;
        }
        if index == start {
            return None;
        }
        if exponent_negative {
            exponent = -exponent;
        }
    }

    Some(Scanned {
        negative,
        mantissa,
        exp10: exponent.saturating_sub(fraction_digits),
        truncated,
        len: index,
    })
}

/// 128-bit significands of 5^q (rounded up for -27 <= q < 0, truncated otherwise) for q in -64..=64, as (high, low).
#[cfg(not(feature = "float-table"))]
const POW5_LO: i64 = -64;
#[cfg(not(feature = "float-table"))]
const POW5_HI: i64 = 64;
#[cfg(not(feature = "float-table"))]
#[rustfmt::skip]
#[allow(clippy::unreadable_literal)]
const POW5_128: [(u64, u64); 129] = [
    (0xA87FEA27A539E9A5, 0x3F2398D747B36224), // 5^-64
    (0xD29FE4B18E88640E, 0x8EEC7F0D19A03AAD), // 5^-63
    (0x83A3EEEEF9153E89, 0x1953CF68300424AC), // 5^-62
    (0xA48CEAAAB75A8E2B, 0x5FA8C3423C052DD7), // 5^-61
    (0xCDB02555653131B6, 0x3792F412CB06794D), // 5^-60
    (0x808E17555F3EBF11, 0xE2BBD88BBEE40BD0), // 5^-59
    (0xA0B19D2AB70E6ED6, 0x5B6ACEAEAE9D0EC4), // 5^-58
    (0xC8DE047564D20A8B, 0xF245825A5A445275), // 5^-57
    (0xFB158592BE068D2E, 0xEED6E2F0F0D56712), // 5^-56
    (0x9CED737BB6C4183D, 0x55464DD69685606B), // 5^-55
    (0xC428D05AA4751E4C, 0xAA97E14C3C26B886), // 5^-54
    (0xF53304714D9265DF, 0xD53DD99F4B3066A8), // 5^-53
    (0x993FE2C6D07B7FAB, 0xE546A8038EFE4029), // 5^-52
    (0xBF8FDB78849A5F96, 0xDE98520472BDD033), // 5^-51
    (0xEF73D256A5C0F77C, 0x963E66858F6D4440), // 5^-50
    (0x95A8637627989AAD, 0xDDE7001379A44AA8), // 5^-49
    (0xBB127C53B17EC159, 0x5560C018580D5D52), // 5^-48
    (0xE9D71B689DDE71AF, 0xAAB8F01E6E10B4A6), // 5^-47
    (0x9226712162AB070D, 0xCAB3961304CA70E8), // 5^-46
    (0xB6B00D69BB55C8D1, 0x3D607B97C5FD0D22), // 5^-45
    (0xE45C10C42A2B3B05, 0x8CB89A7DB77C506A), // 5^-44
    (0x8EB98A7A9A5B04E3, 0x77F3608E92ADB242), // 5^-43
    (0xB267ED1940F1C61C, 0x55F038B237591ED3), // 5^-42
    (0xDF01E85F912E37A3, 0x6B6C46DEC52F6688), // 5^-41
    (0x8B61313BBABCE2C6, 0x2323AC4B3B3DA015), // 5^-40
    (0xAE397D8AA96C1B77, 0xABEC975E0A0D081A), // 5^-39
    (0xD9C7DCED53C72255, 0x96E7BD358C904A21), // 5^-38
    (0x881CEA14545C7575, 0x7E50D64177DA2E54), // 5^-37
    (0xAA242499697392D2, 0xDDE50BD1D5D0B9E9), // 5^-36
    (0xD4AD2DBFC3D07787, 0x955E4EC64B44E864), // 5^-35
    (0x84EC3C97DA624AB4, 0xBD5AF13BEF0B113E), // 5^-34
    (0xA6274BBDD0FADD61, 0xECB1AD8AEACDD58E), // 5^-33
    (0xCFB11EAD453994BA, 0x67DE18EDA5814AF2), // 5^-32
    (0x81CEB32C4B43FCF4, 0x80EACF948770CED7), // 5^-31
    (0xA2425FF75E14FC31, 0xA1258379A94D028D), // 5^-30
    (0xCAD2F7F5359A3B3E, 0x096EE45813A04330), // 5^-29
    (0xFD87B5F28300CA0D, 0x8BCA9D6E188853FC), // 5^-28
    (0x9E74D1B791E07E48, 0x775EA264CF55347E), // 5^-27
    (0xC612062576589DDA, 0x95364AFE032A819E), // 5^-26
    (0xF79687AED3EEC551, 0x3A83DDBD83F52205), // 5^-25
    (0x9ABE14CD44753B52, 0xC4926A9672793543), // 5^-24
    (0xC16D9A0095928A27, 0x75B7053C0F178294), // 5^-23
    (0xF1C90080BAF72CB1, 0x5324C68B12DD6339), // 5^-22
    (0x971DA05074DA7BEE, 0xD3F6FC16EBCA5E04), // 5^-21
    (0xBCE5086492111AEA, 0x88F4BB1CA6BCF585), // 5^-20
    (0xEC1E4A7DB69561A5, 0x2B31E9E3D06C32E6), // 5^-19
    (0x9392EE8E921D5D07, 0x3AFF322E62439FD0), // 5^-18
    (0xB877AA3236A4B449, 0x09BEFEB9FAD487C3), // 5^-17
    (0xE69594BEC44DE15B, 0x4C2EBE687989A9B4), // 5^-16
    (0x901D7CF73AB0ACD9, 0x0F9D37014BF60A11), // 5^-15
    (0xB424DC35095CD80F, 0x538484C19EF38C95), // 5^-14
    (0xE12E13424BB40E13, 0x2865A5F206B06FBA), // 5^-13
    (0x8CBCCC096F5088CB, 0xF93F87B7442E45D4), // 5^-12
    (0xAFEBFF0BCB24AAFE, 0xF78F69A51539D749), // 5^-11
    (0xDBE6FECEBDEDD5BE, 0xB573440E5A884D1C), // 5^-10
    (0x89705F4136B4A597, 0x31680A88F8953031), // 5^-9
    (0xABCC77118461CEFC, 0xFDC20D2B36BA7C3E), // 5^-8
    (0xD6BF94D5E57A42BC, 0x3D32907604691B4D), // 5^-7
    (0x8637BD05AF6C69B5, 0xA63F9A49C2C1B110), // 5^-6
    (0xA7C5AC471B478423, 0x0FCF80DC33721D54), // 5^-5
    (0xD1B71758E219652B, 0xD3C36113404EA4A9), // 5^-4
    (0x83126E978D4FDF3B, 0x645A1CAC083126EA), // 5^-3
    (0xA3D70A3D70A3D70A, 0x3D70A3D70A3D70A4), // 5^-2
    (0xCCCCCCCCCCCCCCCC, 0xCCCCCCCCCCCCCCCD), // 5^-1
    (0x8000000000000000, 0x0000000000000000), // 5^0
    (0xA000000000000000, 0x0000000000000000), // 5^1
    (0xC800000000000000, 0x0000000000000000), // 5^2
    (0xFA00000000000000, 0x0000000000000000), // 5^3
    (0x9C40000000000000, 0x0000000000000000), // 5^4
    (0xC350000000000000, 0x0000000000000000), // 5^5
    (0xF424000000000000, 0x0000000000000000), // 5^6
    (0x9896800000000000, 0x0000000000000000), // 5^7
    (0xBEBC200000000000, 0x0000000000000000), // 5^8
    (0xEE6B280000000000, 0x0000000000000000), // 5^9
    (0x9502F90000000000, 0x0000000000000000), // 5^10
    (0xBA43B74000000000, 0x0000000000000000), // 5^11
    (0xE8D4A51000000000, 0x0000000000000000), // 5^12
    (0x9184E72A00000000, 0x0000000000000000), // 5^13
    (0xB5E620F480000000, 0x0000000000000000), // 5^14
    (0xE35FA931A0000000, 0x0000000000000000), // 5^15
    (0x8E1BC9BF04000000, 0x0000000000000000), // 5^16
    (0xB1A2BC2EC5000000, 0x0000000000000000), // 5^17
    (0xDE0B6B3A76400000, 0x0000000000000000), // 5^18
    (0x8AC7230489E80000, 0x0000000000000000), // 5^19
    (0xAD78EBC5AC620000, 0x0000000000000000), // 5^20
    (0xD8D726B7177A8000, 0x0000000000000000), // 5^21
    (0x878678326EAC9000, 0x0000000000000000), // 5^22
    (0xA968163F0A57B400, 0x0000000000000000), // 5^23
    (0xD3C21BCECCEDA100, 0x0000000000000000), // 5^24
    (0x84595161401484A0, 0x0000000000000000), // 5^25
    (0xA56FA5B99019A5C8, 0x0000000000000000), // 5^26
    (0xCECB8F27F4200F3A, 0x0000000000000000), // 5^27
    (0x813F3978F8940984, 0x4000000000000000), // 5^28
    (0xA18F07D736B90BE5, 0x5000000000000000), // 5^29
    (0xC9F2C9CD04674EDE, 0xA400000000000000), // 5^30
    (0xFC6F7C4045812296, 0x4D00000000000000), // 5^31
    (0x9DC5ADA82B70B59D, 0xF020000000000000), // 5^32
    (0xC5371912364CE305, 0x6C28000000000000), // 5^33
    (0xF684DF56C3E01BC6, 0xC732000000000000), // 5^34
    (0x9A130B963A6C115C, 0x3C7F400000000000), // 5^35
    (0xC097CE7BC90715B3, 0x4B9F100000000000), // 5^36
    (0xF0BDC21ABB48DB20, 0x1E86D40000000000), // 5^37
    (0x96769950B50D88F4, 0x1314448000000000), // 5^38
    (0xBC143FA4E250EB31, 0x17D955A000000000), // 5^39
    (0xEB194F8E1AE525FD, 0x5DCFAB0800000000), // 5^40
    (0x92EFD1B8D0CF37BE, 0x5AA1CAE500000000), // 5^41
    (0xB7ABC627050305AD, 0xF14A3D9E40000000), // 5^42
    (0xE596B7B0C643C719, 0x6D9CCD05D0000000), // 5^43
    (0x8F7E32CE7BEA5C6F, 0xE4820023A2000000), // 5^44
    (0xB35DBF821AE4F38B, 0xDDA2802C8A800000), // 5^45
    (0xE0352F62A19E306E, 0xD50B2037AD200000), // 5^46
    (0x8C213D9DA502DE45, 0x4526F422CC340000), // 5^47
    (0xAF298D050E4395D6, 0x9670B12B7F410000), // 5^48
    (0xDAF3F04651D47B4C, 0x3C0CDD765F114000), // 5^49
    (0x88D8762BF324CD0F, 0xA5880A69FB6AC800), // 5^50
    (0xAB0E93B6EFEE0053, 0x8EEA0D047A457A00), // 5^51
    (0xD5D238A4ABE98068, 0x72A4904598D6D880), // 5^52
    (0x85A36366EB71F041, 0x47A6DA2B7F864750), // 5^53
    (0xA70C3C40A64E6C51, 0x999090B65F67D924), // 5^54
    (0xD0CF4B50CFE20765, 0xFFF4B4E3F741CF6D), // 5^55
    (0x82818F1281ED449F, 0xBFF8F10E7A8921A4), // 5^56
    (0xA321F2D7226895C7, 0xAFF72D52192B6A0D), // 5^57
    (0xCBEA6F8CEB02BB39, 0x9BF4F8A69F764490), // 5^58
    (0xFEE50B7025C36A08, 0x02F236D04753D5B4), // 5^59
    (0x9F4F2726179A2245, 0x01D762422C946590), // 5^60
    (0xC722F0EF9D80AAD6, 0x424D3AD2B7B97EF5), // 5^61
    (0xF8EBAD2B84E0D58B, 0xD2E0898765A7DEB2), // 5^62
    (0x9B934C3B330C8577, 0x63CC55F49F88EB2F), // 5^63
    (0xC2781F49FFCFA6D5, 0x3CBF6B71C76B25FB), // 5^64
];

/// Eisel-Lemire: correctly rounded `w * 10^q` from a 128-bit table of powers of
/// five, for `w != 0` and `q` inside the table.
///
/// Returns the explicit mantissa bits and the biased exponent of a normal,
/// finite result, or `None` whenever the answer is not certain or not a normal
/// number (table miss, ambiguous rounding, subnormal, overflow). The caller
/// then takes the slow path, so `None` is always safe.
///
/// `MANT` is the explicit mantissa width, `MIN_EXP` the minimum exponent,
/// `INF` the biased exponent of infinity, `RTE_LO..=RTE_HI` the range of
/// `q` where an exact halfway case can occur, and `Q_LO..=Q_HI` the range of
/// `q` it is tried for (inside the table).
#[inline]
fn eisel_lemire<
    const MANT: u32,
    const MIN_EXP: i64,
    const INF: i64,
    const RTE_LO: i64,
    const RTE_HI: i64,
    const Q_LO: i64,
    const Q_HI: i64,
>(
    q: i64,
    w: u64,
) -> Option<(u64, u64)> {
    if !(Q_LO..=Q_HI).contains(&q) {
        return None;
    }
    let lz = w.leading_zeros();
    let w = w << lz;
    let (table_high, table_low) = POW5_128[(q - POW5_LO) as usize];

    let first = u128::from(w) * u128::from(table_high);
    let (mut high, mut low) = ((first >> 64) as u64, first as u64);
    let mask = u64::MAX >> (MANT + 3);
    if high & mask == mask {
        let second = u128::from(w) * u128::from(table_low);
        let (sum, carry) = low.overflowing_add((second >> 64) as u64);
        low = sum;
        if carry {
            high += 1;
        }
    }
    if low == u64::MAX && !(-27..=55).contains(&q) {
        return None;
    }

    let upper_bit = i64::from(high >> 63 != 0);
    let shift = (upper_bit + 64 - i64::from(MANT) - 3) as u32;
    let mut mantissa = high >> shift;
    let mut power2 = (((152_170 + 65_536) * q) >> 16) + 63 + upper_bit - i64::from(lz) - MIN_EXP;
    if power2 <= 0 {
        return None;
    }

    // Exactly halfway between two floats rounds to even, not up.
    if low <= 1
        && (RTE_LO..=RTE_HI).contains(&q)
        && mantissa & 3 == 1
        && (mantissa << shift) == high
    {
        mantissa &= !1;
    }
    mantissa += mantissa & 1;
    mantissa >>= 1;
    if mantissa >= (2 << MANT) {
        mantissa = 1 << MANT;
        power2 += 1;
    }
    mantissa &= !(1 << MANT);
    if power2 >= INF {
        return None;
    }
    Some((mantissa, power2 as u64))
}

/// [`eisel_lemire`] for `f64`: every exponent in the table.
#[inline]
fn eisel_f64(q: i64, w: u64) -> Option<(u64, u64)> {
    eisel_lemire::<52, -1023, 0x7FF, -4, 23, POW5_LO, POW5_HI>(q, w)
}

/// [`eisel_lemire`] for `f32`: `w * 10^q` is a normal `f32` (at least 1.2e-38,
/// at most 3.4e38) only for `q` in `-57..=38`, so the 129-entry table's range is
/// enough with the full table too.
#[inline]
fn eisel_f32(q: i64, w: u64) -> Option<(u64, u64)> {
    eisel_lemire::<23, -127, 0xFF, -17, 10, -64, 64>(q, w)
}

/// Converts `mantissa * 10^exp10` to the nearest `f64` without a fallback:
/// Clinger's exact path, then Eisel-Lemire. `None` means "uncertain, use the
/// slow path". The caller guarantees `mantissa` holds every digit.
#[inline]
pub(crate) fn f64_from_parts(negative: bool, mantissa: u64, exp10: i64) -> Option<f64> {
    let sign = u64::from(negative) << 63;
    if mantissa == 0 {
        return Some(f64::from_bits(sign));
    }
    if FAST_PATH && mantissa <= (1 << 53) {
        let magnitude = match exp10 {
            0 => Some(mantissa as f64),
            1..=22 => Some(mantissa as f64 * POW10_F64[exp10 as usize]),
            -22..=-1 => Some(mantissa as f64 / POW10_F64[(-exp10) as usize]),
            _ => None,
        };
        if let Some(magnitude) = magnitude {
            return Some(f64::from_bits(magnitude.to_bits() | sign));
        }
    }
    let (mantissa, power2) = eisel_f64(exp10, mantissa)?;
    Some(f64::from_bits(sign | (power2 << 52) | mantissa))
}

/// Parses the JSON number at the start of `bytes` as an `f64`.
///
/// Returns the value and the number of bytes consumed, or `None` if the
/// prefix is not a JSON number. Overflow yields an infinity, as `FromStr` does.
#[inline]
pub(crate) fn parse_f64(bytes: &[u8]) -> Option<(f64, usize)> {
    let scanned = scan(bytes)?;
    if !scanned.truncated {
        if let Some(value) = f64_from_parts(scanned.negative, scanned.mantissa, scanned.exp10) {
            return Some((value, scanned.len));
        }
    }
    let bits = slow::slow(
        &slow::F64,
        &bytes[..scanned.len],
        scanned.mantissa,
        scanned.exp10,
        scanned.truncated,
    );
    Some((
        f64::from_bits(bits | (u64::from(scanned.negative) << 63)),
        scanned.len,
    ))
}
/// [`parse_f64`] behind a call, for the callers that are not a typed float
/// hot path (untyped `Value` parsing, `Number::as_f64`): they would otherwise
/// each carry their own copy of the converter, a few hundred bytes of flash.
#[inline(never)]
pub(crate) fn parse_f64_outlined(bytes: &[u8]) -> Option<(f64, usize)> {
    parse_f64(bytes)
}
/// Parses the JSON number at the start of `bytes` as an `f32`, rounding
/// directly from the decimal digits (never through `f64`).
#[inline]
pub(crate) fn parse_f32(bytes: &[u8]) -> Option<(f32, usize)> {
    let scanned = scan(bytes)?;
    if !scanned.truncated {
        let sign = u32::from(scanned.negative) << 31;
        if scanned.mantissa == 0 {
            return Some((f32::from_bits(sign), scanned.len));
        }
        if FAST_PATH && scanned.mantissa <= (1 << 24) {
            let magnitude = match scanned.exp10 {
                0 => Some(scanned.mantissa as f32),
                1..=10 => Some(scanned.mantissa as f32 * POW10_F32[scanned.exp10 as usize]),
                -10..=-1 => Some(scanned.mantissa as f32 / POW10_F32[(-scanned.exp10) as usize]),
                _ => None,
            };
            if let Some(magnitude) = magnitude {
                return Some((f32::from_bits(magnitude.to_bits() | sign), scanned.len));
            }
        }
        if let Some((mantissa, power2)) = eisel_f32(scanned.exp10, scanned.mantissa) {
            return Some((
                f32::from_bits(sign | ((power2 as u32) << 23) | mantissa as u32),
                scanned.len,
            ));
        }
    }
    let bits = slow::slow(
        &slow::F32,
        &bytes[..scanned.len],
        scanned.mantissa,
        scanned.exp10,
        scanned.truncated,
    );
    Some((
        f32::from_bits(bits as u32 | (u32::from(scanned.negative) << 31)),
        scanned.len,
    ))
}

/// [`f64_from_parts`] for `f32`: the same steps [`parse_f32`] takes for a
/// token whose digits all fit `mantissa`. `None` means "uncertain, use the
/// slow path". (At the end of the file so that no line above it moves.)
#[inline]
pub(crate) fn f32_from_parts(negative: bool, mantissa: u64, exp10: i64) -> Option<f32> {
    let sign = u32::from(negative) << 31;
    if mantissa == 0 {
        return Some(f32::from_bits(sign));
    }
    if FAST_PATH && mantissa <= (1 << 24) {
        let magnitude = match exp10 {
            0 => Some(mantissa as f32),
            1..=10 => Some(mantissa as f32 * POW10_F32[exp10 as usize]),
            -10..=-1 => Some(mantissa as f32 / POW10_F32[(-exp10) as usize]),
            _ => None,
        };
        if let Some(magnitude) = magnitude {
            return Some(f32::from_bits(magnitude.to_bits() | sign));
        }
    }
    let (mantissa, power2) = eisel_f32(exp10, mantissa)?;
    Some(f32::from_bits(
        sign | ((power2 as u32) << 23) | mantissa as u32,
    ))
}
