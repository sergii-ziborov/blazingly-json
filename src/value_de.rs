use crate::map::TransientKey;
use crate::map_key::KeyDeserializer;
use crate::{Error, Result, Value};
use alloc::borrow::Cow;
use alloc::vec;
use serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};

use crate::prelude::*;

impl<'de> de::Deserializer<'de> for Value {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Null => visitor.visit_unit(),
            Self::Bool(value) => visitor.visit_bool(value),
            Self::Number(value) => value.visit(visitor),
            Self::String(value) => visitor.visit_string(value),
            Self::Array(values) => visit_array(values, visitor),
            Self::Object(values) => visit_object(values, visitor),
        }
    }

    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Bool(value) => visitor.visit_bool(value),
            other => Err(type_error("boolean", &other)),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i8(integer(&self)?)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i16(integer(&self)?)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i32(integer(&self)?)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i64(integer(&self)?)
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_i128(signed_i128(&self)?)
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u8(unsigned(&self)?)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u16(unsigned(&self)?)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u32(unsigned(&self)?)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u64(unsigned(&self)?)
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_u128(unsigned_u128(&self)?)
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f32(float32(&self)?)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_f64(float(&self)?)
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::String(value) => {
                let mut characters = value.chars();
                let character = characters
                    .next()
                    .ok_or_else(|| Error::message("expected one character"))?;
                if characters.next().is_some() {
                    return Err(Error::message("expected one character"));
                }
                visitor.visit_char(character)
            }
            other => Err(type_error("string", &other)),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::String(value) => visitor.visit_string(value),
            other => Err(type_error("string", &other)),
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
            Err(type_error("null", &self))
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
        if name == crate::decimal::DECIMAL_TOKEN {
            return match self {
                // A number kept as text is handed over whole, even when its
                // text is how an `f64` prints, so no digit is lost.
                Self::Number(number) => match number.text() {
                    Some(text) => visitor.visit_map(crate::number::NumberTokenMap::new(
                        Cow::Owned(text.into_owned()),
                    )),
                    None => number.visit(visitor),
                },
                Self::String(text) => visitor.visit_string(text),
                // An object is rejected, one shaped like the number token too:
                // the same as a text input.
                other => Err(type_error("a decimal number", &other)),
            };
        }
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Array(values) => visit_array(values, visitor),
            other => Err(type_error("array", &other)),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _length: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        length: usize,
        visitor: V,
    ) -> Result<V::Value> {
        self.deserialize_tuple(length, visitor)
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Object(values) => visit_object(values, visitor),
            other => Err(type_error("object", &other)),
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
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self {
            Self::String(variant) => visitor.visit_enum(variant.into_deserializer()),
            Self::Object(values) if values.len() == 1 => {
                let (variant, value) = values.into_iter().next().expect("length was checked");
                visitor.visit_enum(ValueEnumAccess { variant, value })
            }
            other => Err(type_error("enum string or one-entry object", &other)),
        }
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_string(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }
}

fn visit_array<'de, V: Visitor<'de>>(values: Vec<Value>, visitor: V) -> Result<V::Value> {
    let mut access = ValueSeqAccess {
        values: values.into_iter(),
    };
    let value: V::Value = visitor.visit_seq(&mut access)?;
    if access.values.len() != 0 {
        return Err(Error::message("expected fewer elements in array"));
    }
    Ok(value)
}

fn visit_object<'de, V: Visitor<'de>>(
    values: crate::Map<String, Value>,
    visitor: V,
) -> Result<V::Value> {
    let mut access = ValueMapAccess {
        values: values.into_iter(),
        pending: None,
    };
    let value: V::Value = visitor.visit_map(&mut access)?;
    if access.pending.is_some() {
        return Err(Error::message("object value was not consumed"));
    }
    if access.values.len() != 0 {
        return Err(Error::message("expected end of object"));
    }
    Ok(value)
}

fn integer<T: TryFrom<i64>>(value: &Value) -> Result<T> {
    let value = value
        .as_i64()
        .ok_or_else(|| type_error("signed integer", value))?;
    T::try_from(value).map_err(|_| Error::message("integer is out of range"))
}

fn signed_i128(value: &Value) -> Result<i128> {
    value
        .as_i128()
        .ok_or_else(|| type_error("signed integer", value))
}

fn unsigned<T: TryFrom<u64>>(value: &Value) -> Result<T> {
    let value = value
        .as_u64()
        .ok_or_else(|| type_error("unsigned integer", value))?;
    T::try_from(value).map_err(|_| Error::message("integer is out of range"))
}

fn unsigned_u128(value: &Value) -> Result<u128> {
    value
        .as_u128()
        .ok_or_else(|| type_error("unsigned integer", value))
}

fn float(value: &Value) -> Result<f64> {
    match value {
        // Only a number kept as text (an integer outside the 64-bit range, or
        // with `arbitrary_precision` also a float) can be too large.
        Value::Number(number) => number
            .as_f64()
            .ok_or_else(|| Error::message("number is out of range")),
        other => Err(type_error("number", other)),
    }
}

/// Like the text parser: a number kept as text is rounded once, straight to
/// `f32`, and a value outside the `f32` range is rejected, not infinity.
fn float32(value: &Value) -> Result<f32> {
    if let Value::Number(number) = value {
        if let Some(text) = number.text() {
            return crate::float::parse_f32(text.as_bytes())
                .filter(|&(value, consumed)| consumed == text.len() && value.is_finite())
                .map(|(value, _)| value)
                .ok_or_else(|| Error::message("number is out of range"));
        }
    }
    #[allow(clippy::cast_possible_truncation)]
    let narrowed = float(value)? as f32;
    if narrowed.is_finite() {
        Ok(narrowed)
    } else {
        Err(Error::message("number is out of range"))
    }
}
fn type_error(expected: &str, value: &Value) -> Error {
    let actual = match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    Error::message(crate::error::concat(&[
        "expected ",
        expected,
        ", found ",
        actual,
    ]))
}

struct ValueSeqAccess {
    values: vec::IntoIter<Value>,
}

impl<'de> SeqAccess<'de> for ValueSeqAccess {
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

struct ValueMapAccess {
    values: crate::map::IntoIter,
    pending: Option<Value>,
}

impl<'de> MapAccess<'de> for ValueMapAccess {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        let Some((key, value)) = self.values.next_transient() else {
            return Ok(None);
        };
        self.pending = Some(value);
        match key {
            TransientKey::Borrowed(key) => seed.deserialize(TransientKeyDeserializer(key)),
            TransientKey::Owned(key) => seed.deserialize(KeyDeserializer {
                key: Cow::Owned(key),
            }),
        }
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
        Some(self.values.len())
    }
}

struct ValueEnumAccess {
    variant: String,
    value: Value,
}

impl<'de> EnumAccess<'de> for ValueEnumAccess {
    type Error = Error;
    type Variant = ValueVariantAccess;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        let variant = seed.deserialize(serde::de::value::StringDeserializer::<Error>::new(
            self.variant,
        ))?;
        Ok((variant, ValueVariantAccess { value: self.value }))
    }
}

struct ValueVariantAccess {
    value: Value,
}

impl<'de> VariantAccess<'de> for ValueVariantAccess {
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

/// A key of a small map being deserialized by value: its text lives in the
/// map's key buffer, so it is handed to the visitor with `visit_str`, and only
/// copied when the visitor wants something other than a string.
struct TransientKeyDeserializer<'a>(&'a str);

impl TransientKeyDeserializer<'_> {
    fn owned<'de>(self) -> KeyDeserializer<'de> {
        KeyDeserializer {
            key: Cow::Owned(self.0.to_owned()),
        }
    }
}

macro_rules! transient_key_forward {
    ($($method:ident($($arg:ident: $type:ty),*)),* $(,)?) => {
        $(
            fn $method<V: Visitor<'de>>(self, $($arg: $type,)* visitor: V) -> Result<V::Value> {
                self.owned().$method($($arg,)* visitor)
            }
        )*
    };
}

impl<'de> de::Deserializer<'de> for TransientKeyDeserializer<'_> {
    type Error = Error;

    // As in 0.2, `deserialize_any` and `deserialize_string` hand over an
    // owned string, so a visitor that implements only `visit_string` works.
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_string(self.0.to_owned())
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_str(self.0)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_string(self.0.to_owned())
    }

    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_str(self.0)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    transient_key_forward!(
        deserialize_bool(),
        deserialize_i8(),
        deserialize_i16(),
        deserialize_i32(),
        deserialize_i64(),
        deserialize_i128(),
        deserialize_u8(),
        deserialize_u16(),
        deserialize_u32(),
        deserialize_u64(),
        deserialize_u128(),
        deserialize_f32(),
        deserialize_f64(),
        deserialize_char(),
        deserialize_bytes(),
        deserialize_byte_buf(),
        deserialize_option(),
        deserialize_unit(),
        deserialize_unit_struct(name: &'static str),
        deserialize_newtype_struct(name: &'static str),
        deserialize_seq(),
        deserialize_tuple(len: usize),
        deserialize_tuple_struct(name: &'static str, len: usize),
        deserialize_map(),
        deserialize_struct(name: &'static str, fields: &'static [&'static str]),
        deserialize_enum(name: &'static str, variants: &'static [&'static str]),
    );
}
