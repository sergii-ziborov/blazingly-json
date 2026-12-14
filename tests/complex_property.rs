//! Randomized round trips of `Complex` through every path, over arbitrary bit
//! patterns, and `f32` parts from random digit strings against `str::parse`.

use blazingly_json::{from_str, from_value, to_string, to_value, Complex, Decimal, Document};
use proptest::prelude::*;
use serde::{Deserialize, Serialize};

fn same64(a: f64, b: f64) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

/// `|z|`, computed here so that the test does not need the `std` methods.
fn modulus(z: Complex<f64>) -> f64 {
    z.re.hypot(z.im)
}

fn same32(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan())
}

fn any_f64() -> impl Strategy<Value = f64> {
    prop_oneof![
        any::<u64>().prop_map(f64::from_bits),
        any::<f64>(),
        Just(f64::NAN),
        Just(-0.0),
        Just(f64::INFINITY),
        Just(f64::NEG_INFINITY),
        Just(f64::MIN_POSITIVE),
        Just(5e-324),
    ]
}

fn any_f32() -> impl Strategy<Value = f32> {
    prop_oneof![
        any::<u32>().prop_map(f32::from_bits),
        any::<f32>(),
        Just(f32::NAN),
        Just(-0.0),
        Just(f32::INFINITY),
        Just(1e-45),
    ]
}

/// `Complex<T>` read through `object`, which asks for any value: the general
/// path, with no float fast path, to hold the default's against.
#[derive(Deserialize)]
#[serde(transparent)]
struct General<T: blazingly_json::ComplexPart>(
    #[serde(with = "blazingly_json::complex::serde::object")] Complex<T>,
);

/// An element of an array: a number token, well formed or not, or another
/// value, with whitespace around it.
fn element() -> impl Strategy<Value = String> {
    let token = prop_oneof![
        3 => "-?(0|[1-9][0-9]{0,24})(\\.[0-9]{1,26})?([eE][+-]?[0-9]{1,3})?",
        1 => "-{0,2}(0|00|0[1-9]|[1-9][0-9]{0,24}|)(\\.[0-9]{0,26})?([eE][+-]?[0-9]{0,4})?",
    ];
    let other = prop_oneof![
        Just("\"NaN\"".to_owned()),
        Just("\"-Infinity\"".to_owned()),
        Just("\"nan\"".to_owned()),
        Just("null".to_owned()),
        Just("true".to_owned()),
        Just("[1]".to_owned()),
        Just("1e400".to_owned()),
        Just("-1e-400".to_owned()),
        Just("+1".to_owned()),
        Just(".5".to_owned()),
    ];
    let ws = "[ \t\r\n]{0,2}";
    (ws, prop_oneof![4 => token, 1 => other], ws).prop_map(|(a, t, b)| format!("{a}{t}{b}"))
}

fn same_outcome<T: Copy + std::fmt::Debug>(
    fast: &blazingly_json::Result<Complex<T>>,
    general: &blazingly_json::Result<Complex<T>>,
    bits: impl Fn(T) -> u64,
) -> bool {
    match (fast, general) {
        (Ok(a), Ok(b)) => bits(a.re) == bits(b.re) && bits(a.im) == bits(b.im),
        (Err(a), Err(b)) => {
            a.to_string() == b.to_string() && a.line() == b.line() && a.column() == b.column()
        }
        _ => false,
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4096))]

    /// The default reads `[re, im]` with each float part parsed in place (a
    /// path of its own in the deserializer); the general path reads every
    /// array the same: the same bits, or the same error at the same place.
    #[test]
    fn float_fast_path_matches_the_general_path(
        open in "[ \t]{0,2}\\[",
        parts in prop_oneof![
            3 => proptest::collection::vec(element(), 2..=2),
            1 => proptest::collection::vec(element(), 0..4),
        ],
        close in prop_oneof![6 => Just("]"), 1 => Just(",]"), 1 => Just(""), 1 => Just("]x")],
    ) {
        let json = format!("{open}{}{close}", parts.join(","));
        let fast = from_str::<Complex<f64>>(&json);
        let general = from_str::<General<f64>>(&json).map(|g| g.0);
        prop_assert!(same_outcome(&fast, &general, f64::to_bits), "{json}: {fast:?} / {general:?}");
        let fast = from_str::<Complex<f32>>(&json);
        let general = from_str::<General<f32>>(&json).map(|g| g.0);
        prop_assert!(
            same_outcome(&fast, &general, |x: f32| u64::from(x.to_bits())),
            "{json}: {fast:?} / {general:?}"
        );
        let limited = blazingly_json::Limits { max_number: 8, max_depth: 1, ..blazingly_json::Limits::DEFAULT };
        let fast = blazingly_json::from_str_with::<Complex<f64>>(&json, limited);
        let general = blazingly_json::from_str_with::<General<f64>>(&json, limited).map(|g| g.0);
        prop_assert!(same_outcome(&fast, &general, f64::to_bits), "{json}: {fast:?} / {general:?}");
    }
}

#[derive(Serialize, Deserialize)]
struct Shapes {
    pair: Complex<f64>,
    #[serde(with = "blazingly_json::complex::serde::object")]
    object: Complex<f64>,
    #[serde(with = "blazingly_json::complex::serde::interleaved")]
    flat: Vec<Complex<f32>>,
    single: Complex<f32>,
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2048))]

    #[test]
    fn f64_round_trips_every_path(re in any_f64(), im in any_f64()) {
        let z = Complex::new(re, im);
        let json = to_string(&z).unwrap();
        let back: Complex<f64> = from_str(&json).unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{json}");
        let back: Complex<f64> = blazingly_json::from_slice(json.as_bytes()).unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{json}");
        let back: Complex<f64> = from_value(to_value(z).unwrap()).unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{json}");
        let back = to_value(z).unwrap().as_complex::<f64>().unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{json}");
        let back = Document::parse(&json).unwrap().root().as_complex::<f64>().unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{json}");
        let text = z.to_string();
        let back: Complex<f64> = text.parse().unwrap();
        prop_assert!(same64(back.re, re) && same64(back.im, im), "{text}");
        // serde_json reads what this crate writes, finite or not. (Not to the
        // bit: without its `float_roundtrip` feature it is not correctly
        // rounded; ci/complex-diff checks the bits with that feature on.)
        prop_assert!(serde_json::from_str::<Complex<f64>>(&json).is_ok(), "{json}");
    }

    #[test]
    fn f32_round_trips_every_path(re in any_f32(), im in any_f32()) {
        let z = Complex::new(re, im);
        let json = to_string(&z).unwrap();
        let back: Complex<f32> = from_str(&json).unwrap();
        prop_assert!(same32(back.re, re) && same32(back.im, im), "{json}");
        #[cfg(feature = "std")]
        {
            let back: Complex<f32> = blazingly_json::from_reader(json.as_bytes()).unwrap();
            prop_assert!(same32(back.re, re) && same32(back.im, im), "{json}");
        }
        let back: Complex<f32> = from_value(to_value(z).unwrap()).unwrap();
        prop_assert!(same32(back.re, re) && same32(back.im, im), "{json}");
        let back = Document::parse(&json).unwrap().root().as_complex::<f32>().unwrap();
        prop_assert!(same32(back.re, re) && same32(back.im, im), "{json}");
        let back: Complex<f32> = z.to_string().parse().unwrap();
        prop_assert!(same32(back.re, re) && same32(back.im, im));
    }

    #[test]
    fn shapes_round_trip(
        a in any_f64(), b in any_f64(),
        flat in proptest::collection::vec((any_f32(), any_f32()), 0..8),
        c in any_f32(), d in any_f32(),
    ) {
        let shapes = Shapes {
            pair: Complex::new(a, b),
            object: Complex::new(b, a),
            flat: flat.iter().map(|&(re, im)| Complex::new(re, im)).collect(),
            single: Complex::new(c, d),
        };
        let json = to_string(&shapes).unwrap();
        let back: Shapes = from_str(&json).unwrap();
        prop_assert!(same64(back.pair.re, a) && same64(back.pair.im, b));
        prop_assert!(same64(back.object.re, b) && same64(back.object.im, a));
        prop_assert_eq!(back.flat.len(), flat.len());
        for (got, &(re, im)) in back.flat.iter().zip(&flat) {
            prop_assert!(same32(got.re, re) && same32(got.im, im));
        }
        prop_assert!(same32(back.single.re, c) && same32(back.single.im, d));
    }

    #[test]
    fn integers_round_trip(a in any::<i64>(), b in any::<i64>(), c in any::<i128>(), d in any::<u8>()) {
        let z = Complex::new(a, b);
        prop_assert_eq!(from_str::<Complex<i64>>(&to_string(&z).unwrap()).unwrap(), z);
        prop_assert_eq!(z.to_string().parse::<Complex<i64>>().unwrap(), z);
        let w = Complex::new(c, c.wrapping_neg());
        prop_assert_eq!(from_str::<Complex<i128>>(&to_string(&w).unwrap()).unwrap(), w);
        prop_assert_eq!(w.to_string().parse::<Complex<i128>>().unwrap(), w);
        let u = Complex::new(d, d);
        prop_assert_eq!(from_str::<Complex<u8>>(&to_string(&u).unwrap()).unwrap(), u);
        // Checked arithmetic agrees with i128 arithmetic.
        let x = Complex::new(i128::from(a), i128::from(b));
        let product = Complex::new(a, b).checked_mul(Complex::new(b, a));
        let wide = x.checked_mul(Complex::new(i128::from(b), i128::from(a))).unwrap();
        let narrow = i64::try_from(wide.re).ok().zip(i64::try_from(wide.im).ok());
        prop_assert_eq!(product.map(|p| (p.re, p.im)), narrow);
    }

    #[test]
    fn decimals_round_trip_identically(m1 in -(10_i128.pow(30))..10_i128.pow(30), s1 in 0_u32..=20, m2 in any::<i64>(), s2 in 0_u32..=18) {
        let z = Complex::new(Decimal::new(m1, s1).unwrap(), Decimal::new(i128::from(m2), s2).unwrap());
        let json = to_string(&z).unwrap();
        let back: Complex<Decimal> = from_str(&json).unwrap();
        prop_assert!(back.re.is_identical(z.re) && back.im.is_identical(z.im), "{json}");
        let back: Complex<Decimal> = z.to_string().parse().unwrap();
        prop_assert!(back.re.is_identical(z.re) && back.im.is_identical(z.im));
        let back: Complex<Decimal> = from_value(to_value(z).unwrap()).unwrap();
        prop_assert!(back.re.is_identical(z.re) && back.im.is_identical(z.im));
    }

    /// Random digit strings, not just the shortest text of an `f32`: the
    /// inputs where rounding through `f64` first can go wrong.
    #[test]
    fn f32_from_random_digits_matches_str_parse(
        negative in any::<bool>(),
        int in "[1-9][0-9]{0,24}",
        frac in proptest::option::of("[0-9]{1,30}"),
        exp in proptest::option::of(-60_i32..60),
    ) {
        let mut text = String::new();
        if negative {
            text.push('-');
        }
        text.push_str(&int);
        if let Some(frac) = &frac {
            text.push('.');
            text.push_str(frac);
        }
        if let Some(exp) = exp {
            text.push('e');
            text.push_str(&exp.to_string());
        }
        let expected: f32 = text.parse().unwrap();
        let json = format!("[{text},{text}]");
        match from_str::<Complex<f32>>(&json) {
            Ok(z) => {
                prop_assert_eq!(z.re.to_bits(), expected.to_bits(), "{}", text);
                prop_assert_eq!(z.im.to_bits(), expected.to_bits(), "{}", text);
            }
            Err(_) => prop_assert!(expected.is_infinite(), "{}", text),
        }
        let parsed: Result<Complex<f32>, _> = text.parse();
        match parsed {
            Ok(z) => prop_assert_eq!(z.re.to_bits(), expected.to_bits(), "{}", text),
            Err(_) => prop_assert!(expected.is_infinite(), "{}", text),
        }
    }

    /// Lenient reads the text this crate prints, for every value.
    #[test]
    fn lenient_reads_display(re in any_f64(), im in any_f64()) {
        #[derive(Deserialize)]
        struct L {
            #[serde(with = "blazingly_json::complex::serde::lenient")]
            z: Complex<f64>,
        }
        let z = Complex::new(re, im);
        let json = format!(r#"{{"z":{}}}"#, to_string(&z.to_string()).unwrap());
        let back: L = from_str(&json).unwrap();
        prop_assert!(same64(back.z.re, re) && same64(back.z.im, im), "{json}");
    }

    /// Division: the quotient times the divisor gives back the dividend to a
    /// few ulps of its modulus, wherever nothing overflows.
    #[test]
    fn division_is_accurate(a in -1e100..1e100_f64, b in -1e100..1e100_f64, c in -1e100..1e100_f64, d in -1e100..1e100_f64) {
        let z = Complex::new(a, b);
        let w = Complex::new(c, d);
        prop_assume!(modulus(w) > 1e-200);
        let q = z / w;
        let back = q * w;
        let scale = modulus(z).max(modulus(q) * modulus(w));
        prop_assume!(scale.is_finite() && scale > 0.0);
        let error = modulus(back - z) / scale;
        prop_assert!(error < 8.0 * f64::EPSILON, "{z:?} / {w:?} = {q:?}: {error:e}");
    }
}
