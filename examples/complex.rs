//! Complex numbers in JSON: an impedance sweep and an FFT frame, written and
//! read back, then the same data from Python, R, MATLAB, .NET and mathjs.
//!
//! cargo run --example complex

use blazingly_json::{Complex, Complex64, Value};
use serde::{Deserialize, Serialize};

/// One point of an impedance sweep: the frequency and Z = R + jX.
#[derive(Debug, Serialize, Deserialize)]
struct Point {
    hz: f64,
    z: Complex64,
}

/// An FFT frame: the bins as one flat `[re, im, re, im, ...]` array, as
/// `NumPy`'s `view(np.float32)` and most DSP code lay them out.
#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct Frame {
    seq: u32,
    #[serde(with = "blazingly_json::complex::serde::interleaved")]
    bins: Vec<Complex<f32>>,
}

/// A record from another tool, read with `lenient`.
#[derive(Debug, Deserialize)]
struct Foreign {
    source: String,
    #[serde(with = "blazingly_json::complex::serde::lenient")]
    z: Complex64,
}

fn main() -> Result<(), blazingly_json::Error> {
    // An RC circuit: Z = R + 1/(jωC). Division is Smith's algorithm, so it
    // stays accurate where the textbook formula overflows.
    let (r, c) = (50.0, 1e-6);
    let sweep: Vec<Point> = [10.0_f64, 1e3, 1e5]
        .iter()
        .map(|&hz| {
            let omega = 2.0 * std::f64::consts::PI * hz;
            Point {
                hz,
                z: Complex64::new(r, 0.0) + Complex64::ONE / Complex64::new(0.0, omega * c),
            }
        })
        .collect();
    let json = blazingly_json::to_string(&sweep)?;
    println!("sweep:    {json}");
    for point in blazingly_json::from_str::<Vec<Point>>(&json)? {
        println!(
            "  {:>8} Hz  |Z| = {:>10.2} ohm  phase = {:>6.2} deg  Z = {:.3}",
            point.hz,
            point.z.norm(),
            point.z.arg().to_degrees(),
            point.z
        );
    }

    // A NaN or infinite part is written as a Zarr v3 string, never as null,
    // and reads back.
    let frame = Frame {
        seq: 7,
        bins: vec![
            Complex::new(1.0, 0.0),
            Complex::new(0.5, -0.25),
            Complex::new(f32::INFINITY, f32::NAN),
        ],
    };
    let json = blazingly_json::to_string(&frame)?;
    println!("frame:    {json}");
    let back: Frame = blazingly_json::from_str(&json)?;
    assert_eq!(back.bins[..2], frame.bins[..2]);
    assert!(back.bins[2].re.is_infinite() && back.bins[2].im.is_nan());

    // What other tools write. The default is strict; `lenient` reads them all.
    for line in [
        r#"{"source":"python json-tricks","z":{"__complex__":[1.5,-2]}}"#,
        r#"{"source":"python str()","z":"(1.5-2j)"}"#,
        r#"{"source":"R / MATLAB","z":"1.5-2i"}"#,
        r#"{"source":".NET","z":{"Real":1.5,"Imaginary":-2,"Magnitude":2.5,"Phase":-0.927}}"#,
        r#"{"source":"mathjs","z":{"mathjs":"Complex","re":1.5,"im":-2}}"#,
    ] {
        let record: Foreign = blazingly_json::from_str(line)?;
        assert_eq!(record.z, Complex::new(1.5, -2.0));
        println!("{:>18}: {}", record.source, record.z);
    }

    // The strict default names the problem and where it is.
    let error = blazingly_json::from_str::<Complex64>(r#"{"re":1,"real":2}"#).unwrap_err();
    println!("strict:   {error}");

    // From a `Value` or a `Document`, without a type to deserialize into.
    let value: Value = blazingly_json::from_str(r#"{"z":[3,4]}"#)?;
    let z = value["z"].as_complex::<f64>().expect("a complex number");
    println!("value:    {z}, |z| = {}", z.norm());
    Ok(())
}
