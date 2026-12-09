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

/// `Decimal` needs no allocator: parse, add, round and print into a stack
/// buffer, in a `#![no_std]` crate that imports nothing from `alloc`.
pub fn decimal_total(a: &str, b: &str) -> Option<blazingly_json::DecimalText> {
    use blazingly_json::{Decimal, RoundingMode};
    let a: Decimal = a.parse().ok()?;
    let b: Decimal = b.parse().ok()?;
    let sum = a.checked_add(b)?;
    let vat = sum.checked_mul_round("0.05".parse().ok()?, 2, RoundingMode::HalfEven)?;
    Some(vat.to_text())
}
