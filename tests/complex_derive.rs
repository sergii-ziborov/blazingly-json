//! `#[derive(JsonObject)]` with `Complex` fields: the crate's type by every
//! spelling, `num_complex::Complex` with the feature, and a user's own type
//! named `Complex`, which keeps its exact-layout path.
#![cfg(feature = "derive")]
#![allow(clippy::float_cmp)]

use blazingly_json::complex::Complex64;
use blazingly_json::{Complex, JsonObject};

#[derive(Debug, PartialEq, JsonObject)]
struct Signal<'a> {
    name: &'a str,
    z: Complex<f64>,
    #[serde(default)]
    w: Option<Complex<f32>>,
    #[serde(default)]
    taps: Vec<Complex<i32>>,
    alias: Complex64,
    exact: blazingly_json::Complex<i64>,
}

#[test]
fn reads_and_writes_complex_fields() {
    let input = r#"{"name":"a","z":[1.5,-2],"w":{"re":0.5,"im":"NaN"},"taps":[[1,2],[3,-4]],"alias":[0,1],"exact":{"im":7,"re":-7}}"#;
    let signal = Signal::from_json_str(input).unwrap();
    assert_eq!(signal.name, "a");
    assert_eq!(signal.z, Complex::new(1.5, -2.0));
    let w = signal.w.unwrap();
    assert!(w.re == 0.5 && w.im.is_nan());
    assert_eq!(signal.taps, [Complex::new(1, 2), Complex::new(3, -4)]);
    assert_eq!(signal.alias, Complex::new(0.0, 1.0));
    assert_eq!(signal.exact, Complex::new(-7, 7));
    assert_eq!(
        signal.encode_string().unwrap(),
        r#"{"name":"a","z":[1.5,-2.0],"w":[0.5,"NaN"],"taps":[[1,2],[3,-4]],"alias":[0.0,1.0],"exact":[-7,7]}"#
    );
    // The same through serde-free bytes and with the optional field absent.
    let signal =
        Signal::from_json_slice(br#"{"name":"b","z":[0,0],"alias":[1,1],"exact":[1,2]}"#).unwrap();
    assert_eq!(signal.w, None);
    assert_eq!(signal.taps.len(), 0);
}

#[test]
fn errors_name_the_field_problem() {
    let error = Signal::from_json_str(r#"{"name":"a","z":[1,2,3],"alias":[0,1],"exact":[1,2]}"#)
        .unwrap_err();
    assert!(error.to_string().contains("2 elements"), "{error}");
    let error = Signal::from_json_str(r#"{"name":"a","z":[1,2],"alias":[0,1],"exact":[1.5,2]}"#)
        .unwrap_err();
    assert!(error.to_string().contains("integer"), "{error}");
    let error = Signal::from_json_str(r#"{"name":"a","z":"1+2i","alias":[0,1],"exact":[1,2]}"#)
        .unwrap_err();
    assert!(error.to_string().contains("string"), "{error}");
}

/// A user's own `JsonObject` type called `Complex`: a nested object, as in
/// 0.2.0, read by the exact-layout recognizer when the layout matches.
mod own {
    use blazingly_json::JsonObject;

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Complex {
        pub mag: u64,
        pub tag: String,
    }

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Holder {
        pub value: Complex,
        pub other: Option<Complex>,
    }
}

#[test]
fn a_users_own_complex_type_is_a_nested_object() {
    let input = r#"{"value":{"mag":3,"tag":"x"},"other":null}"#;
    let expected = own::Holder {
        value: own::Complex {
            mag: 3,
            tag: "x".into(),
        },
        other: None,
    };
    assert_eq!(own::Holder::recognize_str(input), Some(expected));
    let holder =
        own::Holder::from_json_str(r#"{"other":{"tag":"y","mag":1},"value":{"tag":"x","mag":3}}"#)
            .unwrap();
    assert_eq!(holder.other.unwrap().mag, 1);
    assert_eq!(
        own::Holder::from_json_str(input)
            .unwrap()
            .encode_string()
            .unwrap(),
        input
    );
}

#[cfg(feature = "num-complex")]
mod num {
    use blazingly_json::JsonObject;

    #[derive(Debug, PartialEq, JsonObject)]
    pub struct Spectrum {
        pub peak: num_complex::Complex<f64>,
        pub floor: Option<num_complex::Complex32>,
    }
}

#[cfg(feature = "num-complex")]
#[test]
fn num_complex_fields_with_the_feature() {
    use blazingly_json::JsonObject;
    let spectrum =
        num::Spectrum::from_json_str(r#"{"peak":{"re":1,"im":-1},"floor":["-Infinity",0]}"#)
            .unwrap();
    assert_eq!(spectrum.peak, num_complex::Complex::new(1.0, -1.0));
    assert_eq!(spectrum.floor.unwrap().re, f32::NEG_INFINITY);
    assert_eq!(
        spectrum.encode_string().unwrap(),
        r#"{"peak":[1.0,-1.0],"floor":["-Infinity",0.0]}"#
    );
    let z: Complex<f64> = num_complex::Complex::new(1.0, 2.0).into();
    let back: num_complex::Complex<f64> = z.into();
    assert_eq!(back, num_complex::Complex::new(1.0, 2.0));
}
