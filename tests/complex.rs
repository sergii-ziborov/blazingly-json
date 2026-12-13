//! `Complex`: the wire format, the strict and lenient reads row by row with
//! their messages and positions, the `with` modules, the text form, `Value`,
//! `Document`, streaming, and the paths that must agree.
#![allow(
    clippy::float_cmp,
    clippy::items_after_statements,
    clippy::many_single_char_names,
    clippy::needless_raw_string_hashes,
    clippy::too_many_lines
)]

use blazingly_json::complex::{
    self, from_interleaved, interleave, to_interleaved, ParseComplexErrorKind,
};
use blazingly_json::{
    from_str, from_value, to_string, to_value, Complex, Decimal, Document, Value,
};
use serde::{Deserialize, Serialize};

type C64 = Complex<f64>;
type C32 = Complex<f32>;

fn c(re: f64, im: f64) -> C64 {
    Complex::new(re, im)
}

fn same_bits(a: C64, b: C64) -> bool {
    a.re.to_bits() == b.re.to_bits() && a.im.to_bits() == b.im.to_bits()
        || (a.re.is_nan() && b.re.is_nan() && a.im.to_bits() == b.im.to_bits())
        || (a.im.is_nan() && b.im.is_nan() && a.re.to_bits() == b.re.to_bits())
        || (a.is_nan() && b.is_nan() && a.re.is_nan() == b.re.is_nan())
}

// ---------------------------------------------------------------- writing

#[test]
fn writes_a_pair_like_num_complex() {
    assert_eq!(to_string(&c(1.5, -2.0)).unwrap(), "[1.5,-2.0]");
    assert_eq!(to_string(&Complex::new(1_i32, -2)).unwrap(), "[1,-2]");
    assert_eq!(to_string(&Complex::new(1.5_f32, 0.1)).unwrap(), "[1.5,0.1]");
    let d = Complex::new("1.50".parse::<Decimal>().unwrap(), "-2".parse().unwrap());
    assert_eq!(to_string(&d).unwrap(), r#"["1.50","-2"]"#);
    assert_eq!(
        blazingly_json::to_string_pretty(&c(1.0, 2.0)).unwrap(),
        "[\n  1.0,\n  2.0\n]"
    );
}

#[test]
fn writes_non_finite_parts_as_zarr_strings_never_null() {
    assert_eq!(
        to_string(&c(f64::NAN, f64::INFINITY)).unwrap(),
        r#"["NaN","Infinity"]"#
    );
    assert_eq!(
        to_string(&Complex::new(f32::NEG_INFINITY, -0.0)).unwrap(),
        r#"["-Infinity",-0.0]"#
    );
    // Back again, the sign of zero included.
    let back: C64 = from_str(r#"["-Infinity",-0.0]"#).unwrap();
    assert!(same_bits(back, c(f64::NEG_INFINITY, -0.0)));
    let nan: C64 = from_str(r#"["NaN","NaN"]"#).unwrap();
    assert!(nan.re.is_nan() && nan.im.is_nan());
}

#[test]
fn finite_refuses_non_finite_both_ways() {
    #[derive(Serialize, Deserialize, Debug)]
    struct S {
        #[serde(with = "blazingly_json::complex::serde::finite")]
        z: C64,
        #[serde(with = "blazingly_json::complex::serde::finite::option", default)]
        w: Option<C32>,
    }
    let ok = S {
        z: c(1.0, 2.0),
        w: Some(Complex::new(3.0, 4.0)),
    };
    assert_eq!(to_string(&ok).unwrap(), r#"{"z":[1.0,2.0],"w":[3.0,4.0]}"#);
    let bad = S {
        z: c(f64::NAN, 0.0),
        w: None,
    };
    let message = to_string(&bad).unwrap_err().to_string();
    assert!(message.contains("NaN or infinite"), "{message}");
    let error = from_str::<S>(r#"{"z":[1,"Infinity"]}"#).unwrap_err();
    assert!(error.to_string().contains("NaN or infinite"), "{error}");
    assert_eq!(error.column(), 18);
    assert!(from_str::<S>(r#"{"z":[1,2],"w":["NaN",0]}"#).is_err());
    let none: S = from_str(r#"{"z":[1,2],"w":null}"#).unwrap();
    assert!(none.w.is_none());
}

#[test]
fn object_writes_re_im() {
    #[derive(Serialize, Deserialize)]
    struct S {
        #[serde(with = "blazingly_json::complex::serde::object")]
        z: C64,
        #[serde(with = "blazingly_json::complex::serde::object::option")]
        w: Option<Complex<i64>>,
    }
    let s = S {
        z: c(1.0, f64::NAN),
        w: Some(Complex::new(-3, 4)),
    };
    let json = to_string(&s).unwrap();
    assert_eq!(json, r#"{"z":{"re":1.0,"im":"NaN"},"w":{"re":-3,"im":4}}"#);
    let back: S = from_str(&json).unwrap();
    assert!(back.z.im.is_nan());
    assert_eq!(back.w, Some(Complex::new(-3, 4)));
    let back: S = from_str(r#"{"z":[1,2],"w":null}"#).unwrap();
    assert_eq!(back.z, c(1.0, 2.0));
    assert!(back.w.is_none());
    // `object` reads the object form through serde's buffer and through
    // another crate's deserializer too, where the default reads `[re, im]`.
    #[derive(Deserialize)]
    struct Flat {
        #[serde(flatten)]
        s: S,
    }
    let back: Flat = from_str(&json).unwrap();
    assert!(back.s.z.im.is_nan());
    let back: S = serde_json::from_str(r#"{"z":{"re":1.0,"im":2.0},"w":null}"#).unwrap();
    assert_eq!(back.z, c(1.0, 2.0));
    let reordered: Flat = from_str(r#"{"z":{"im":2,"re":1},"w":{"re":-3,"im":4}}"#).unwrap();
    assert_eq!(reordered.s.z, c(1.0, 2.0));
}

// ---------------------------------------------------------------- strict reading

#[test]
fn strict_accepts_the_standard_shapes() {
    let rows: &[(&str, C64)] = &[
        ("[1,2]", c(1.0, 2.0)),
        (" [ 1.5 , -2e3 ] ", c(1.5, -2000.0)),
        (r#"{"re":1,"im":2}"#, c(1.0, 2.0)),
        (r#"{"im":2,"re":1}"#, c(1.0, 2.0)),
        (r#"{"mathjs":"Complex","re":1,"im":-2}"#, c(1.0, -2.0)),
        (r#"{"re":1,"im":-2,"mathjs":"Complex"}"#, c(1.0, -2.0)),
        (
            r#"["Infinity","-Infinity"]"#,
            c(f64::INFINITY, f64::NEG_INFINITY),
        ),
        (
            "[18446744073709551616,-1]",
            c(18_446_744_073_709_551_616.0, -1.0),
        ),
    ];
    for (json, expected) in rows {
        let got: C64 = from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        assert_eq!(got, *expected, "{json}");
    }
}

/// Every row: the input, a piece of the message, and the column.
#[test]
fn strict_rejects_with_a_message_and_a_position() {
    let rows: &[(&str, &str, usize)] = &[
        ("[]", "invalid length 0", 2),
        ("[1]", "invalid length 1", 3),
        ("[1,2,3]", "exactly 2 elements", 7),
        ("null", "invalid type: null", 4),
        // With `arbitrary_precision` the number arrives as its text: "invalid
        // type: a number".
        ("1.5", "invalid type:", 3),
        ("7", "invalid type: integer `7`", 1),
        (r#""1+2i""#, "invalid type: string \"1+2i\"", 6),
        ("[1,null]", "invalid type: null", 7),
        ("[null,1]", "invalid type: null", 5),
        (r#"{"re":1,"re":2,"im":3}"#, "duplicate field `re`", 12),
        (r#"{"re":1,"real":2}"#, "unknown field `real`", 14),
        (r#"{"re":1}"#, "missing field `im`", 8),
        (r#"{"im":1}"#, "missing field `re`", 8),
        (r#"{}"#, "missing field `re`", 2),
        (
            r#"{"mathjs":"complex","re":1,"im":2}"#,
            "invalid value: string \"complex\"",
            19,
        ),
        (r#"["nan",0]"#, "invalid value: string \"nan\"", 6),
        (r#"["inf",0]"#, "invalid value: string \"inf\"", 6),
        (r#"["0x7ff8000000000000",0]"#, "hex", 21),
        (r#"["1.5",0]"#, "invalid value: string \"1.5\"", 6),
        ("[1e999,0]", "out of range", 6),
        ("[true,0]", "invalid type: boolean", 5),
        ("[[1],0]", "invalid type: sequence", 2),
        ("[1,2", "expected `,`", 5),
    ];
    for (json, piece, column) in rows {
        let error = from_str::<C64>(json).unwrap_err();
        let message = error.to_string();
        assert!(message.contains(piece), "{json}: {message}");
        assert_eq!(error.line(), 1, "{json}: {message}");
        assert_eq!(error.column(), *column, "{json}: {message}");
    }
}

#[test]
fn each_part_follows_its_own_type() {
    assert_eq!(
        from_str::<Complex<i32>>("[1,-2]").unwrap(),
        Complex::new(1, -2)
    );
    for json in [
        "[1.5,0]",
        "[1.0,0]",
        "[1e2,0]",
        "[2147483648,0]",
        r#"["NaN",0]"#,
    ] {
        assert!(from_str::<Complex<i32>>(json).is_err(), "{json}");
    }
    assert!(from_str::<Complex<u8>>("[256,0]").is_err());
    assert!(from_str::<Complex<u8>>("[-1,0]").is_err());
    assert_eq!(
        from_str::<Complex<i128>>("[-170141183460469231731687303715884105728,1]").unwrap(),
        Complex::new(i128::MIN, 1)
    );
    let d: Complex<Decimal> = from_str(r#"[19.90,"-0.050"]"#).unwrap();
    assert!(d.re.is_identical("19.90".parse().unwrap()));
    assert!(d.im.is_identical("-0.050".parse().unwrap()));
    // A `Decimal` part never comes from a binary float: `from_value` holds f64s.
    // (With `arbitrary_precision` the `Value` keeps the text, and it is exact.)
    let value: Value = from_str("[19.9,1]").unwrap();
    let read = from_value::<Complex<Decimal>>(value);
    if cfg!(feature = "arbitrary_precision") {
        assert!(read.unwrap().re.is_identical("19.9".parse().unwrap()));
    } else {
        let error = read.unwrap_err().to_string();
        assert!(error.contains("binary float"), "{error}");
    }
    // `f32`: out of range is an error, not an infinity.
    assert!(from_str::<C32>("[1e39,0]").is_err());
    assert_eq!(from_str::<C32>("[3.4028235e38,0]").unwrap().re, f32::MAX);
}

/// The one input where reading through `f64` first rounds twice: the text is
/// a hair above the midpoint between `1` and the next `f32`, so the correct
/// `f32` is the upper one, but the nearest `f64` is the midpoint itself, which
/// then rounds to even (down).
#[test]
fn f32_parts_are_rounded_once() {
    let text = "1.0000000596046447753906250001";
    let expected: f32 = text.parse().unwrap();
    assert_eq!(expected.to_bits(), 0x3F80_0001);
    #[allow(clippy::cast_possible_truncation)]
    let twice = text.parse::<f64>().unwrap() as f32;
    assert_eq!(twice, 1.0, "the double rounding this test is about");

    let json = format!("[{text},-{text}]");
    let z: C32 = from_str(&json).unwrap();
    assert_eq!(z, Complex::new(expected, -expected));
    let z: C32 = blazingly_json::from_slice(json.as_bytes()).unwrap();
    assert_eq!(z, Complex::new(expected, -expected));
    #[cfg(feature = "std")]
    {
        let z: C32 = blazingly_json::from_reader(json.as_bytes()).unwrap();
        assert_eq!(z, Complex::new(expected, -expected));
    }
    let z: C32 = format!("{text}-{text}i").parse().unwrap();
    assert_eq!(z, Complex::new(expected, -expected));
    let z: C32 = from_str(&format!(r#"{{"im":{text},"re":{text}}}"#)).unwrap();
    assert_eq!(z, Complex::new(expected, expected));
    #[derive(Deserialize)]
    struct Interleaved {
        #[serde(with = "blazingly_json::complex::serde::interleaved")]
        bins: Vec<C32>,
    }
    let s: Interleaved = from_str(&format!(r#"{{"bins":[{text},{text}]}}"#)).unwrap();
    assert_eq!(s.bins, [Complex::new(expected, expected)]);
}

#[test]
fn negative_zero_survives_every_path() {
    let z = c(-0.0, -0.0);
    let json = to_string(&z).unwrap();
    assert_eq!(json, "[-0.0,-0.0]");
    let back: C64 = from_str(&json).unwrap();
    assert!(back.re.is_sign_negative() && back.im.is_sign_negative());
    let back: C64 = from_value(to_value(z).unwrap()).unwrap();
    assert!(back.re.is_sign_negative() && back.im.is_sign_negative());
    let text = z.to_string();
    assert_eq!(text, "-0-0i");
    let back: C64 = text.parse().unwrap();
    assert!(back.re.is_sign_negative() && back.im.is_sign_negative());
    let back = Document::parse(&json)
        .unwrap()
        .root()
        .as_complex::<f64>()
        .unwrap();
    assert!(back.re.is_sign_negative() && back.im.is_sign_negative());
}

// ---------------------------------------------------------------- lenient

#[derive(Deserialize, Debug)]
struct Lenient<T: blazingly_json::ComplexPart> {
    #[serde(with = "blazingly_json::complex::serde::lenient")]
    z: Complex<T>,
}

fn lenient<T: blazingly_json::ComplexPart>(z: &str) -> blazingly_json::Result<Complex<T>> {
    from_str::<Lenient<T>>(&format!(r#"{{"z":{z}}}"#)).map(|s| s.z)
}

#[test]
fn lenient_accepts_what_other_tools_write() {
    let rows: &[(&str, C64)] = &[
        ("[1,2]", c(1.0, 2.0)),
        ("1.5", c(1.5, 0.0)),
        ("-3", c(-3.0, 0.0)),
        (r#""1+2i""#, c(1.0, 2.0)),
        (r#""(1+2j)""#, c(1.0, 2.0)),
        (r#""3-4.5j""#, c(3.0, -4.5)),
        (r#""-i""#, c(0.0, -1.0)),
        (r#""1 + 2i""#, c(1.0, 2.0)),
        (r#""2i+1""#, c(1.0, 2.0)),
        (r#""1e3-1e-3i""#, c(1000.0, -0.001)),
        (r#"{"real":1,"imag":2}"#, c(1.0, 2.0)),
        (
            r#"{"Real":1,"Imaginary":2,"Magnitude":2.23606797749979,"Phase":1.1071487177940904}"#,
            c(1.0, 2.0),
        ),
        (r#"{"re":1,"imaginary":2}"#, c(1.0, 2.0)),
        (r#"{"__complex__":[1,2]}"#, c(1.0, 2.0)),
        (r#"{"__complex__":true,"real":1,"imag":2}"#, c(1.0, 2.0)),
        (r#"{"real":1,"imag":2,"__complex__":true}"#, c(1.0, 2.0)),
        (r#"{"mathjs":"Complex","re":1,"im":2}"#, c(1.0, 2.0)),
        (r#"["inf","-INF"]"#, c(f64::INFINITY, f64::NEG_INFINITY)),
        (
            r#"["Infinity","-infinity"]"#,
            c(f64::INFINITY, f64::NEG_INFINITY),
        ),
    ];
    for (json, expected) in rows {
        let got = lenient::<f64>(json).unwrap_or_else(|e| panic!("{json}: {e}"));
        assert_eq!(got, *expected, "{json}");
    }
    let nan = lenient::<f64>(r#""nan+nanj""#).unwrap();
    assert!(nan.re.is_nan() && nan.im.is_nan());
    assert_eq!(lenient::<i32>(r#""-7+2i""#).unwrap(), Complex::new(-7, 2));
    assert_eq!(lenient::<i32>("5").unwrap(), Complex::new(5, 0));
    let d = lenient::<Decimal>("19.9").unwrap();
    assert!(d.re.is_identical("19.9".parse().unwrap()));
}

#[test]
fn lenient_still_rejects_what_is_not_a_complex_number() {
    let rows: &[(&str, &str)] = &[
        ("null", "invalid type: null"),
        ("[1,2,3]", "exactly 2 elements"),
        (r#""1+2""#, "syntax"),
        (r#""1i+2i""#, "syntax"),
        (r#""""#, "syntax"),
        (r#"{"re":1,"real":2,"im":0}"#, "duplicate field `re`"),
        (r#"{"imag":1,"im":2,"re":0}"#, "duplicate field `im`"),
        (r#"{"re":1,"im":2,"other":3}"#, "unknown field `other`"),
        (
            r#"{"__complex__":false,"real":1,"imag":2}"#,
            "invalid value",
        ),
        (r#"{"__complex__":[1,2],"re":1}"#, "whole value"),
        (r#"["0x7ff8000000000001",0]"#, "hex"),
    ];
    for (json, piece) in rows {
        let message = lenient::<f64>(json).unwrap_err().to_string();
        assert!(message.contains(piece), "{json}: {message}");
    }
    assert!(lenient::<i32>("1.5").is_err());
    assert!(lenient::<i32>(r#""1.5+2i""#).is_err());
    assert!(lenient::<i32>(r#""nan""#).is_err());
}

#[test]
fn lenient_option() {
    #[derive(Deserialize, Serialize)]
    struct S {
        #[serde(with = "blazingly_json::complex::serde::lenient::option")]
        z: Option<C64>,
    }
    let s: S = from_str(r#"{"z":"1-1j"}"#).unwrap();
    assert_eq!(s.z, Some(c(1.0, -1.0)));
    let s: S = from_str(r#"{"z":null}"#).unwrap();
    assert!(s.z.is_none());
    assert_eq!(
        to_string(&S {
            z: Some(c(1.0, 2.0))
        })
        .unwrap(),
        r#"{"z":[1.0,2.0]}"#
    );
}

// ---------------------------------------------------------------- interleaved

#[test]
fn interleaved_flat_arrays() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct S {
        #[serde(with = "blazingly_json::complex::serde::interleaved")]
        a: Vec<Complex<i32>>,
        #[serde(with = "blazingly_json::complex::serde::interleaved::option")]
        b: Option<Vec<C64>>,
    }
    let s = S {
        a: vec![Complex::new(1, 2), Complex::new(3, -4)],
        b: Some(vec![c(f64::INFINITY, 0.5)]),
    };
    let json = to_string(&s).unwrap();
    assert_eq!(json, r#"{"a":[1,2,3,-4],"b":["Infinity",0.5]}"#);
    assert_eq!(from_str::<S>(&json).unwrap(), s);
    let empty: S = from_str(r#"{"a":[],"b":null}"#).unwrap();
    assert_eq!(empty.a.len(), 0);
    let error = from_str::<S>(r#"{"a":[1,2,3],"b":null}"#).unwrap_err();
    assert!(error.to_string().contains("even number"), "{error}");
    #[derive(Serialize)]
    struct Borrowed<'a> {
        #[serde(serialize_with = "blazingly_json::complex::serde::interleaved::slice::serialize")]
        a: &'a [Complex<u8>],
    }
    let a = [Complex::new(1_u8, 2)];
    assert_eq!(to_string(&Borrowed { a: &a }).unwrap(), r#"{"a":[1,2]}"#);
}

#[test]
fn slice_helpers() {
    let z = from_interleaved(&[1.0, 2.0, 3.0, 4.0]).unwrap();
    assert_eq!(z, [c(1.0, 2.0), c(3.0, 4.0)]);
    assert_eq!(to_interleaved(&z), [1.0, 2.0, 3.0, 4.0]);
    assert!(interleave(&z).eq([1.0, 2.0, 3.0, 4.0]));
    assert_eq!(interleave(&z).len(), 4);
    let error = from_interleaved(&[1, 2, 3]).unwrap_err();
    assert_eq!(error.length(), 3);
    assert!(error.to_string().contains("even length"));
    let mut out = vec![c(9.0, 9.0)];
    assert!(complex::extend_from_interleaved(&mut out, &[1.0]).is_err());
    assert_eq!(out.len(), 1);
    complex::extend_from_interleaved(&mut out, &[1.0, 2.0]).unwrap();
    assert_eq!(out.len(), 2);
    let mut flat = vec![0.0];
    complex::extend_interleaved(&mut flat, &out);
    assert_eq!(flat, [0.0, 9.0, 9.0, 1.0, 2.0]);
}

// ---------------------------------------------------------------- text

#[test]
fn display_and_parse_round_trip() {
    let rows: &[(C64, &str)] = &[
        (c(1.0, 2.0), "1+2i"),
        (c(1.0, -2.0), "1-2i"),
        (c(-1.5, 0.0), "-1.5+0i"),
        (c(0.0, -0.0), "0-0i"),
        (c(f64::INFINITY, f64::NAN), "inf+NaNi"),
    ];
    for (z, text) in rows {
        assert_eq!(z.to_string(), *text);
        let back: C64 = text.parse().unwrap();
        assert!(same_bits(back, *z), "{text}");
    }
    let huge = c(1e300, 1e-300);
    assert_eq!(huge.to_string(), format!("{}+{}i", 1e300, 1e-300));
    assert!(same_bits(huge.to_string().parse().unwrap(), huge));
    assert_eq!(format!("{:.2}", c(1.0, -0.5)), "1.00-0.50i");
    assert_eq!(Complex::new(i8::MIN, i8::MIN).to_string(), "-128-128i");
    assert_eq!(
        Complex::new("1.50".parse::<Decimal>().unwrap(), "-0.10".parse().unwrap()).to_string(),
        "1.50-0.10i"
    );
}

#[test]
fn parses_python_r_matlab_and_numpy_text() {
    let rows: &[(&str, C64)] = &[
        ("(1+2j)", c(1.0, 2.0)),
        ("(-0-0j)", c(-0.0, -0.0)),
        ("1j", c(0.0, 1.0)),
        ("-1J", c(0.0, -1.0)),
        ("(1e+300+1j)", c(1e300, 1.0)),
        ("infj", c(0.0, f64::INFINITY)),
        ("(inf-infj)", c(f64::INFINITY, f64::NEG_INFINITY)),
        ("1+2i", c(1.0, 2.0)),
        ("1.0000 + 2.0000i", c(1.0, 2.0)),
        ("  3  ", c(3.0, 0.0)),
        ("i", c(0.0, 1.0)),
        ("+i", c(0.0, 1.0)),
        ("2.5e-3i", c(0.0, 0.0025)),
        ("-2i - 1", c(-1.0, -2.0)),
        ("( 1 - 2i )", c(1.0, -2.0)),
        ("Infinity-NaNi", c(f64::INFINITY, f64::NAN)),
    ];
    for (text, expected) in rows {
        let got: C64 = text.parse().unwrap_or_else(|e| panic!("{text}: {e}"));
        assert!(
            same_bits(got, *expected) || got == *expected,
            "{text}: {got:?} != {expected:?}"
        );
    }
}

#[test]
fn text_errors_have_kinds() {
    let rows: &[(&str, ParseComplexErrorKind)] = &[
        ("", ParseComplexErrorKind::Syntax),
        ("()", ParseComplexErrorKind::Syntax),
        ("(1+2i", ParseComplexErrorKind::Syntax),
        ("1+2i)", ParseComplexErrorKind::Syntax),
        ("1+2", ParseComplexErrorKind::Syntax),
        ("1i+2i", ParseComplexErrorKind::Syntax),
        ("1 2i", ParseComplexErrorKind::Syntax),
        ("01+2i", ParseComplexErrorKind::Syntax),
        (".5", ParseComplexErrorKind::Syntax),
        ("1.+2i", ParseComplexErrorKind::Syntax),
        ("1e+i", ParseComplexErrorKind::Syntax),
        ("1++2i", ParseComplexErrorKind::Syntax),
        ("ii", ParseComplexErrorKind::Syntax),
        ("1+2k", ParseComplexErrorKind::Syntax),
        ("nanx", ParseComplexErrorKind::Syntax),
        ("1e999", ParseComplexErrorKind::OutOfRange),
    ];
    for (text, kind) in rows {
        let error = text.parse::<C64>().unwrap_err();
        assert_eq!(error.kind(), *kind, "{text}");
    }
    assert_eq!(
        "1.5".parse::<Complex<i32>>().unwrap_err().kind(),
        ParseComplexErrorKind::NotAnInteger
    );
    assert_eq!(
        "300".parse::<Complex<u8>>().unwrap_err().kind(),
        ParseComplexErrorKind::OutOfRange
    );
    assert_eq!(
        "-1i".parse::<Complex<u8>>().unwrap_err().kind(),
        ParseComplexErrorKind::OutOfRange
    );
    assert_eq!(
        "nan".parse::<Complex<i64>>().unwrap_err().kind(),
        ParseComplexErrorKind::NotFinite
    );
    assert_eq!(
        "inf".parse::<Complex<Decimal>>().unwrap_err().kind(),
        ParseComplexErrorKind::NotFinite
    );
    assert_eq!(
        "-170141183460469231731687303715884105728i"
            .parse::<Complex<i128>>()
            .unwrap(),
        Complex::new(0, i128::MIN)
    );
    let error: blazingly_json::Error = "x".parse::<C64>().unwrap_err().into();
    assert!(error.to_string().contains("complex"), "{error}");
}

// ---------------------------------------------------------------- Value, Document

#[test]
fn value_and_document() {
    let z = c(1.5, f64::NEG_INFINITY);
    let value = to_value(z).unwrap();
    assert_eq!(value, blazingly_json::json!([1.5, "-Infinity"]));
    assert_eq!(value.as_complex::<f64>(), Some(z));
    assert_eq!(from_value::<C64>(value.clone()).unwrap(), z);
    assert_eq!(C64::deserialize(&value).unwrap(), z);
    let object: Value = from_str(r#"{"mathjs":"Complex","re":1.5,"im":"-Infinity"}"#).unwrap();
    assert_eq!(C64::deserialize(&object).unwrap(), z);
    assert_eq!(C64::deserialize(object.as_object().unwrap()).unwrap(), z);
    let json = blazingly_json::json!({"z": z, "list": [z, z]});
    assert_eq!(json["z"], value);

    let doc = Document::parse(
        r#"{"a":[1,2],"b":{"im":-1,"re":0.5},"c":[1,2,3],"d":{"re":1,"im":2,"x":0},
            "e":{"re":1,"re":2,"im":0},"f":["NaN","Infinity"],"g":{"mathjs":"Complex","re":1,"im":2},
            "h":[1.5,0]}"#,
    )
    .unwrap();
    let root = doc.root();
    let get = |key: &str| root.get(key).unwrap();
    assert_eq!(get("a").as_complex::<f64>(), Some(c(1.0, 2.0)));
    assert_eq!(get("a").as_complex::<u8>(), Some(Complex::new(1, 2)));
    assert_eq!(get("b").as_complex::<f64>(), Some(c(0.5, -1.0)));
    assert_eq!(get("c").as_complex::<f64>(), None);
    assert_eq!(get("d").as_complex::<f64>(), None);
    assert_eq!(get("e").as_complex::<f64>(), None);
    assert!(get("f").as_complex::<f32>().unwrap().re.is_nan());
    assert_eq!(get("g").as_complex::<i32>(), Some(Complex::new(1, 2)));
    assert_eq!(get("h").as_complex::<i32>(), None);
    // A `Decimal` part is exact or nothing: the document keeps `1.5` as an
    // `f64` unless `arbitrary_precision` keeps its text.
    let d = get("h").as_complex::<Decimal>();
    if cfg!(feature = "arbitrary_precision") {
        assert!(d.unwrap().re.is_identical("1.5".parse().unwrap()));
    } else {
        assert_eq!(d, None);
    }
    assert_eq!(
        get("a").as_complex::<Decimal>(),
        Some(Complex::new(Decimal::from(1_u64), Decimal::from(2_u64)))
    );

    let value: Value = from_str(r#"{"re":1,"im":2,"mathjs":"Complex"}"#).unwrap();
    assert_eq!(value.as_complex::<i8>(), Some(Complex::new(1, 2)));
    let value: Value = from_str(r#"{"re":1,"im":2,"x":0}"#).unwrap();
    assert_eq!(value.as_complex::<i8>(), None);
    let value: Value = from_str(r#"[1.5,2]"#).unwrap();
    assert_eq!(value.as_complex::<i8>(), None);
}

#[test]
fn streams_from_a_reader() {
    let input = br#"[[1,2],{"re":3,"im":4},["NaN",0]]"#;
    let items: Vec<C64> = blazingly_json::array_from_reader::<_, C64>(&input[..])
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(items.len(), 3);
    assert_eq!(items[1], c(3.0, 4.0));
    assert!(items[2].re.is_nan());
}

// ---------------------------------------------------------------- path parity

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Holder {
    z: C64,
    w: Option<C32>,
}

#[derive(Deserialize, Debug)]
struct Flattened {
    #[serde(flatten)]
    inner: Holder,
}

#[derive(Deserialize, Debug)]
#[serde(untagged)]
enum Untagged {
    H(Holder),
}

/// One table of inputs through every reading path: they agree, or the row
/// says why not. The second flag is whether serde's buffer (`flatten`,
/// `untagged`) and another crate's deserializer read the row too: a float
/// `Complex` asks them for a tuple, so they read `[re, im]` only, the shape
/// `num_complex` reads (this crate's own paths read every shape).
#[test]
fn every_path_agrees() {
    let rows: &[(&str, bool, bool)] = &[
        (r#"{"z":[1.5,-2],"w":[0.1,0.2]}"#, true, true),
        (r#"{"z":{"re":1.5,"im":-2},"w":null}"#, true, false),
        (
            r#"{"z":{"im":-2,"re":1.5,"mathjs":"Complex"}}"#,
            true,
            false,
        ),
        (
            r#"{"z":["NaN","-Infinity"],"w":["Infinity",0]}"#,
            true,
            true,
        ),
        (r#"{"z":[ 1e0 , -2.50e-1 ],"w":[ 3 , -0 ]}"#, true, true),
        (r#"{"z":[1,2,3]}"#, false, false),
        (r#"{"z":{"re":1}}"#, false, false),
        (r#"{"z":"1+2i"}"#, false, false),
        (r#"{"z":["nan",0]}"#, false, false),
        (r#"{"z":1}"#, false, false),
        (r#"{"z":[01,2]}"#, false, false),
        (r#"{"z":[1.,2]}"#, false, false),
        (r#"{"z":[1e999,2]}"#, false, false),
        (r#"{"z":[1,null]}"#, false, false),
        (r#"{"z":[1,2,]}"#, false, false),
    ];
    for &(json, ok, everywhere) in rows {
        let text = from_str::<Holder>(json);
        let slice = blazingly_json::from_slice::<Holder>(json.as_bytes());
        #[cfg(feature = "std")]
        let reader = blazingly_json::from_reader::<_, Holder>(json.as_bytes());
        #[cfg(not(feature = "std"))]
        let reader = blazingly_json::from_slice::<Holder>(json.as_bytes());
        let value = from_str::<Value>(json)
            .map_err(|e| e.to_string())
            .and_then(|v| from_value::<Holder>(v).map_err(|e| e.to_string()));
        let doc_value = Document::parse(json)
            .map_err(|e| e.to_string())
            .and_then(|d| from_value::<Holder>(d.to_value()).map_err(|e| e.to_string()));
        let flat = from_str::<Flattened>(json).map(|f| f.inner);
        let untagged = from_str::<Untagged>(json).map(|Untagged::H(h)| h);
        let serde_json = serde_json::from_str::<Holder>(json).map_err(|e| e.to_string());
        let results = [
            text.is_ok(),
            slice.is_ok(),
            reader.is_ok(),
            value.is_ok(),
            doc_value.is_ok(),
            flat.is_ok(),
            untagged.is_ok(),
            serde_json.is_ok(),
        ];
        let expected = [
            ok,
            ok,
            ok,
            ok,
            ok,
            ok && everywhere,
            ok && everywhere,
            ok && everywhere,
        ];
        assert_eq!(results, expected, "{json}");
        if ok {
            let expected = text.unwrap();
            let mut paths = vec![
                ("slice", slice.unwrap()),
                ("reader", reader.unwrap()),
                ("value", value.unwrap()),
                ("doc", doc_value.unwrap()),
            ];
            if everywhere {
                paths.push(("flatten", flat.unwrap()));
                paths.push(("untagged", untagged.unwrap()));
                paths.push(("serde_json", serde_json.unwrap()));
            }
            for (name, got) in paths {
                let same = same_bits(got.z, expected.z)
                    && match (got.w, expected.w) {
                        (Some(a), Some(b)) => {
                            (a.re.to_bits() == b.re.to_bits() || a.re.is_nan() && b.re.is_nan())
                                && a.im.to_bits() == b.im.to_bits()
                        }
                        (None, None) => true,
                        _ => false,
                    };
                assert!(same, "{json} via {name}: {got:?} != {expected:?}");
            }
        }
    }
}

#[test]
fn errors_through_a_buffer_name_the_problem() {
    let message = from_str::<Flattened>(r#"{"z":[1,2,3]}"#)
        .unwrap_err()
        .to_string();
    assert!(message.contains("2 elements"), "{message}");
    let message = from_str::<Flattened>(r#"{"z":["nan",0]}"#)
        .unwrap_err()
        .to_string();
    assert!(message.contains("nan"), "{message}");
}

#[test]
fn serde_json_writes_the_same_bytes_for_finite_values() {
    let holder = Holder {
        z: c(1.5, -2.25),
        w: Some(Complex::new(0.5, 8.0)),
    };
    assert_eq!(
        to_string(&holder).unwrap(),
        serde_json::to_string(&holder).unwrap()
    );
    // serde_json writes the Zarr strings too: not `null`.
    let nan = Holder {
        z: c(f64::NAN, 1.0),
        w: None,
    };
    assert_eq!(
        serde_json::to_string(&nan).unwrap(),
        r#"{"z":["NaN",1.0],"w":null}"#
    );
}

// ---------------------------------------------------------------- arithmetic

#[test]
fn arithmetic() {
    let a = c(1.0, 2.0);
    let b = c(3.0, -4.0);
    assert_eq!(a + b, c(4.0, -2.0));
    assert_eq!(a - b, c(-2.0, 6.0));
    assert_eq!(a * b, c(11.0, 2.0));
    assert_eq!(-a, c(-1.0, -2.0));
    assert_eq!(a * 2.0, c(2.0, 4.0));
    assert_eq!(a + 1.0, c(2.0, 2.0));
    assert_eq!(a / 2.0, c(0.5, 1.0));
    assert_eq!((a * b) / b, a);
    assert_eq!(a.conj(), c(1.0, -2.0));
    assert_eq!(b.norm_sqr(), 25.0);
    #[cfg(feature = "std")]
    {
        assert_eq!(b.norm(), 5.0);
        assert_eq!(c(0.0, 1.0).arg(), core::f64::consts::FRAC_PI_2);
        let (r, theta) = b.to_polar();
        let back = C64::from_polar(r, theta);
        assert!((back - b).norm() < 1e-15);
        assert!((C64::cis(core::f64::consts::PI) + C64::ONE).norm() < 1e-15);
    }
    assert_eq!(C64::I * C64::I, -C64::ONE);
    let mut m = a;
    m += b;
    m -= b;
    m *= b;
    m /= b;
    assert_eq!(m, a);
    assert_eq!([a, b].iter().sum::<C64>(), c(4.0, -2.0));
    assert_eq!(a.inv(), c(0.2, -0.4));
    assert_eq!(Complex::new(7, -3) % 2, Complex::new(1, -1));

    // No overflow on the way: the textbook formula gives NaN here.
    let big = c(1e200, 1e200);
    assert_eq!(big / big, c(1.0, 0.0));
    let tiny = c(1e-200, 1e-200);
    assert_eq!(tiny / tiny, c(1.0, 0.0));
    assert_eq!(c(1e300, 1e300) / c(1e300, 0.0), c(1.0, 1.0));
    assert_eq!(c(1.0, 1.0) / c(1e-300, 1e-300), c(1.0 / 1e-300, 0.0));
    // Division by zero is NaN, as in num_complex.
    assert!((a / C64::ZERO).is_nan());
    assert!(c(f64::INFINITY, 0.0).is_infinite());
    assert!(!c(f64::INFINITY, f64::NAN).is_infinite());
    assert!(!c(f64::INFINITY, 0.0).is_finite());

    // Checked integer and Decimal arithmetic.
    let i = Complex::new(i32::MAX, 1);
    assert_eq!(i.checked_add(Complex::new(1, 0)), None);
    assert_eq!(
        i.checked_sub(Complex::new(1, 0)),
        Some(Complex::new(i32::MAX - 1, 1))
    );
    assert_eq!(
        Complex::new(3, 4).checked_mul(Complex::new(3, -4)),
        Some(Complex::new(25, 0))
    );
    assert_eq!(Complex::new(i32::MIN, 0).checked_neg(), None);
    assert_eq!(Complex::new(0_u32, 1).checked_neg(), None);
    assert_eq!(
        Complex::new(0_u32, 0).checked_neg(),
        Some(Complex::new(0, 0))
    );
    assert_eq!(Complex::new(3_u8, 4).checked_norm_sqr(), Some(25));
    assert_eq!(Complex::new(200_u8, 0).checked_norm_sqr(), None);
    let d = |s: &str| s.parse::<Decimal>().unwrap();
    let x = Complex::new(d("1.5"), d("-2"));
    let y = Complex::new(d("0.5"), d("1"));
    assert_eq!(x.checked_mul(y), Some(Complex::new(d("2.75"), d("0.5"))));
    assert_eq!(x.checked_add(y), Some(Complex::new(d("2.0"), d("-1"))));
    assert_eq!(x.checked_norm_sqr(), Some(d("6.25")));
    let q = x
        .checked_div_round(y, 4, blazingly_json::RoundingMode::HalfEven)
        .unwrap();
    assert_eq!(q.to_string(), "-1.0000-2.0000i");
    assert_eq!(
        x.checked_div_round(
            Complex::new(d("0"), d("0")),
            2,
            blazingly_json::RoundingMode::HalfEven
        ),
        None
    );
}

#[test]
fn conversions() {
    let z: C64 = 2.0.into();
    assert_eq!(z, c(2.0, 0.0));
    let z: C64 = (1.0, 2.0).into();
    assert_eq!(<[f64; 2]>::from(z), [1.0, 2.0]);
    let z: C64 = [3.0, 4.0].into();
    assert_eq!(<(f64, f64)>::from(z), (3.0, 4.0));
    assert_eq!(Complex::<i32>::default(), Complex::new(0, 0));
    assert_eq!(core::mem::size_of::<C64>(), 16);
    assert_eq!(core::mem::align_of::<C64>(), core::mem::align_of::<f64>());
}
