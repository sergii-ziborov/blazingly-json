//! Deserializing from a borrowed [`Value`], from a [`Map`] and from a
//! [`Number`], and the [`IntoDeserializer`] impls for them: what `serde_json`
//! users write as `T::deserialize(&value)` and `value.into_deserializer()`.
//!
//! A borrowed `Value` reads exactly what `from_value` reads from the owned
//! one, with the same errors; it only differs in what it hands over: strings
//! and object keys are visited as borrowed `&str`. The private serde tokens
//! (`RawValue`, `RawJson`, `Decimal`, the number token) behave the same from an
//! owned and a borrowed `Value`; the `&Value` impl documents how.

use crate::decimal::DECIMAL_TOKEN;
use crate::map_key::KeyDeserializer;
use crate::number::NumberTokenMap;
use crate::raw::RAW_JSON_TOKEN;
use crate::raw_value::RAW_VALUE_TOKEN;
use crate::value_de::{
    float, float32, integer, one_character, signed_i128, type_error, unsigned, unsigned_u128,
};
use crate::{Error, Map, Number, Result, Value};
use core::slice;
use serde::de::value::{BorrowedStrDeserializer, StringDeserializer};
use serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};
use serde::Serialize;

use crate::prelude::*;

/// The entries of a borrowed object, in key order.
type Entries<'de> = <&'de Map<String, Value> as IntoIterator>::IntoIter;

/// Deserializes a typed value from a borrowed [`Value`], without consuming or
/// cloning it, as `T::deserialize(&value)` does with `serde_json`.
///
/// It reads what [`from_value`](crate::from_value) reads from the owned
/// value, with the same errors. Strings and object keys are visited as
/// borrowed `&str`, so a `&str` field (or a `#[serde(borrow)]` `Cow<str>`)
/// points into the `Value` and nothing is copied.
///
/// The private serde types behave as from an owned `Value`:
///
/// - a `Box<RawValue>` gets the value written back as compact JSON, as in
///   `serde_json`; a `&RawValue` and a [`RawJson`](crate::RawJson) are an
///   error, since a `Value` holds no JSON text for them to borrow;
/// - a [`Decimal`](crate::Decimal) gets the exact number: a number kept as
///   text (an integer outside the 64-bit range, and with
///   `arbitrary_precision` a fraction as written) is read from that text,
///   borrowed, and an `f64` is an error unless the field is
///   [lenient](crate::decimal::serde::lenient);
/// - a number kept as text reaches `deserialize_any` as described on
///   [`Number`], so a `Value` built from it is equal to it.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Call<'a> {
///     method: &'a str,
///     id: u64,
/// }
///
/// let message: Value = blazingly_json::from_str(r#"{"method":"ping","id":7}"#)?;
/// // Route on the value, then decode it in place: no clone, no copy.
/// let call = Call::deserialize(&message)?;
/// assert_eq!((call.method, call.id), ("ping", 7));
/// assert!(core::ptr::eq(call.method, message["method"].as_str().unwrap()));
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> de::Deserializer<'de> for &'de Value {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::Null => visitor.visit_unit(),
            Value::Bool(value) => visitor.visit_bool(*value),
            // A clone of an integer or an `f64` is a copy; only a number kept
            // as text allocates, as serde_json's does.
            Value::Number(number) => number.clone().visit(visitor),
            Value::String(value) => visitor.visit_borrowed_str(value),
            Value::Array(values) => visit_array_ref(values, visitor),
            Value::Object(values) => visit_object_ref(values, visitor),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::Bool(value) => visitor.visit_bool(*value),
            other => Err(type_error("boolean", other)),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i8(integer(self)?)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i16(integer(self)?)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i32(integer(self)?)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i64(integer(self)?)
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i128(signed_i128(self)?)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u8(unsigned(self)?)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u16(unsigned(self)?)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u32(unsigned(self)?)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u64(unsigned(self)?)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u128(unsigned_u128(self)?)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f32(float32(self)?)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f64(float(self)?)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::String(value) => visitor.visit_char(one_character(value)?),
            other => Err(type_error("string", other)),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::String(value) => visitor.visit_borrowed_str(value),
            other => Err(type_error("string", other)),
        }
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.is_null() {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.is_null() {
            visitor.visit_unit()
        } else {
            Err(type_error("null", self))
        }
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_unit(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        if name == DECIMAL_TOKEN {
            return match self {
                // A number kept as text is handed over whole, borrowed.
                Value::Number(number) => match number.text() {
                    Some(text) => visitor.visit_map(NumberTokenMap::new(text)),
                    None => number.clone().visit(visitor),
                },
                Value::String(text) => visitor.visit_borrowed_str(text),
                other => Err(type_error("a decimal number", other)),
            };
        }
        if name == RAW_VALUE_TOKEN {
            return visit_raw_value(self, visitor);
        }
        if name == RAW_JSON_TOKEN {
            return Err(raw_json_from_value());
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::Array(values) => visit_array_ref(values, visitor),
            other => Err(type_error("array", other)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _length: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        length: usize,
        visitor: V,
    ) -> Result<V::Value> {
        if crate::complex::serde::hook(name) == Some(true) {
            return self.deserialize_any(visitor);
        }
        self.deserialize_tuple(length, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Value::Object(values) => visit_object_ref(values, visitor),
            other => Err(type_error("object", other)),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_map(visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self {
            Value::String(variant) => {
                visitor.visit_enum(BorrowedStrDeserializer::<Error>::new(variant))
            }
            Value::Object(values) => values.deserialize_enum(name, variants, visitor),
            other => Err(type_error(ENUM_EXPECTED, other)),
        }
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_str(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

/// What an enum is read from.
const ENUM_EXPECTED: &str = "enum string or one-entry object";

/// The error for a `RawJson` read from a `Value`.
#[cold]
pub(crate) fn raw_json_from_value() -> Error {
    Error::message("a RawJson borrows JSON text, which a Value does not hold; read a Box<RawValue>")
}

/// A `Box<RawValue>` read from a `Value` (or a `Map`): the value written as
/// compact JSON, handed over as `serde_json` does. A `&RawValue` refuses the
/// owned string it is given.
#[cold]
#[inline(never)]
pub(crate) fn visit_raw_value<'de, T, V>(value: &T, visitor: V) -> Result<V::Value>
where
    T: Serialize + ?Sized,
    V: Visitor<'de>,
{
    visitor.visit_map(OwnedRawMap {
        raw: Some(crate::to_string(value)?),
        key_emitted: false,
    })
}

/// The one-entry map `{RAW_VALUE_TOKEN: json}` with an owned JSON text.
struct OwnedRawMap {
    raw: Option<String>,
    key_emitted: bool,
}

impl<'de> MapAccess<'de> for OwnedRawMap {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.key_emitted {
            return Ok(None);
        }
        self.key_emitted = true;
        seed.deserialize(BorrowedStrDeserializer::<Error>::new(RAW_VALUE_TOKEN))
            .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let raw = self
            .raw
            .take()
            .ok_or_else(|| Error::message("raw value was already consumed"))?;
        seed.deserialize(StringDeserializer::<Error>::new(raw))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(usize::from(!self.key_emitted))
    }
}

fn visit_array_ref<'de, V: Visitor<'de>>(values: &'de [Value], visitor: V) -> Result<V::Value> {
    let mut access = SeqRefAccess {
        values: values.iter(),
    };
    let value: V::Value = visitor.visit_seq(&mut access)?;
    if access.values.next().is_some() {
        return Err(Error::message("expected fewer elements in array"));
    }
    Ok(value)
}

fn visit_object_ref<'de, V: Visitor<'de>>(
    values: &'de Map<String, Value>,
    visitor: V,
) -> Result<V::Value> {
    let mut access = MapRefAccess {
        entries: values.into_iter(),
        pending: None,
    };
    let value: V::Value = visitor.visit_map(&mut access)?;
    if access.pending.is_some() {
        return Err(Error::message("object value was not consumed"));
    }
    if access.entries.next().is_some() {
        return Err(Error::message("expected end of object"));
    }
    Ok(value)
}

struct SeqRefAccess<'de> {
    values: slice::Iter<'de, Value>,
}

impl<'de> SeqAccess<'de> for SeqRefAccess<'de> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        self.values
            .next()
            .map(|value| seed.deserialize(value))
            .transpose()
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.values.len())
    }
}

struct MapRefAccess<'de> {
    entries: Entries<'de>,
    pending: Option<&'de Value>,
}

impl<'de> MapAccess<'de> for MapRefAccess<'de> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        let Some((key, value)) = self.entries.next() else {
            return Ok(None);
        };
        self.pending = Some(value);
        seed.deserialize(KeyDeserializer {
            key: Cow::Borrowed(key),
        })
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        seed.deserialize(
            self.pending
                .take()
                .ok_or_else(|| Error::message("map value has no key"))?,
        )
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.entries.len())
    }
}

struct RefEnumAccess<'de> {
    variant: &'de str,
    value: &'de Value,
}

impl<'de> EnumAccess<'de> for RefEnumAccess<'de> {
    type Error = Error;
    type Variant = RefVariantAccess<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        let variant = seed.deserialize(BorrowedStrDeserializer::<Error>::new(self.variant))?;
        Ok((variant, RefVariantAccess { value: self.value }))
    }
}

struct RefVariantAccess<'de> {
    value: &'de Value,
}

impl<'de> VariantAccess<'de> for RefVariantAccess<'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        de::Deserialize::deserialize(self.value)
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        seed.deserialize(self.value)
    }

    fn tuple_variant<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_tuple(self.value, length, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_struct(self.value, "", fields, visitor)
    }
}

/// An error for an object read as something else, worded as for a `Value`.
#[cold]
fn found_object(expected: &str) -> Error {
    Error::message(crate::error::concat(&[
        "expected ",
        expected,
        ", found object",
    ]))
}

/// The methods of a borrowed object that ask for something else.
macro_rules! reject_object {
    ($($method:ident => $expected:expr),+ $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(self, _visitor: V) -> Result<V::Value> {
                Err(found_object($expected))
            }
        )+
    };
}

/// Deserializes from a borrowed object, as from a borrowed
/// [`Value::Object`] holding it: into a struct, a map, or a one-entry
/// externally tagged enum. Keys and string values are borrowed.
///
/// # Examples
///
/// ```
/// use blazingly_json::{Map, Value};
/// use serde::Deserialize;
/// use std::collections::BTreeMap;
///
/// let value: Value = blazingly_json::from_str(r#"{"1":"one","2":"two"}"#)?;
/// let object: &Map<String, Value> = value.as_object().unwrap();
/// let names = BTreeMap::<u8, &str>::deserialize(object)?;
/// assert_eq!(names[&2], "two");
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> de::Deserializer<'de> for &'de Map<String, Value> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visit_object_ref(self, visitor)
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_some(self)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        if name == DECIMAL_TOKEN {
            return Err(found_object("a decimal number"));
        }
        if name == RAW_VALUE_TOKEN {
            return visit_raw_value(self, visitor);
        }
        if name == RAW_JSON_TOKEN {
            return Err(raw_json_from_value());
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visit_object_ref(self, visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        visit_object_ref(self, visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        let mut entries = self.into_iter();
        match (entries.next(), entries.next()) {
            (Some((variant, value)), None) => visitor.visit_enum(RefEnumAccess { variant, value }),
            _ => Err(found_object(ENUM_EXPECTED)),
        }
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _visitor: V,
    ) -> Result<V::Value> {
        Err(found_object("null"))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _length: usize, _visitor: V) -> Result<V::Value> {
        Err(found_object("array"))
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        _length: usize,
        visitor: V,
    ) -> Result<V::Value> {
        if crate::complex::serde::hook(name) == Some(true) {
            return visit_object_ref(self, visitor);
        }
        Err(found_object("array"))
    }

    reject_object! {
        deserialize_bool => "boolean",
        deserialize_i8 => "signed integer",
        deserialize_i16 => "signed integer",
        deserialize_i32 => "signed integer",
        deserialize_i64 => "signed integer",
        deserialize_i128 => "signed integer",
        deserialize_u8 => "unsigned integer",
        deserialize_u16 => "unsigned integer",
        deserialize_u32 => "unsigned integer",
        deserialize_u64 => "unsigned integer",
        deserialize_u128 => "unsigned integer",
        deserialize_f32 => "number",
        deserialize_f64 => "number",
        deserialize_char => "string",
        deserialize_str => "string",
        deserialize_string => "string",
        deserialize_identifier => "string",
        deserialize_bytes => "array",
        deserialize_byte_buf => "array",
        deserialize_seq => "array",
        deserialize_unit => "null",
    }
}

/// A type that deserializes as the [`Value`] it converts into.
trait IntoValue {
    fn into_value(self) -> Value;
}

impl IntoValue for Map<String, Value> {
    fn into_value(self) -> Value {
        Value::Object(self)
    }
}

impl IntoValue for Number {
    fn into_value(self) -> Value {
        Value::Number(self)
    }
}

impl IntoValue for &Number {
    fn into_value(self) -> Value {
        Value::Number(self.clone())
    }
}

/// Every `Deserializer` method, forwarded to the `Value` that `self` becomes.
macro_rules! forward_to_value {
    ($($method:ident)+) => {
        $(
            fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
                de::Deserializer::$method(self.into_value(), visitor)
            }
        )+

        fn deserialize_unit_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value> {
            de::Deserializer::deserialize_unit_struct(self.into_value(), name, visitor)
        }

        fn deserialize_newtype_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            visitor: V,
        ) -> Result<V::Value> {
            de::Deserializer::deserialize_newtype_struct(self.into_value(), name, visitor)
        }

        fn deserialize_tuple<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value> {
            de::Deserializer::deserialize_tuple(self.into_value(), length, visitor)
        }

        fn deserialize_tuple_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            length: usize,
            visitor: V,
        ) -> Result<V::Value> {
            de::Deserializer::deserialize_tuple_struct(self.into_value(), name, length, visitor)
        }

        fn deserialize_struct<V: Visitor<'de>>(
            self,
            name: &'static str,
            fields: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value> {
            de::Deserializer::deserialize_struct(self.into_value(), name, fields, visitor)
        }

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            name: &'static str,
            variants: &'static [&'static str],
            visitor: V,
        ) -> Result<V::Value> {
            de::Deserializer::deserialize_enum(self.into_value(), name, variants, visitor)
        }
    };
}

/// Deserializes from an owned object, exactly as from the
/// [`Value::Object`] holding it.
///
/// # Examples
///
/// ```
/// use blazingly_json::{Map, Value};
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Params {
///     name: String,
///     limit: Option<u32>,
/// }
///
/// let mut object = Map::new();
/// object.insert("name".to_owned(), Value::from("files"));
/// let params = Params::deserialize(object.into_deserializer())?;
/// assert_eq!((params.name.as_str(), params.limit), ("files", None));
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> de::Deserializer<'de> for Map<String, Value> {
    type Error = Error;

    forward_to_value! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32
        deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char
        deserialize_str deserialize_string deserialize_bytes deserialize_byte_buf
        deserialize_option deserialize_unit deserialize_seq deserialize_map
        deserialize_identifier deserialize_ignored_any
    }
}

/// Deserializes from a [`Number`], exactly as from the [`Value::Number`]
/// holding it: an integer in range natively, an `f64` as a float, and a
/// number kept as text as described on [`Number`].
///
/// # Examples
///
/// ```
/// use blazingly_json::Number;
/// use serde::Deserialize;
///
/// let wide: Number = "123456789012345678901234567890".parse()?;
/// assert_eq!(u128::deserialize(wide)?, 123_456_789_012_345_678_901_234_567_890);
/// assert!(u64::deserialize(Number::from(-1)).is_err());
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> de::Deserializer<'de> for Number {
    type Error = Error;

    forward_to_value! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32
        deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char
        deserialize_str deserialize_string deserialize_bytes deserialize_byte_buf
        deserialize_option deserialize_unit deserialize_seq deserialize_map
        deserialize_identifier deserialize_ignored_any
    }
}

/// Deserializes from a borrowed [`Number`], as from an owned one. Nothing is
/// borrowed from it (a number is visited by value), so the lifetime is free.
///
/// # Examples
///
/// ```
/// use blazingly_json::Number;
/// use serde::Deserialize;
///
/// let number = Number::from(42_u8);
/// assert_eq!(i32::deserialize(&number)?, 42);
/// assert_eq!(f64::deserialize(&number)?, 42.0);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> de::Deserializer<'de> for &Number {
    type Error = Error;

    forward_to_value! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32
        deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char
        deserialize_str deserialize_string deserialize_bytes deserialize_byte_buf
        deserialize_option deserialize_unit deserialize_seq deserialize_map
        deserialize_identifier deserialize_ignored_any
    }
}

/// An owned [`Value`] is its own deserializer, as in `serde_json`; this lets
/// it be passed where serde asks for an `IntoDeserializer`.
///
/// # Examples
///
/// ```
/// use blazingly_json::{json, Value};
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// let value: Value = json!([1, 2, 3]);
/// let numbers = Vec::<u8>::deserialize(value.into_deserializer())?;
/// assert_eq!(numbers, [1, 2, 3]);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl IntoDeserializer<'_, Error> for Value {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

/// A borrowed [`Value`] is its own deserializer; see the
/// [`Deserializer`](de::Deserializer) impl for `&Value`.
///
/// # Examples
///
/// ```
/// use blazingly_json::{json, Value};
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// let value: Value = json!({"name": "probe"});
/// let deserializer = (&value).into_deserializer();
/// let fields = std::collections::BTreeMap::<&str, &str>::deserialize(deserializer)?;
/// assert_eq!(fields["name"], "probe");
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> IntoDeserializer<'de, Error> for &'de Value {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

/// An owned [`Map`] is its own deserializer, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::{Map, Value};
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// let object: Map<String, Value> = [("x".to_owned(), Value::from(1))].into();
/// let fields = std::collections::BTreeMap::<String, i32>::deserialize(object.into_deserializer())?;
/// assert_eq!(fields["x"], 1);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl IntoDeserializer<'_, Error> for Map<String, Value> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

/// A borrowed [`Map`] is its own deserializer, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::{json, Value};
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// let value: Value = json!({"x": "y"});
/// let deserializer = value.as_object().unwrap().into_deserializer();
/// let fields = std::collections::BTreeMap::<&str, &str>::deserialize(deserializer)?;
/// assert_eq!(fields["x"], "y");
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl<'de> IntoDeserializer<'de, Error> for &'de Map<String, Value> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}

/// A [`Number`] is its own deserializer, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::Number;
/// use serde::de::IntoDeserializer;
/// use serde::Deserialize;
///
/// let number = Number::from(7_u8);
/// assert_eq!(u16::deserialize(number.into_deserializer())?, 7);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl IntoDeserializer<'_, Error> for Number {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self::Deserializer {
        self
    }
}
