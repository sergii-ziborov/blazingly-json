//! A `Value` and a `Decimal` read from a deserializer that is not this crate's,
//! whose keys and numbers arrive in the forms its format has: a bin key for a
//! map key, a number token with its digits as a string or a 128-bit integer.

use blazingly_json::{Decimal, Value};
use serde::de::value::{Error, MapDeserializer, U128Deserializer};
use serde::de::{Deserializer, IntoDeserializer, Visitor};
use serde::Deserialize;

const TOKEN: &str = "$serde_json::private::Number";

/// A map key that hands its bytes over as an owned buffer.
struct ByteBuf(Vec<u8>);

impl<'de> Deserializer<'de> for ByteBuf {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        visitor.visit_byte_buf(self.0)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl IntoDeserializer<'_, Error> for ByteBuf {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

fn object_a1() -> Value {
    blazingly_json::from_str(r#"{"a":1}"#).unwrap()
}

#[test]
fn a_value_takes_a_first_key_that_arrives_as_bytes() {
    let map = MapDeserializer::<_, Error>::new(vec![(&b"a"[..], 1_u64)].into_iter());
    assert_eq!(Value::deserialize(map), Ok(object_a1()));
}

#[test]
fn a_value_takes_a_first_key_that_arrives_as_an_owned_buffer() {
    let map = MapDeserializer::<_, Error>::new(vec![(ByteBuf(b"a".to_vec()), 1_u64)].into_iter());
    assert_eq!(Value::deserialize(map), Ok(object_a1()));
}

#[test]
fn a_value_takes_every_key_of_a_map_whose_keys_arrive_as_bytes() {
    let map = MapDeserializer::<_, Error>::new(
        vec![(&b"a"[..], 1_u64), (&b"b"[..], 2_u64), (&b"c"[..], 3_u64)].into_iter(),
    );
    let expected: Value = blazingly_json::from_str(r#"{"a":1,"b":2,"c":3}"#).unwrap();
    assert_eq!(Value::deserialize(map), Ok(expected));
}

#[test]
fn a_first_key_that_is_not_utf8_is_an_invalid_value() {
    let map = MapDeserializer::<_, Error>::new(vec![(&[0xff_u8, 0xfe][..], 1_u64)].into_iter());
    let message = Value::deserialize(map).unwrap_err().to_string();
    assert!(
        message.starts_with("invalid value: byte array"),
        "{message}"
    );
    assert!(message.ends_with("expected a string"), "{message}");

    let map =
        MapDeserializer::<_, Error>::new(vec![(ByteBuf(vec![0xff, 0xfe]), 1_u64)].into_iter());
    let message = Value::deserialize(map).unwrap_err().to_string();
    assert!(
        message.starts_with("invalid value: byte array"),
        "{message}"
    );
    assert!(message.ends_with("expected a string"), "{message}");
}

#[test]
fn a_first_key_of_another_type_says_a_string_was_expected() {
    let map = MapDeserializer::<_, Error>::new(vec![(1_u64, 1_u64)].into_iter());
    assert_eq!(
        Value::deserialize(map).unwrap_err().to_string(),
        "invalid type: integer `1`, expected a string"
    );
}

#[test]
fn a_decimal_reads_the_digits_of_a_foreign_number_token() {
    let map = MapDeserializer::<_, Error>::new(vec![(TOKEN, "1.50")].into_iter());
    let decimal = Decimal::deserialize(map).unwrap();
    assert!(decimal.is_identical("1.50".parse().unwrap()));
}

#[test]
fn a_decimal_does_not_take_a_foreign_u128_for_a_number_this_crate_read() {
    // The top bit set is how this crate marks a number it has read already; a
    // foreign deserializer's integer is not one, and is the wrong type.
    for value in [(1_u128 << 127) | 5, u128::MAX, 1 << 127, 5] {
        let map = MapDeserializer::<_, Error>::new(
            vec![(TOKEN, U128Deserializer::<Error>::new(value))].into_iter(),
        );
        let message = Decimal::deserialize(map).unwrap_err().to_string();
        assert_eq!(
            message, "invalid type: 128-bit integer, expected a number as a string",
            "{value}"
        );
    }
}
