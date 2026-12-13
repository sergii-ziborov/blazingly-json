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
pub mod map;
mod map_key;
mod number;
mod raw;
mod raw_value;
#[cfg(feature = "std")]
mod read;
mod ser;
mod stream;
mod swar;
mod utf8;
pub mod value;
mod value_de;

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
#[cfg(feature = "std")]
pub use read::{
    from_reader, from_reader_with, json_lines, json_lines_with, stream_from_reader,
    stream_from_reader_with, JsonLines, ReaderStream,
};
pub use ser::{
    append_to_vec, limit_capacity, to_string, to_string_pretty, to_value, to_vec, to_vec_pretty,
    to_vec_reuse, to_writer, Serializer,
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
        $object.__insert_str($key, $crate::Value::Null);
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : [$($array:tt)*] $(, $($rest:tt)*)?) => {
        $object.__insert_str($key, $crate::json!([$($array)*]));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : {$($nested:tt)*} $(, $($rest:tt)*)?) => {
        $object.__insert_str($key, $crate::json!({$($nested)*}));
        $crate::__json_object!($object; $($($rest)*)?);
    };
    ($object:ident; $key:literal : $value:expr $(, $($rest:tt)*)?) => {
        $object.__insert_str($key,
            $crate::to_value(&$value).expect("JSON value serialization failed"),
        );
        $crate::__json_object!($object; $($($rest)*)?);
    };
}

/// The entries of a `json!` object and the bytes of its literal keys, as
/// `(entries, key_bytes)`, so the map is made with exactly that room. The
/// arms are those of `__json_object`, one entry per recursion as there.
#[doc(hidden)]
#[macro_export]
macro_rules! __json_object_size {
    () => {
        (0usize, 0usize)
    };
    (($key:expr) : null $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes) }
    };
    (($key:expr) : [$($array:tt)*] $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes) }
    };
    (($key:expr) : {$($nested:tt)*} $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes) }
    };
    (($key:expr) : $value:expr $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes) }
    };
    ($key:literal : null $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes + $key.len()) }
    };
    ($key:literal : [$($array:tt)*] $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes + $key.len()) }
    };
    ($key:literal : {$($nested:tt)*} $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes + $key.len()) }
    };
    ($key:literal : $value:expr $(, $($rest:tt)*)?) => {
        { let (entries, bytes): (usize, usize) = $crate::__json_object_size!($($($rest)*)?); (entries + 1, bytes + $key.len()) }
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
        let (entries, key_bytes) = $crate::__json_object_size!($($tokens)*);
        let mut object = $crate::Map::__with_capacity(entries, key_bytes);
        $crate::__json_object!(object; $($tokens)*);
        $crate::Value::Object(object)
    }};
    ($value:expr) => {
        $crate::to_value(&$value).expect("JSON value serialization failed")
    };
}
