//! How `#[derive(JsonObject)]` reads and writes a field typed `Complex<..>`.
#![allow(clippy::inline_always)]

use crate::prelude::*;
use crate::{CanonicalBytesScanner, CanonicalScanner, Field, JsonObject, Result};

/// How a `#[derive(JsonObject)]` field typed `Complex<..>` (or `Complex32`,
/// `Complex64`) by a path that does not go through `blazingly_json` is read
/// and written: this crate's [`Complex`](crate::Complex),
/// `num_complex::Complex` with the `num-complex` feature, or a user's own
/// `JsonObject` type of that name. Hidden support for the derive, not a
/// public API; the twin of `DecimalOrObject`.
///
/// The impls cannot overlap: neither `Complex` has a `JsonObject` impl, and no
/// downstream crate can add one for a type it does not own.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a field type the derive can read as a `Complex`",
    label = "a `#[derive(JsonObject)]` field named `Complex` must be `blazingly_json::Complex<T>`, `num_complex::Complex<T>` with the `num-complex` feature, or a type that implements `JsonObject`",
    note = "for `num_complex::Complex`, enable the `num-complex` feature of blazingly-json; for any other serde type, add `#[blazingly(serde)]` to the field"
)]
pub trait ComplexOrObject<'de>: Sized {
    /// Whether the exact-layout recognizer can read this type: `false` for
    /// the complex types, which go through serde.
    const EXACT: bool;

    /// Reads one object member.
    fn read_field(field: Field<'_, 'de>) -> Result<Self>;

    /// Consumes one value from a string scanner (the nested-object form).
    fn scan_str(scanner: &mut CanonicalScanner<'de>) -> Option<Self>;

    /// Consumes one value from a byte scanner (the nested-object form).
    fn scan_slice(scanner: &mut CanonicalBytesScanner<'de>) -> Option<Self>;

    /// Writes this value as JSON.
    fn write_value(&self, writer: &mut Vec<u8>) -> Result<()>;
}

impl<'de, T: crate::ComplexPart> ComplexOrObject<'de> for crate::Complex<T> {
    const EXACT: bool = false;

    #[inline(always)]
    fn read_field(field: Field<'_, 'de>) -> Result<Self> {
        field.deserialize::<Self>()
    }

    #[inline(always)]
    fn scan_str(_scanner: &mut CanonicalScanner<'de>) -> Option<Self> {
        None
    }

    #[inline(always)]
    fn scan_slice(_scanner: &mut CanonicalBytesScanner<'de>) -> Option<Self> {
        None
    }

    #[inline(always)]
    fn write_value(&self, writer: &mut Vec<u8>) -> Result<()> {
        crate::to_writer(writer, self)
    }
}

#[cfg(feature = "num-complex")]
impl<'de, T: crate::ComplexPart> ComplexOrObject<'de> for num_complex::Complex<T> {
    const EXACT: bool = false;

    #[inline(always)]
    fn read_field(field: Field<'_, 'de>) -> Result<Self> {
        field.deserialize::<crate::Complex<T>>().map(Self::from)
    }

    #[inline(always)]
    fn scan_str(_scanner: &mut CanonicalScanner<'de>) -> Option<Self> {
        None
    }

    #[inline(always)]
    fn scan_slice(_scanner: &mut CanonicalBytesScanner<'de>) -> Option<Self> {
        None
    }

    #[inline(always)]
    fn write_value(&self, writer: &mut Vec<u8>) -> Result<()> {
        crate::to_writer(writer, &crate::Complex::new(self.re, self.im))
    }
}

impl<'de, T: JsonObject<'de>> ComplexOrObject<'de> for T {
    const EXACT: bool = true;

    #[inline(always)]
    fn read_field(field: Field<'_, 'de>) -> Result<Self> {
        field.object(T::decode_object)
    }

    #[inline(always)]
    fn scan_str(scanner: &mut CanonicalScanner<'de>) -> Option<Self> {
        T::recognize_value_str(scanner)
    }

    #[inline(always)]
    fn scan_slice(scanner: &mut CanonicalBytesScanner<'de>) -> Option<Self> {
        T::recognize_value_slice(scanner)
    }

    #[inline(always)]
    fn write_value(&self, writer: &mut Vec<u8>) -> Result<()> {
        self.encode_to(writer)
    }
}
