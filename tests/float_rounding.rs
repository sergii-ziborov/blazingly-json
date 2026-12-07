//! The in-crate float path (Clinger, Eisel-Lemire, then `core`'s `FromStr`)
//! must round exactly like `str::parse`, for `f64`, `f32` and `Value`.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::float_cmp,
    clippy::format_push_string
)]

use blazingly_json::{from_str, Value};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn check(text: &str) {
    let want64 = text.parse::<f64>().unwrap();
    let got64 = from_str::<f64>(text);
    if want64.is_finite() {
        assert_eq!(got64.unwrap().to_bits(), want64.to_bits(), "f64 {text:?}");
        let array = format!("[{text}]");
        let got: Vec<f64> = from_str(&array).unwrap();
        assert_eq!(got[0].to_bits(), want64.to_bits(), "[f64] {text:?}");
        // An integer without a fraction or exponent is not a float in a Value.
        if text.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
            let value: Value = from_str(text).unwrap();
            assert_eq!(
                value.as_f64().map(f64::to_bits),
                Some(want64.to_bits()),
                "Value {text:?}"
            );
        }
    } else {
        assert!(got64.is_err(), "f64 overflow accepted {text:?}");
    }

    let want32 = text.parse::<f32>().unwrap();
    let got32 = from_str::<f32>(text);
    if want32.is_finite() {
        assert_eq!(got32.unwrap().to_bits(), want32.to_bits(), "f32 {text:?}");
    } else {
        assert!(got32.is_err(), "f32 overflow accepted {text:?}");
    }
}

#[test]
fn hard_cases_round_like_core() {
    for text in [
        "0.0",
        "-0.0",
        "0e999999",
        "1e22",
        "1e23",
        "9007199254740991.0",
        "9007199254740992.0",
        "9007199254740993.0",
        "9007199254740995.0",
        "5072339071437811.5",
        "-66777884353029164.0",
        "16777217.0",
        "16777219.0",
        "0.1",
        "0.3",
        "2.2250738585072011e-308",
        "2.2250738585072014e-308",
        "5e-324",
        "2.4703282292062327e-324",
        "2.4703282292062328e-324",
        "1.7976931348623157e308",
        "1.7976931348623159e308",
        "3.4028235e38",
        "3.4028236e38",
        "1.17549435e-38",
        "1.4e-45",
        "7.006492321624085e-46",
        "123456789012345678901234567890.123456789e-20",
        "0.3000000000000000444089209850062616169452667236328125",
        "2.00000000000000011102230246251565404236316680908203125",
        "2.00000000000000011102230246251565404236316680908203126",
    ] {
        check(text);
    }
}

#[test]
fn random_decimals_round_like_core() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    for _ in 0..60_000 {
        let digit_count = match rng.below(4) {
            0 => 1 + rng.below(6),
            1 => 15 + rng.below(5),
            2 => 17 + rng.below(3),
            _ => 1 + rng.below(25),
        } as usize;
        let mut digits: Vec<u8> = (0..digit_count)
            .map(|_| b'0' + u8::try_from(rng.below(10)).unwrap())
            .collect();
        digits[0] = b'1' + u8::try_from(rng.below(9)).unwrap();
        let point = usize::try_from(rng.below(digit_count as u64 + 1)).unwrap();
        let digits = String::from_utf8(digits).unwrap();
        let mut text = String::new();
        if rng.below(4) == 0 {
            text.push('-');
        }
        if point == 0 {
            text.push_str("0.");
            text.push_str(&digits);
        } else if point == digit_count {
            text.push_str(&digits);
        } else {
            text.push_str(&digits[..point]);
            text.push('.');
            text.push_str(&digits[point..]);
        }
        match rng.below(3) {
            0 => {}
            1 => text.push_str(&format!("e{}", rng.below(61) as i64 - 30)),
            _ => text.push_str(&format!("E{}", rng.below(301) as i64 - 150)),
        }
        check(&text);
    }
}

#[test]
fn exact_halfway_cases_round_to_even() {
    let mut rng = Rng(0x0BAD_5EED_0BAD_5EED);
    for _ in 0..20_000 {
        // f64: an integer exactly halfway between two doubles, and its neighbours.
        let bit_len = 54 + u32::try_from(rng.below(11)).unwrap();
        let mantissa = (1_u64 << 52) | (rng.next() >> 12);
        let halfway = (u128::from(mantissa) << (bit_len - 53)) | (1_u128 << (bit_len - 54));
        if halfway >> 64 != 0 {
            continue;
        }
        // Scaled by 5^t / 10^t, so negative exponents hit the tie as well.
        let t = u32::try_from(rng.below(5)).unwrap();
        for delta in [-1_i128, 0, 1] {
            let n = u128::try_from(i128::try_from(halfway).unwrap() + delta).unwrap();
            check(&format!("{n}.0"));
            if let Some(w) = n.checked_mul(5_u128.pow(t)) {
                if w >> 64 == 0 {
                    check(&format!("{w}e-{t}"));
                }
            }
        }
        // f32: 24-bit mantissa halfway.
        let bit_len = 25 + u32::try_from(rng.below(39)).unwrap();
        let mantissa = (1_u64 << 23) | (rng.next() >> 41);
        let halfway = (u128::from(mantissa) << (bit_len - 24)) | (1_u128 << (bit_len - 25));
        if halfway >> 64 == 0 {
            for delta in [-1_i128, 0, 1] {
                let n = u128::try_from(i128::try_from(halfway).unwrap() + delta).unwrap();
                check(&format!("{n}.0"));
            }
        }
    }
}

#[test]
fn syntax_rules_are_unchanged() {
    for bad in [
        "01", "-01", "1.", "1.e5", "1e", "1e+", "1E-", "-", "-.5", ".5", "+1", "NaN", "inf", "1_0",
    ] {
        assert!(from_str::<f64>(bad).is_err(), "accepted f64 {bad:?}");
        assert!(from_str::<f32>(bad).is_err(), "accepted f32 {bad:?}");
    }
    assert!(
        from_str::<f64>("1e999").is_err(),
        "overflow must be rejected"
    );
    assert!(from_str::<f32>("3.4028236e38").is_err());
    assert_eq!(from_str::<f64>("1e-999").unwrap(), 0.0);
}
