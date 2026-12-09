//! The in-crate float path (Clinger, Eisel-Lemire, then the in-crate exact
//! slow path) must round exactly like `str::parse`, for `f64`, `f32` and `Value`.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::float_cmp,
    clippy::format_push_string
)]

use blazingly_json::{from_str, DocValue, Document, Value};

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
        // Outside the 128-bit table, subnormal, and with more than 19 digits.
        "1.2345678901234567e-250",
        "9.8765432109876543e250",
        "2.2250738585072009e-308",
        "4.9406564584124654e-324",
        "1e-310",
        "123456789012345678901234567890e-330",
        "0.000000000000000000000000000000000000000000001e-290",
        "17976931348623157081452742373170435679807056752584499659891747680315726078002853876058955863276687817154045895351438246423432132688946418276846754670353751698604991057655128207624549009038932894407586850845513394230458323690322294816580855933212334827479782620414472316873817718091929988125040402618412485836",
        "1.7976931348623158079372897140530341507993413271003782693617377898044496829276475094664901797758721e308",
        "2.4703282292062327208791484184787836466868146132189381235985273108731211826609e-324",
        "2.4703282292062327208791484184787836466868146132189381235985273108731211826610e-324",
        "7.0064923216240853546186479164495806564013097093825788587853414194489554134293e-46",
        "7.0064923216240853546186479164495806564013097093825788587853414194489554134294e-46",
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

/// Every number token of a JSON text that is a float (has `.`, `e` or `E`).
fn float_tokens(json: &str) -> Vec<&str> {
    let bytes = json.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => {
                index += 1;
                while bytes[index] != b'"' {
                    index += if bytes[index] == b'\\' { 2 } else { 1 };
                }
                index += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = index;
                while index < bytes.len()
                    && matches!(bytes[index], b'0'..=b'9' | b'+' | b'-' | b'.' | b'e' | b'E')
                {
                    index += 1;
                }
                let token = &json[start..index];
                if token.bytes().any(|b| matches!(b, b'.' | b'e' | b'E')) {
                    tokens.push(token);
                }
            }
            _ => index += 1,
        }
    }
    tokens
}

fn value_floats(value: &Value, out: &mut Vec<u64>) {
    match value {
        Value::Number(number) if number.is_f64() => out.push(number.as_f64().unwrap().to_bits()),
        Value::Array(items) => items.iter().for_each(|item| value_floats(item, out)),
        Value::Object(map) => map.iter().for_each(|(_, item)| value_floats(item, out)),
        _ => {}
    }
}

fn doc_floats(value: DocValue<'_>, out: &mut Vec<u64>) {
    if let Some(elements) = value.is_array().then(|| value.elements()) {
        elements.for_each(|item| doc_floats(item, out));
    } else if value.is_object() {
        value
            .members()
            .for_each(|(_, member)| doc_floats(member, out));
    } else if let Some(number) = value.as_number() {
        if number.is_f64() {
            out.push(number.as_f64().unwrap().to_bits());
        }
    }
}

/// Every float in a realistic document parses bit-identically to `core`'s
/// `str::parse` as a typed `f64`, in a `Value` and in a `Document`.
#[test]
fn medium_document_floats_match_core_for_value_document_and_typed() {
    const MEDIUM: &str = include_str!("data/medium.json");
    let tokens = float_tokens(MEDIUM);
    assert!(tokens.len() > 100, "fixture lost its floats");
    let mut want: Vec<u64> = tokens
        .iter()
        .map(|token| token.parse::<f64>().unwrap().to_bits())
        .collect();

    // Typed `f64`, token by token and as one array in source order.
    for (token, bits) in tokens.iter().zip(&want) {
        assert_eq!(from_str::<f64>(token).unwrap().to_bits(), *bits, "{token}");
    }
    let typed: Vec<f64> = from_str(&format!("[{}]", tokens.join(","))).unwrap();
    let typed: Vec<u64> = typed.iter().map(|value| value.to_bits()).collect();
    assert_eq!(typed, want, "typed Vec<f64>");

    // `Value` and `Document`, token by token.
    for (token, bits) in tokens.iter().zip(&want) {
        let value: Value = from_str(token).unwrap();
        assert_eq!(
            value.as_f64().map(f64::to_bits),
            Some(*bits),
            "Value {token}"
        );
        let doc = Document::parse(token).unwrap();
        assert_eq!(
            doc.root().as_f64().map(f64::to_bits),
            Some(*bits),
            "Document {token}"
        );
    }

    // The whole document: same multiset of floats (map order differs).
    want.sort_unstable();
    let mut from_value = Vec::new();
    value_floats(&from_str::<Value>(MEDIUM).unwrap(), &mut from_value);
    from_value.sort_unstable();
    assert_eq!(from_value, want, "Value of the whole document");
    let mut from_doc = Vec::new();
    doc_floats(Document::parse(MEDIUM).unwrap().root(), &mut from_doc);
    from_doc.sort_unstable();
    assert_eq!(from_doc, want, "Document of the whole document");
}

/// Leading fraction zeros can cancel an exponent of any size; neither the
/// exponent digits nor `core`'s own exponent limit (about 2^16) may cut it.
#[test]
fn huge_exponents_cancelled_by_leading_zeros_stay_exact() {
    fn all_paths(text: &str, want: f64, want32: f32) {
        assert_eq!(
            from_str::<f64>(text).unwrap().to_bits(),
            want.to_bits(),
            "f64"
        );
        assert_eq!(
            from_str::<f32>(text).unwrap().to_bits(),
            want32.to_bits(),
            "f32"
        );
        let value: Value = from_str(text).unwrap();
        assert_eq!(value.as_f64().unwrap().to_bits(), want.to_bits(), "Value");
        let number: blazingly_json::Number = text.parse().unwrap();
        assert_eq!(number.as_f64().unwrap().to_bits(), want.to_bits(), "Number");
        let document = Document::parse(text).unwrap();
        assert_eq!(
            document.root().as_f64().unwrap().to_bits(),
            want.to_bits(),
            "Document"
        );
    }
    let zeros = "0".repeat(1_000_000);
    // The review's case: 5e9 written with a million leading fraction zeros.
    all_paths(&format!("0.{zeros}5e1000010"), 5e9, 5e9);
    // Past core's exponent limit with an exact mantissa (fast path), a
    // subnormal result (core fallback) and a truncated mantissa (core fallback).
    let zeros = "0".repeat(100_000);
    all_paths(&format!("0.{zeros}25e100001"), 2.5, 2.5);
    all_paths(&format!("-0.{zeros}5e99680"), -5e-321, -0.0);
    let digits = "12345678901234567890123";
    let want = digits.parse::<f64>().unwrap();
    let want32 = digits.parse::<f32>().unwrap();
    all_paths(&format!("0.{zeros}{digits}e100023"), want, want32);
    all_paths(&format!("1{zeros}.5e-100000"), 1.0, 1.0);
    all_paths(&format!("0.{zeros}e100000"), 0.0, 0.0);
    // Still out of range or zero when the exponent wins.
    assert!(from_str::<f64>(&format!("0.{zeros}5e200000")).is_err());
    assert_eq!(from_str::<f64>(&format!("5{zeros}e-300000")).unwrap(), 0.0);
}

/// An exponent that saturates the parser's i64 must not overflow once the
/// fraction digits are subtracted (a panic in builds with overflow checks).
#[test]
fn saturated_exponents_with_fraction_digits_do_not_overflow() {
    let cases: [(&str, f64); 6] = [
        ("1.25e-99999999999999999999", 0.0),
        ("1.25e-9223372036854775807", 0.0),
        ("1.25e-9223372036854775808", 0.0),
        ("-1.25e-18446744073709551616", -0.0),
        ("123456789.123456789e-9223372036854775807", 0.0),
        ("0.0e-9223372036854775807", 0.0),
    ];
    for (text, want) in cases {
        let value: f64 = from_str(text).unwrap();
        assert_eq!(value.to_bits(), want.to_bits(), "f64 {text}");
        let document = Document::parse(text).unwrap();
        assert_eq!(
            document.root().as_f64().unwrap().to_bits(),
            want.to_bits(),
            "Document {text}"
        );
        let array = format!("[{text}]");
        let document = Document::parse(&array).unwrap();
        assert_eq!(document.root().at(0).unwrap().as_f64(), Some(want));
        let value: Value = from_str(&array).unwrap();
        assert_eq!(value[0].as_f64(), Some(want));
    }
    for text in ["1.25e99999999999999999999", "1.25e9223372036854775807"] {
        assert!(from_str::<f64>(text).is_err(), "f64 {text}");
        // With `arbitrary_precision` a Document keeps any number as text.
        #[cfg(not(feature = "arbitrary_precision"))]
        assert!(Document::parse(text).is_err(), "Document {text}");
    }
}
