//! The `Complex` probes, in a file of their own so that no line of main.rs
//! (and no panic location in the other probes) moves.
// Without a complex feature, nothing here is used.
#![allow(unused_imports)]

use core::hint::black_box;

use blazingly_json::Complex;

/// A sensor frame with one complex reading (an impedance, an I/Q sample).
#[cfg(feature = "complex_serde")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Frame<'a> {
    device: &'a str,
    seq: u64,
    z: Complex<f32>,
    ok: bool,
}

/// The same frame, its reading as `[re, im]` only (`with = "...::pair"`).
#[cfg(feature = "complex_pair")]
#[derive(serde::Serialize, serde::Deserialize)]
struct FramePair<'a> {
    device: &'a str,
    seq: u64,
    #[serde(with = "blazingly_json::complex::serde::pair")]
    z: Complex<f32>,
    ok: bool,
}

#[cfg(any(feature = "complex_serde", feature = "complex_pair"))]
static INPUT: &str = r#"{"device":"esp32-01","seq":1234,"z":[0.5,-1.25],"ok":true}"#;

/// Eight FFT bins as a flat `[re, im, re, im, ..]` array.
#[cfg(feature = "complex_vec")]
#[derive(serde::Serialize, serde::Deserialize)]
struct Spectrum {
    #[serde(with = "blazingly_json::complex::serde::interleaved")]
    bins: alloc::vec::Vec<Complex<f32>>,
}

#[cfg(feature = "complex_vec")]
static INPUT_VEC: &str =
    r#"{"bins":[1,0,0.5,-0.5,0.25,0.125,0,1,-1,0,0.5,0.5,0,-0.25,2,2]}"#;

/// The other spellings other libraries write: `{"real":..,"imag":..}`,
/// `"1+2j"`, `{"__complex__":true,..}`, a bare number.
#[cfg(feature = "complex_lenient")]
#[derive(serde::Deserialize)]
struct Loose {
    #[serde(with = "blazingly_json::complex::serde::lenient")]
    a: Complex<f64>,
    #[serde(with = "blazingly_json::complex::serde::lenient")]
    b: Complex<f64>,
}

#[cfg(feature = "complex_lenient")]
static INPUT_LENIENT: &str = r#"{"a":{"real":1.5,"imag":-2},"b":"0.5-1j"}"#;

fn sink<T>(value: T) {
    black_box(value);
}

pub(crate) fn run() {
    // A struct with a `Complex<f32>` field: parse and serialize back.
    #[cfg(feature = "complex_serde")]
    if let Ok(frame) = blazingly_json::from_str::<Frame>(black_box(INPUT)) {
        sink(blazingly_json::to_vec(&frame).ok());
    }
    #[cfg(feature = "complex_pair")]
    if let Ok(frame) = blazingly_json::from_str::<FramePair>(black_box(INPUT)) {
        sink(blazingly_json::to_vec(&frame).ok());
    }
    // Interleaved bins: parse, scale, serialize back.
    #[cfg(feature = "complex_vec")]
    if let Ok(mut spectrum) = blazingly_json::from_str::<Spectrum>(black_box(INPUT_VEC)) {
        for bin in &mut spectrum.bins {
            *bin = bin.scale(0.5);
        }
        sink(blazingly_json::to_vec(&spectrum).ok());
    }
    // Arithmetic only, no JSON: multiply, divide, conjugate, |z|².
    #[cfg(feature = "complex_arith")]
    {
        let a = Complex::new(black_box(1.5_f32), black_box(-2.0_f32));
        let b = Complex::new(black_box(0.25_f32), black_box(4.0_f32));
        let product = a * b;
        let quotient = a / b;
        sink((product, quotient, a.conj(), b.norm_sqr()));
    }
    #[cfg(feature = "complex_lenient")]
    if let Ok(loose) = blazingly_json::from_str::<Loose>(black_box(INPUT_LENIENT)) {
        sink((loose.a, loose.b));
    }
}
