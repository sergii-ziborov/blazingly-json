//! `#![no_std]` user crate. It deliberately imports no `alloc` items: the
//! derive and `json!` expansions must name every allocating type through
//! `blazingly_json::__private`.
#![no_std]
#![allow(clippy::all, clippy::pedantic)]

use blazingly_json::JsonObject;

extern crate alloc;

#[derive(JsonObject)]
pub struct Message<'a> {
    pub id: u64,
    pub name: alloc::string::String,
    pub tag: &'a str,
    pub note: alloc::borrow::Cow<'a, str>,
}

/// Decodes a message, encodes it back and appends a `json!` value.
pub fn roundtrip(input: &str) -> Option<alloc::vec::Vec<u8>> {
    let message = Message::from_json_str(input).ok()?;
    let mut out = blazingly_json::to_vec(&blazingly_json::json!({"id": message.id})).ok()?;
    message.encode_to(&mut out).ok()?;
    let value = blazingly_json::json!({"a": [1, 2, null], "b": "x"});
    blazingly_json::append_to_vec(&mut out, &value).ok()?;
    let parsed: blazingly_json::Value = blazingly_json::from_str("[1,2,3]").ok()?;
    blazingly_json::append_to_vec(&mut out, &parsed).ok()?;
    // An integer outside i64/u64 is kept exactly, without std.
    let wide: blazingly_json::Value = blazingly_json::from_str("[18446744073709551616]").ok()?;
    blazingly_json::append_to_vec(&mut out, &wide).ok()?;
    Some(out)
}

/// A byte source of the user's own: the `io::Read` shim is implemented without
/// `std`.
pub struct Source<'a> {
    pub data: &'a [u8],
}

impl blazingly_json::io::Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> blazingly_json::io::Result<usize> {
        let n = buf.len().min(self.data.len()).min(7);
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Sums the elements of an array streamed from a reader, without `std`.
pub fn sum_array(data: &[u8]) -> Option<u64> {
    let mut sum = 0_u64;
    for item in blazingly_json::array_from_reader::<_, u64>(Source { data }) {
        sum = sum.checked_add(item.ok()?)?;
    }
    // A slice is a reader too.
    for item in blazingly_json::array_from_reader::<_, u64>(data) {
        sum = sum.checked_add(item.ok()?)?;
    }
    Some(sum)
}

/// Sums the `Decimal` elements of an array streamed from a reader, without
/// `std`: the exact number token reaches the type through the no-`std`
/// `io::Read` shim, in 7-byte reads that split numbers anywhere.
pub fn decimal_sum_array(data: &[u8]) -> Option<blazingly_json::Decimal> {
    let mut sum = blazingly_json::Decimal::ZERO;
    for item in blazingly_json::array_from_reader::<_, blazingly_json::Decimal>(Source { data }) {
        sum = sum.checked_add(item.ok()?)?;
    }
    Some(sum)
}

/// `Decimal` never allocates: parse, add, round and print into a stack
/// buffer, in a `#![no_std]` crate that imports nothing from `alloc`.
pub fn decimal_total(a: &str, b: &str) -> Option<blazingly_json::DecimalText> {
    use blazingly_json::{Decimal, RoundingMode};
    let a: Decimal = a.parse().ok()?;
    let b: Decimal = b.parse().ok()?;
    let sum = a.checked_add(b)?;
    let vat = sum.checked_mul_round("0.05".parse().ok()?, 2, RoundingMode::HalfEven)?;
    Some(vat.to_text())
}

/// A field typed by the bare name `Decimal`, with no attribute: the crate's
/// type here, read strictly and written as a string.
pub mod bare_decimal {
    use blazingly_json::{Decimal, JsonObject};

    #[derive(JsonObject)]
    pub struct Price {
        pub amount: Decimal,
        pub fee: Option<Decimal>,
    }
}

/// The same bare name for a user's own `JsonObject` type: a nested object, as
/// in 0.2.0, with no attribute.
pub mod own_decimal {
    use blazingly_json::JsonObject;

    #[derive(JsonObject)]
    pub struct Decimal {
        pub units: u64,
    }

    #[derive(JsonObject)]
    pub struct Price {
        pub amount: Decimal,
        pub fee: Option<Decimal>,
    }
}

/// Round-trips both kinds of bare `Decimal` field in a `#![no_std]` crate.
pub fn price_roundtrip(input: &str) -> Option<alloc::vec::Vec<u8>> {
    use blazingly_json::JsonObject;
    let ours = bare_decimal::Price::from_json_str(input).ok()?;
    let mut out = alloc::vec::Vec::new();
    ours.encode_to(&mut out).ok()?;
    let own = own_decimal::Price::from_json_str(input).ok()?;
    own.encode_to(&mut out).ok()?;
    Some(out)
}

/// An I/Q sample frame: a `#[derive(JsonObject)]` field typed `Complex<f32>`,
/// interleaved bins and the arithmetic, without `std` (no `sqrt` or `atan2`
/// is needed for any of it).
#[derive(JsonObject)]
pub struct Sample {
    pub seq: u64,
    pub z: blazingly_json::Complex<f32>,
}

/// Decodes a sample and a flat `[re, im, ...]` spectrum, multiplies every bin
/// by the sample's conjugate, divides by `|z|²`, and writes both back.
pub fn complex_roundtrip(sample: &str, spectrum: &str) -> Option<alloc::vec::Vec<u8>> {
    use blazingly_json::complex::{from_interleaved, to_interleaved};
    use blazingly_json::Complex;
    let sample = Sample::from_json_str(sample).ok()?;
    let flat: alloc::vec::Vec<f32> = blazingly_json::from_str(spectrum).ok()?;
    let mut bins = from_interleaved(&flat).ok()?;
    let scale = sample.z.norm_sqr();
    for bin in &mut bins {
        *bin = (*bin * sample.z.conj()).unscale(scale) / Complex::new(1.0, 0.0);
    }
    let text: Complex<f32> = "1.5-2i".parse().ok()?;
    bins.push(text);
    let mut out = blazingly_json::to_vec(&to_interleaved(&bins)).ok()?;
    blazingly_json::append_to_vec(&mut out, &bins).ok()?;
    sample.encode_to(&mut out).ok()?;
    Some(out)
}
