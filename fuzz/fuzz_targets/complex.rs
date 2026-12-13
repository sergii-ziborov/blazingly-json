#![no_main]

//! `Complex` from arbitrary text: the strict and lenient readers, the text
//! form and `Value::as_complex` never panic; whatever is read writes back and
//! reads back the same, bit for bit.

use blazingly_json::{Complex, Value};
use libfuzzer_sys::fuzz_target;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(transparent)]
struct Lenient(#[serde(with = "blazingly_json::complex::serde::lenient")] Complex<f64>);

fn same(a: Complex<f64>, b: Complex<f64>) -> bool {
    let bits = |x: f64| if x.is_nan() { u64::MAX } else { x.to_bits() };
    bits(a.re) == bits(b.re) && bits(a.im) == bits(b.im)
}

fn round_trip(z: Complex<f64>) {
    let json = blazingly_json::to_string(&z).unwrap();
    let back: Complex<f64> = blazingly_json::from_str(&json).unwrap();
    assert!(same(z, back), "{json}");
    let text = z.to_string();
    let back: Complex<f64> = text.parse().unwrap();
    assert!(same(z, back), "{text}");
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        let _ = blazingly_json::from_slice::<Complex<f64>>(data);
        return;
    };
    let strict = blazingly_json::from_str::<Complex<f64>>(text);
    let slice = blazingly_json::from_slice::<Complex<f64>>(data);
    match (&strict, &slice) {
        (Ok(a), Ok(b)) => assert!(same(*a, *b)),
        (Err(_), Err(_)) => {}
        _ => panic!("from_str/from_slice disagree: {strict:?} vs {slice:?}"),
    }
    if let Ok(z) = strict {
        round_trip(z);
        // What the strict reader takes, the lenient one takes the same.
        let lenient = blazingly_json::from_str::<Lenient>(text).unwrap();
        assert!(same(z, lenient.0));
    }
    if let Ok(Lenient(z)) = blazingly_json::from_str::<Lenient>(text) {
        round_trip(z);
    }
    if let Ok(z) = text.parse::<Complex<f64>>() {
        round_trip(z);
    }
    if let Ok(z) = text.parse::<Complex<i64>>() {
        assert_eq!(z.to_string().parse::<Complex<i64>>().unwrap(), z);
    }
    if let Ok(value) = blazingly_json::from_str::<Value>(text) {
        if let Some(z) = value.as_complex::<f64>() {
            round_trip(z);
        }
        let _ = value.as_complex::<f32>();
        let _ = value.as_complex::<u8>();
    }
    let _ = blazingly_json::from_str::<Complex<f32>>(text);
    let _ = blazingly_json::from_str::<Complex<i32>>(text);
    let _ = blazingly_json::from_str::<Complex<blazingly_json::Decimal>>(text);
});
