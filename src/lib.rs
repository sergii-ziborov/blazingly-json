//! Focused JSON parsing and encoding for Blazingly protocol workloads.

#![cfg_attr(not(feature = "std"), no_std)]
// Keep the library buildable without std: name core or alloc, never std, for
// items that live there. Only the library is held to this, not the tests.
#![warn(
    clippy::alloc_instead_of_core,
    clippy::std_instead_of_alloc,
    clippy::std_instead_of_core
)]

extern crate alloc;
#[cfg(feature = "std")]
extern crate std;
#[cfg(not(any(feature = "std", feature = "alloc")))]
compile_error!("blazingly-json requires the `std` or the `alloc` feature");

#[allow(unused_imports)]
mod prelude {
    pub(crate) use alloc::borrow::{Cow, ToOwned};
    pub(crate) use alloc::boxed::Box;
    pub(crate) use alloc::string::{String, ToString};
    pub(crate) use alloc::vec::Vec;
    pub(crate) use alloc::{format, vec};
}

pub mod io;

#[doc(hidden)]
pub mod __private {
    pub use alloc::borrow::{Cow, ToOwned};
    pub use alloc::string::String;
    pub use alloc::vec::Vec;

    pub use crate::codec::DecimalOrObject;
}

mod array;
mod canonical;
mod codec;
mod de;
pub mod decimal;
pub mod dom;
mod error;
mod float;
mod input;
mod limits;
mod map;
mod map_key;
mod number;
mod raw;
mod raw_value;
mod read;
pub mod ser;
mod stream;
mod swar;
mod utf8;
pub mod value;
mod value_de;
mod value_ref;

pub use array::{array_from_reader, array_from_reader_with, ArrayStream};
pub use canonical::{CanonicalBytesScanner, CanonicalScanner};
pub use codec::{
    duplicate_field, expected_borrowed_string, missing_field, unknown_field, JsonObject,
};
pub use de::{
    from_slice, from_slice_with, from_str, from_str_with, Deserializer, Field, JsonCursor, Object,
};
pub use decimal::{Decimal, DecimalError, DecimalErrorKind, DecimalText, RoundingMode};
pub use dom::{DocValue, Document};
pub use error::{Error, ErrorCategory, Result};
pub use limits::Limits;
pub use map::Map;
pub use number::Number;
pub use raw::RawJson;
pub use raw_value::{to_raw_value, RawValue};
pub use read::{
    from_reader, from_reader_with, json_lines, json_lines_with, stream_from_reader,
    stream_from_reader_with, JsonLines, ReaderStream,
};
pub use ser::{
    append_to_vec, limit_capacity, to_slice, to_slice_pretty, to_string, to_string_pretty,
    to_value, to_vec, to_vec_pretty, to_vec_reuse, to_writer, to_writer_pretty, Serializer,
};
pub use stream::StreamDeserializer;
pub use value::{from_value, Value, ValueIndex};

/// Hidden hook so benches and fuzz targets can compare SWAR against scalar.
#[doc(hidden)]
#[must_use]
pub fn __find_string_special(bytes: &[u8]) -> Option<usize> {
    swar::find_string_special(bytes)
}

#[cfg(feature = "derive")]
pub use blazingly_json_derive::JsonObject;

#[doc(hidden)]
#[macro_export]
macro_rules! __json_array {
    ($values:ident;) => {};
    ($values:ident; null $(, $($rest:tt)*)?) => {
        $values.push($crate::Value::Null);
        $crate::__json_array!($values; $($($rest)*)?);
    };
    ($values:ident; [$($array:tt)*] $(, $($rest:tt)*)?) => {
        $values.push($crate::json!([$($array)*]));
        $crate::__json_array!($values; $($($rest)*)?);
    };
    ($values:ident; {$($object:tt)*} $(, $($rest:tt)*)?) => {
        $values.push($crate::json!({$($object)*}));
        $crate::__json_array!($values; $($($rest)*)?);
    };
    ($values:ident; $value:expr $(, $($rest:tt)*)?) => {
        $values.push($crate::to_value(&$value).expect("JSON value serialization failed"));
        $crate::__json_array!($values; $($($rest)*)?);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __json_object {
    ($object:ident;) => {};
    ($object:ident; ($key:expr) : null $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::Value::Null);
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; ($key:expr) : [$($array:tt)*] $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::json!([$($array)*]));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; ($key:expr) : {$($nested:tt)*} $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::json!({$($nested)*}));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; ($key:expr) : $value:expr $(, $($rest:tt)*)?) => {
        $object.insert(
            ($key).into(),
            $crate::to_value(&$value).expect("JSON value serialization failed"),
        );
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : null $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::Value::Null);
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : [$($array:tt)*] $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::json!([$($array)*]));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : {$($nested:tt)*} $(, $($rest:tt)*)?) => {
        $object.insert(($key).into(), $crate::json!({$($nested)*}));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : $value:expr $(, $($rest:tt)*)?) => {
        $object.insert(
            ($key).into(),
            $crate::to_value(&$value).expect("JSON value serialization failed"),
        );
        $crate::__json_object!($object; $($($rest)*)?);
    };
    // Any other key is an expression, as in `serde_json` (`KEY: 1`,
    // `names[0]: 1`, `prefix.to_owned() + "_id": 1`): its tokens are collected
    // up to the first `:` outside a group, then the entry is read as if the key
    // had been written in parentheses.
    ($object:ident; $($tokens:tt)+) => {
        $crate::__json_object!(@key $object () ($($tokens)+));
    };
    (@key $object:ident ($($key:tt)+) (: $($rest:tt)+)) => {
        $crate::__json_object!($object; ($($key)+) : $($rest)+);
    };
    (@key $object:ident ($($key:tt)*) (, $($rest:tt)*)) => {
        ::core::compile_error!("json!: a `,` where an object key's `:` was expected");
    };
    (@key $object:ident ($($key:tt)*) ($token:tt $($rest:tt)*)) => {
        $crate::__json_object!(@key $object ($($key)* $token) ($($rest)*));
    };
    (@key $object:ident ($($key:tt)*) ()) => {
        ::core::compile_error!("json!: an object key without `:` and a value");
    };
}

/// Constructs a [`Value`] with JSON-like syntax.
#[macro_export]
macro_rules! json {
    (null) => {
        $crate::Value::Null
    };
    ([$($tokens:tt)*]) => {{
        let mut values = $crate::__private::Vec::new();
        $crate::__json_array!(values; $($tokens)*);
        $crate::Value::Array(values)
    }};
    ({$($tokens:tt)*}) => {{
        let mut object = $crate::Map::new();
        $crate::__json_object!(object; $($tokens)*);
        $crate::Value::Object(object)
    }};
    ($value:expr) => {
        $crate::to_value(&$value).expect("JSON value serialization failed")
    };
}

// Complex numbers, declared last so that no line above moves.
pub mod complex;
pub use complex::{Complex, Complex32, Complex64, ComplexPart, ParseComplexError};
