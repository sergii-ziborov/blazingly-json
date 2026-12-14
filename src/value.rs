use crate::{Decimal, Error, Map, Number};
use core::fmt;
use core::mem;
use core::ops::{Index, IndexMut};
use serde::de::{DeserializeOwned, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

pub use crate::raw_value::{to_raw_value, RawValue};
pub use crate::ser::ValueSerializer as Serializer;

/// An owned JSON value.
///
/// `Value` is `Eq` and `Hash` (since 0.2.1), as in `serde_json`, so it can be
/// a `HashSet` member or a `HashMap` key: equal values hash the same, and
/// numbers compare as [`Number`] says. Objects compare and hash by their
/// entries, whatever order they were written in.
///
/// # Examples
///
/// ```
/// use blazingly_json::{json, Value};
/// use std::collections::HashSet;
///
/// let ids: HashSet<Value> = [json!(1), json!("1"), json!(1), json!({"b": 2, "a": 1})]
///     .into_iter()
///     .collect();
/// assert_eq!(ids.len(), 3);
/// assert!(ids.contains(&json!({"a": 1, "b": 2})));
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Value {
    #[default]
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Value>),
    Object(Map<String, Value>),
}

impl Value {
    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[must_use]
    pub const fn is_boolean(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    #[must_use]
    pub const fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    #[must_use]
    pub fn is_i64(&self) -> bool {
        self.as_i64().is_some()
    }

    #[must_use]
    pub fn is_u64(&self) -> bool {
        self.as_u64().is_some()
    }

    #[must_use]
    pub fn is_f64(&self) -> bool {
        matches!(self, Self::Number(number) if number.is_f64())
    }

    #[must_use]
    pub const fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    #[must_use]
    pub const fn is_array(&self) -> bool {
        matches!(self, Self::Array(_))
    }

    #[must_use]
    pub const fn is_object(&self) -> bool {
        matches!(self, Self::Object(_))
    }

    /// `Some(())` when the value is `null`, as in `serde_json`.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::json;
    ///
    /// assert_eq!(json!(null).as_null(), Some(()));
    /// assert_eq!(json!(false).as_null(), None);
    /// ```
    #[must_use]
    pub const fn as_null(&self) -> Option<()> {
        match self {
            Self::Null => Some(()),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(value) => value.as_i64(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        match self {
            Self::Number(value) => value.as_i128(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(value) => value.as_u64(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match self {
            Self::Number(value) => value.as_u128(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(value) => value.as_f64(),
            _ => None,
        }
    }

    /// The value as a [`Decimal`], exactly: a number as [`Number::as_decimal`]
    /// reads it (`None` for an `f64`), or a string in plain notation
    /// (`"19.90"`), which is how [`to_value`](crate::to_value) holds a
    /// `Decimal` unless `arbitrary_precision` is on. `None` for anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Value;
    ///
    /// let value = Value::String("19.90".into());
    /// assert_eq!(value.as_decimal().unwrap().to_string(), "19.90");
    /// assert_eq!(Value::from(7_u64).as_decimal().unwrap().to_string(), "7");
    /// assert_eq!(Value::from(19.9).as_decimal(), None);
    /// ```
    #[must_use]
    pub fn as_decimal(&self) -> Option<Decimal> {
        match self {
            Self::Number(value) => value.as_decimal(),
            Self::String(value) => crate::decimal::serde::parse_plain(value).ok(),
            _ => None,
        }
    }

    /// Like [`Value::as_decimal`], and a floating-point number too when its
    /// shortest text has at most 15 significant digits: see
    /// [`Number::as_decimal_lossy`] for what that does and does not guarantee.
    #[must_use]
    pub fn as_decimal_lossy(&self) -> Option<Decimal> {
        match self {
            Self::Number(value) => value.as_decimal_lossy(),
            _ => self.as_decimal(),
        }
    }

    #[must_use]
    pub const fn as_number(&self) -> Option<&Number> {
        match self {
            Self::Number(value) => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_array(&self) -> Option<&Vec<Self>> {
        match self {
            Self::Array(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Self>> {
        match self {
            Self::Array(value) => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_object(&self) -> Option<&Map<String, Self>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut Map<String, Self>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    #[must_use]
    pub fn get<I: ValueIndex>(&self, index: I) -> Option<&Self> {
        index.index_into(self)
    }

    pub fn get_mut<I: ValueIndex>(&mut self, index: I) -> Option<&mut Self> {
        index.index_into_mut(self)
    }

    /// Resolves an RFC 6901 JSON Pointer.
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<&Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        if !pointer.starts_with('/') {
            return None;
        }
        pointer.split('/').skip(1).try_fold(self, |value, token| {
            let token = decode_pointer_token(token);
            match value {
                Self::Object(object) => object.get(token.as_ref()),
                Self::Array(array) => array.get(parse_index(&token)?),
                _ => None,
            }
        })
    }

    /// Resolves a mutable RFC 6901 JSON Pointer.
    pub fn pointer_mut(&mut self, pointer: &str) -> Option<&mut Self> {
        if pointer.is_empty() {
            return Some(self);
        }
        if !pointer.starts_with('/') {
            return None;
        }
        let tokens = pointer
            .split('/')
            .skip(1)
            .map(decode_pointer_token)
            .collect::<Vec<_>>();
        let mut current = self;
        for token in tokens {
            current = match current {
                Self::Object(object) => object.get_mut(token.as_ref())?,
                Self::Array(array) => array.get_mut(parse_index(&token)?)?,
                _ => return None,
            };
        }
        Some(current)
    }

    /// Replaces this value with null and returns the previous value.
    #[must_use]
    pub fn take(&mut self) -> Self {
        mem::take(self)
    }

    /// The string, moved out without a copy, when the value is a string.
    /// `None` (and the value is dropped) for anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::json;
    ///
    /// assert_eq!(json!("id-7").into_string().as_deref(), Some("id-7"));
    /// assert_eq!(json!(7).into_string(), None);
    /// ```
    #[must_use]
    #[inline]
    pub fn into_string(self) -> Option<String> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// The elements, moved out without a copy, when the value is an array.
    /// `None` (and the value is dropped) for anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::json;
    ///
    /// assert_eq!(json!([1, 2]).into_array().map(|items| items.len()), Some(2));
    /// assert_eq!(json!({}).into_array(), None);
    /// ```
    #[must_use]
    #[inline]
    pub fn into_array(self) -> Option<Vec<Self>> {
        match self {
            Self::Array(value) => Some(value),
            _ => None,
        }
    }

    /// The members, moved out without a copy, when the value is an object.
    /// `None` (and the value is dropped) for anything else.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::json;
    ///
    /// let object = json!({"a": 1}).into_object().unwrap();
    /// assert_eq!(object["a"], 1);
    /// assert_eq!(json!([]).into_object(), None);
    /// ```
    #[must_use]
    #[inline]
    pub fn into_object(self) -> Option<Map<String, Self>> {
        match self {
            Self::Object(value) => Some(value),
            _ => None,
        }
    }

    /// Sorts the members of every object in this value by key, recursively.
    ///
    /// A no-op: a [`Map`] always keeps its keys sorted, so every object
    /// already is (like `serde_json` without its `preserve_order` feature).
    /// It is here so that code written for `serde_json` compiles unchanged.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::json;
    ///
    /// let mut value = json!({"b": 1, "a": {"d": 2, "c": 3}});
    /// value.sort_all_objects();
    /// assert_eq!(value.to_string(), r#"{"a":{"c":3,"d":2},"b":1}"#);
    /// ```
    #[allow(clippy::unused_self)]
    #[inline]
    pub fn sort_all_objects(&mut self) {}
}

fn decode_pointer_token(token: &str) -> Cow<'_, str> {
    if !token.as_bytes().contains(&b'~') {
        return Cow::Borrowed(token);
    }
    Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
}

fn parse_index(token: &str) -> Option<usize> {
    if token.is_empty() || (token.len() > 1 && token.starts_with('0')) {
        return None;
    }
    token.parse().ok()
}

/// Index accepted by [`Value::get`] and [`Value::get_mut`].
pub trait ValueIndex: private::Sealed {
    fn index_into(self, value: &Value) -> Option<&Value>;
    fn index_into_mut(self, value: &mut Value) -> Option<&mut Value>;
}

mod private {
    use crate::prelude::*;

    pub trait Sealed {}
    impl Sealed for usize {}
    impl Sealed for &str {}
    impl Sealed for String {}
    impl Sealed for &String {}
}

impl ValueIndex for usize {
    fn index_into(self, value: &Value) -> Option<&Value> {
        value.as_array()?.get(self)
    }

    fn index_into_mut(self, value: &mut Value) -> Option<&mut Value> {
        value.as_array_mut()?.get_mut(self)
    }
}

impl ValueIndex for &str {
    fn index_into(self, value: &Value) -> Option<&Value> {
        value.as_object()?.get(self)
    }

    fn index_into_mut(self, value: &mut Value) -> Option<&mut Value> {
        value.as_object_mut()?.get_mut(self)
    }
}

impl ValueIndex for String {
    fn index_into(self, value: &Value) -> Option<&Value> {
        value.as_object()?.get(&self)
    }

    fn index_into_mut(self, value: &mut Value) -> Option<&mut Value> {
        value.as_object_mut()?.get_mut(&self)
    }
}

impl ValueIndex for &String {
    fn index_into(self, value: &Value) -> Option<&Value> {
        value.as_object()?.get(self)
    }

    fn index_into_mut(self, value: &mut Value) -> Option<&mut Value> {
        value.as_object_mut()?.get_mut(self)
    }
}

static NULL: Value = Value::Null;

impl Index<&str> for Value {
    type Output = Self;

    fn index(&self, index: &str) -> &Self::Output {
        self.get(index).unwrap_or(&NULL)
    }
}

impl IndexMut<&str> for Value {
    fn index_mut(&mut self, index: &str) -> &mut Self::Output {
        if self.is_null() {
            *self = Self::Object(Map::new());
        }
        self.as_object_mut()
            .expect("cannot access a non-object JSON value with a string")
            .entry(index.to_owned())
            .or_default()
    }
}

/// Indexing by an owned key, as with `&str`: a missing key or a value that is
/// not an object gives `null`.
///
/// # Examples
///
/// ```
/// use blazingly_json::json;
///
/// let value = json!({"name": "bj"});
/// let key = String::from("name");
/// assert_eq!(value[&key], "bj");
/// assert_eq!(value[key], "bj");
/// ```
impl Index<String> for Value {
    type Output = Self;

    #[inline]
    fn index(&self, index: String) -> &Self::Output {
        &self[index.as_str()]
    }
}

/// Indexing by a borrowed `String` key, as with `&str`.
impl Index<&String> for Value {
    type Output = Self;

    #[inline]
    fn index(&self, index: &String) -> &Self::Output {
        &self[index.as_str()]
    }
}

/// Mutable indexing by an owned key, as with `&str`: `null` becomes an empty
/// object and a missing key is inserted as `null`; any other value panics.
impl IndexMut<String> for Value {
    #[inline]
    fn index_mut(&mut self, index: String) -> &mut Self::Output {
        if self.is_null() {
            *self = Self::Object(Map::new());
        }
        // The key is moved in when it is inserted, not copied.
        self.as_object_mut()
            .expect("cannot access a non-object JSON value with a string")
            .entry(index)
            .or_default()
    }
}

/// Mutable indexing by a borrowed `String` key, as with `&str`.
impl IndexMut<&String> for Value {
    #[inline]
    fn index_mut(&mut self, index: &String) -> &mut Self::Output {
        &mut self[index.as_str()]
    }
}

impl Index<usize> for Value {
    type Output = Self;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).unwrap_or(&NULL)
    }
}

impl IndexMut<usize> for Value {
    fn index_mut(&mut self, index: usize) -> &mut Self::Output {
        &mut self
            .as_array_mut()
            .expect("cannot access a non-array JSON value with an integer")[index]
    }
}

impl Serialize for Value {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Null => serializer.serialize_unit(),
            Self::Bool(value) => serializer.serialize_bool(*value),
            Self::Number(value) => value.serialize(serializer),
            Self::String(value) => serializer.serialize_str(value),
            Self::Array(value) => value.serialize(serializer),
            Self::Object(value) => value.serialize(serializer),
        }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(ValueVisitor { wide: None })
    }
}

/// The visitor behind `Value`'s `Deserialize`.
struct ValueVisitor<'a> {
    /// Set while reading the value of a number token map, which is the digits
    /// of a wide integer when it is a string of one: such a string becomes the
    /// number directly, and the flag tells the caller that it did. Never set
    /// with `arbitrary_precision`, whose token reads its digits by itself.
    #[cfg_attr(feature = "arbitrary_precision", allow(dead_code))]
    wide: Option<&'a mut WideRead>,
}

/// What reading the value of a number token map as a wide integer left behind:
/// whether it was one, and its digits when they are short enough to keep on the
/// stack (the longest integer a `Number` holds without a text of its own is 38
/// characters), so that the rare object that turns out not to be a number
/// after all gets its text back without formatting the integer again.
#[cfg_attr(feature = "arbitrary_precision", allow(dead_code))]
struct WideRead {
    converted: bool,
    len: usize,
    short: [u8; 40],
}

#[cfg_attr(feature = "arbitrary_precision", allow(dead_code))]
impl WideRead {
    const fn new() -> Self {
        Self {
            converted: false,
            len: 0,
            short: [0; 40],
        }
    }

    /// The digits seen, when they were kept.
    fn text(&self) -> Option<&str> {
        core::str::from_utf8(&self.short[..self.len])
            .ok()
            .filter(|text| !text.is_empty())
    }
}

impl<'de> Visitor<'de> for ValueVisitor<'_> {
    type Value = Value;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("any valid JSON value")
    }

    fn visit_unit<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_none<E>(self) -> Result<Self::Value, E> {
        Ok(Value::Null)
    }

    fn visit_bool<E>(self, value: bool) -> Result<Self::Value, E> {
        Ok(Value::Bool(value))
    }

    fn visit_i64<E>(self, value: i64) -> Result<Self::Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u64<E>(self, value: u64) -> Result<Self::Value, E> {
        Ok(Value::from(value))
    }

    fn visit_i128<E>(self, value: i128) -> Result<Self::Value, E> {
        Ok(Value::from(value))
    }

    fn visit_u128<E>(self, value: u128) -> Result<Self::Value, E> {
        Ok(Value::from(value))
    }

    fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<Self::Value, E> {
        Number::from_f64(value)
            .map(Value::Number)
            .ok_or_else(|| E::custom("non-finite JSON number"))
    }

    fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
        // Only the value of a number token map can be the digits of a wide
        // integer; any other string stays out of the out-of-line check.
        #[cfg(not(feature = "arbitrary_precision"))]
        if self.wide.is_some() {
            if let Some(number) = self.wide_number(value) {
                return Ok(number);
            }
        }
        Ok(Value::String(value.to_owned()))
    }

    fn visit_borrowed_str<E: serde::de::Error>(self, value: &'de str) -> Result<Self::Value, E> {
        self.visit_str(value)
    }

    fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
        #[cfg(not(feature = "arbitrary_precision"))]
        if self.wide.is_some() {
            if let Some(number) = self.wide_number(&value) {
                return Ok(number);
            }
        }
        Ok(Value::String(value))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::with_capacity(sequence.size_hint().unwrap_or(0));
        while let Some(value) = sequence.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut values = Map::new();
        // A parser's map does not know its size: its keys are read, and its
        // entries inserted, out of line (`first_key`, `next_key`, `put`), so
        // that neither the string reader nor the map insertion is part of the
        // frame this function adds to every nesting level of a parse. A map
        // that knows its size, such as the parser's number token map, is read
        // in place. The check is a constant once `A` is known.
        //
        // A number kept as text arrives as serde_json's one-entry token map.
        // Its key is told apart without being copied.
        let mut key = match first(&mut map)? {
            None => return Ok(Value::Object(values)),
            // With `arbitrary_precision` the token is strict: a map that
            // starts with it is a number or an error.
            #[cfg(feature = "arbitrary_precision")]
            Some(FirstKey::Token) => {
                let number = map.next_value_seed(crate::number::NumberTextSeed)?;
                crate::number::finish_token_map(map)?;
                return Ok(Value::Number(number));
            }
            // Without the feature, the only object read as a number is one
            // that is the token alone with the digits of one integer outside
            // `i64`/`u64` as its text. Those digits are kept as the number
            // straight from the parser's borrowed text, with no object built
            // around them (that was five allocations per number).
            #[cfg(not(feature = "arbitrary_precision"))]
            Some(FirstKey::Token) => match token_first(&mut map, &mut values)? {
                Ok(number) => return Ok(number),
                Err(next) => next,
            },
            Some(FirstKey::Other(key)) => Some(key),
        };
        // One recursion site for every entry.
        while let Some(name) = key {
            let value = map.next_value()?;
            if map.size_hint().is_some() {
                values.insert(name, value);
                key = map.next_key()?;
            } else {
                put(&mut values, name, value);
                key = next_key(&mut map)?;
            }
        }
        // Any other object is just an object. The check is a length comparison
        // for an ordinary one, so the parsing loop above is the plain one.
        #[cfg(not(feature = "arbitrary_precision"))]
        if let Some(number) = token_object_number(&values) {
            return Ok(Value::Number(number));
        }
        Ok(Value::Object(values))
    }
}

/// The first key of a map: see `ValueVisitor::visit_map`. A call of its own
/// in an unoptimized build too, so its temporaries are not in that frame.
#[inline]
fn first<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<FirstKey>, A::Error> {
    if map.size_hint().is_some() {
        map.next_key_seed(FirstKeySeed)
    } else {
        first_key(map)
    }
}

/// The first key of a map that does not know its size, out of line: see
/// `ValueVisitor::visit_map`.
#[inline(never)]
fn first_key<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<FirstKey>, A::Error> {
    map.next_key_seed(FirstKeySeed)
}

/// A later key of such a map, out of line for the same reason.
#[inline(never)]
fn next_key<'de, A: MapAccess<'de>>(map: &mut A) -> Result<Option<String>, A::Error> {
    map.next_key()
}

/// An entry of such a map, out of line for the same reason: the arguments
/// and result of the insertion are not part of the frame either.
#[inline(never)]
fn put(values: &mut Map<String, Value>, key: String, value: Value) {
    values.insert(key, value);
}

/// The rare object whose first key is the number token, out of line so that its
/// buffer is not part of every nesting level's frame: `Ok` with the number, or
/// `Err` with the next key once the entries read so far are in `values`.
#[cfg(not(feature = "arbitrary_precision"))]
#[inline(never)]
#[allow(clippy::type_complexity)]
fn token_first<'de, A: MapAccess<'de>>(
    map: &mut A,
    values: &mut Map<String, Value>,
) -> Result<Result<Value, Option<String>>, A::Error> {
    let mut read = WideRead::new();
    let value = map.next_value_seed(WideValueSeed(&mut read))?;
    if read.converted {
        let Some(key) = map.next_key::<String>()? else {
            return Ok(Ok(value));
        };
        // More entries follow: an ordinary object after all.
        values.insert(
            String::from(crate::number::NUMBER_TOKEN),
            Value::String(value_text(&read, &value)),
        );
        return Ok(Err(Some(key)));
    }
    values.insert(String::from(crate::number::NUMBER_TOKEN), value);
    Ok(Err(map.next_key()?))
}

#[cfg(not(feature = "arbitrary_precision"))]
impl ValueVisitor<'_> {
    /// The number for the text of a number token map's value, when the text
    /// is the digits of a wide integer. Marks the read as converted.
    #[inline(never)]
    fn wide_number(self, text: &str) -> Option<Value> {
        let read = self.wide?;
        let number = Number::wide_integer(text)?;
        read.converted = true;
        if text.len() <= read.short.len() {
            read.short[..text.len()].copy_from_slice(text.as_bytes());
            read.len = text.len();
        }
        Some(Value::Number(number))
    }
}

/// The text of the number a [`ValueVisitor`] made from a token's digits: the
/// digits it kept, or else the text the number holds (a long one always does).
#[cfg(not(feature = "arbitrary_precision"))]
fn value_text(read: &WideRead, value: &Value) -> String {
    let text = read.text().or_else(|| match value {
        Value::Number(number) => number.stored_text(),
        _ => None,
    });
    String::from(text.unwrap_or_default())
}

/// The first key of a map being read as a `Value`: the number token, or any
/// other key as an owned string.
enum FirstKey {
    Token,
    Other(String),
}

/// Reads a map key as a [`FirstKey`].
struct FirstKeySeed;

impl<'de> serde::de::DeserializeSeed<'de> for FirstKeySeed {
    type Value = FirstKey;

    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<FirstKey, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for FirstKeySeed {
    type Value = FirstKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    fn visit_str<E>(self, value: &str) -> Result<FirstKey, E> {
        Ok(if value == crate::number::NUMBER_TOKEN {
            FirstKey::Token
        } else {
            FirstKey::Other(value.to_owned())
        })
    }

    fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> Result<FirstKey, E> {
        match core::str::from_utf8(value) {
            Ok(text) => self.visit_str(text),
            Err(_) => Err(E::invalid_value(serde::de::Unexpected::Bytes(value), &self)),
        }
    }

    fn visit_byte_buf<E: serde::de::Error>(self, value: Vec<u8>) -> Result<FirstKey, E> {
        match String::from_utf8(value) {
            Ok(text) => self.visit_string(text),
            Err(error) => Err(E::invalid_value(
                serde::de::Unexpected::Bytes(&error.into_bytes()),
                &self,
            )),
        }
    }

    fn visit_string<E>(self, value: String) -> Result<FirstKey, E> {
        Ok(if value == crate::number::NUMBER_TOKEN {
            FirstKey::Token
        } else {
            FirstKey::Other(value)
        })
    }
}
/// Reads the value of a number token map as a `Value`, telling whether it was
/// a string of the digits of a wide integer, which is then the number.
#[cfg(not(feature = "arbitrary_precision"))]
struct WideValueSeed<'a>(&'a mut WideRead);

#[cfg(not(feature = "arbitrary_precision"))]
impl<'de> serde::de::DeserializeSeed<'de> for WideValueSeed<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor { wide: Some(self.0) })
    }
}
/// The number a parsed object stands for, without `arbitrary_precision`: an
/// object that is the number token alone with the digits of an integer outside
/// `i64`/`u64` as its text (what this crate hands a visitor for such an
/// integer). Any other object is just an object, so a document that was
/// written out reads back as it was. `Document::to_value` applies the same
/// rule to the object it builds.
///
/// A one-member object costs one length comparison; only a token key is
/// looked at further.
#[cfg(not(feature = "arbitrary_precision"))]
#[inline]
pub(crate) fn token_object_number(values: &Map<String, Value>) -> Option<Number> {
    if values.len() != 1 {
        return None;
    }
    let (key, Value::String(text)) = values.iter().next()? else {
        return None;
    };
    if key.len() != crate::number::NUMBER_TOKEN.len() {
        return None;
    }
    token_number(key, text)
}

#[cfg(not(feature = "arbitrary_precision"))]
#[cold]
#[inline(never)]
fn token_number(key: &str, text: &str) -> Option<Number> {
    (key == crate::number::NUMBER_TOKEN).then(|| Number::from_token_text(text))?
}

/// Compact JSON with `{}`, as [`to_string`](crate::to_string) writes it;
/// pretty-printed JSON with `{:#}`, as
/// [`to_string_pretty`](crate::to_string_pretty) writes it (two spaces a
/// level), the same text as `serde_json`'s `{:#}`. The pretty form is written
/// into the formatter piece by piece, with no intermediate `String`.
///
/// # Examples
///
/// ```
/// use blazingly_json::json;
///
/// let value = json!({"id": 7, "tags": ["a"]});
/// assert_eq!(format!("{value}"), r#"{"id":7,"tags":["a"]}"#);
/// assert_eq!(
///     format!("{value:#}"),
///     "{\n  \"id\": 7,\n  \"tags\": [\n    \"a\"\n  ]\n}"
/// );
/// ```
impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if formatter.alternate() {
            return display_pretty(self, formatter);
        }
        match crate::to_string(self) {
            Ok(encoded) => formatter.write_str(&encoded),
            Err(_) => Err(fmt::Error),
        }
    }
}

/// `{:#}`: the pretty serializer, writing straight into the formatter.
#[inline(never)]
fn display_pretty(value: &Value, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
    let mut serializer = crate::Serializer::pretty(FormatterOutput(formatter));
    value.serialize(&mut serializer).map_err(|_| fmt::Error)
}

/// A serializer output that writes into a `fmt::Formatter`.
struct FormatterOutput<'a, 'b>(&'a mut fmt::Formatter<'b>);

impl crate::ser::sealed::Sealed for FormatterOutput<'_, '_> {}

// `FormatterOutput` does not implement `io::Write`, so this does not overlap
// the serializer's blanket impl.
impl crate::ser::Output for FormatterOutput<'_, '_> {
    #[inline]
    fn write_str(&mut self, text: &str) -> crate::io::Result<()> {
        self.0
            .write_str(text)
            .map_err(|fmt::Error| crate::io::Error::from(crate::io::ErrorKind::Other))
    }
}

/// Parses one JSON document, as [`from_str`](crate::from_str) does.
///
/// # Examples
///
/// ```
/// use blazingly_json::{json, Value};
///
/// let value: Value = r#"{"id": 7}"#.parse()?;
/// assert_eq!(value, json!({"id": 7}));
/// assert!("[1,".parse::<Value>().is_err());
/// # Ok::<(), blazingly_json::Error>(())
/// ```
impl core::str::FromStr for Value {
    type Err = Error;

    #[inline]
    fn from_str(text: &str) -> Result<Self, Error> {
        crate::from_str(text)
    }
}

/// An object, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::{Map, Value};
///
/// let mut map = Map::new();
/// map.insert(String::from("a"), Value::from(1));
/// assert_eq!(Value::from(map).to_string(), r#"{"a":1}"#);
/// ```
impl From<Map<String, Value>> for Value {
    #[inline]
    fn from(value: Map<String, Value>) -> Self {
        Self::Object(value)
    }
}

/// A string, borrowed or owned, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
/// use std::borrow::Cow;
///
/// assert_eq!(Value::from(Cow::Borrowed("a")), "a");
/// assert_eq!(Value::from(Cow::<str>::Owned(String::from("b"))), "b");
/// ```
impl From<Cow<'_, str>> for Value {
    #[inline]
    fn from(value: Cow<'_, str>) -> Self {
        Self::String(value.into_owned())
    }
}

/// An array of the elements, converted, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
///
/// let items: &[u8] = &[1, 2];
/// assert_eq!(Value::from(items).to_string(), "[1,2]");
/// ```
impl<T: Clone + Into<Value>> From<&[T]> for Value {
    fn from(value: &[T]) -> Self {
        Self::Array(value.iter().cloned().map(Into::into).collect())
    }
}

/// An array of the elements, converted, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
///
/// assert_eq!(Value::from(["a", "b"]).to_string(), r#"["a","b"]"#);
/// ```
impl<T: Into<Value>, const N: usize> From<[T; N]> for Value {
    fn from(value: [T; N]) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}

/// Collects into an array, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
///
/// let value: Value = (1..=3).collect();
/// assert_eq!(value.to_string(), "[1,2,3]");
/// ```
impl<T: Into<Value>> FromIterator<T> for Value {
    fn from_iter<I: IntoIterator<Item = T>>(iter: I) -> Self {
        Self::Array(iter.into_iter().map(Into::into).collect())
    }
}

/// Collects key-value pairs into an object, as in `serde_json`: a later
/// pair replaces an earlier one with the same key.
///
/// # Examples
///
/// ```
/// use blazingly_json::Value;
///
/// let value: Value = [("b", 2), ("a", 1), ("b", 3)].into_iter().collect();
/// assert_eq!(value.to_string(), r#"{"a":1,"b":3}"#);
/// ```
impl<K: Into<String>, V: Into<Value>> FromIterator<(K, V)> for Value {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self::Object(
            iter.into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }
}

impl From<()> for Value {
    fn from((): ()) -> Self {
        Self::Null
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<String> for Value {
    fn from(value: String) -> Self {
        Self::String(value)
    }
}

impl From<&str> for Value {
    fn from(value: &str) -> Self {
        Self::String(value.to_owned())
    }
}

impl From<Number> for Value {
    fn from(value: Number) -> Self {
        Self::Number(value)
    }
}

macro_rules! from_number {
    ($($type:ty),+ $(,)?) => {
        $(
            impl From<$type> for Value {
                fn from(value: $type) -> Self {
                    Self::Number(Number::from(value))
                }
            }
        )+
    };
}

// `i128` and `u128` are held exactly: outside the 64-bit range, as digits.
from_number!(i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize);

impl From<f32> for Value {
    fn from(value: f32) -> Self {
        Number::from_f64(f64::from(value)).map_or(Self::Null, Self::Number)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Number::from_f64(value).map_or(Self::Null, Self::Number)
    }
}

impl<T: Into<Value>> From<Option<T>> for Value {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(value: Vec<T>) -> Self {
        Self::Array(value.into_iter().map(Into::into).collect())
    }
}

macro_rules! partial_eq_value {
    ($($type:ty),+ $(,)?) => {
        $(
            impl PartialEq<$type> for Value {
                fn eq(&self, other: &$type) -> bool {
                    self == &Value::from(*other)
                }
            }

            impl PartialEq<Value> for $type {
                fn eq(&self, other: &Value) -> bool {
                    &Value::from(*self) == other
                }
            }
        )+
    };
}

partial_eq_value!(bool, i8, i16, i32, i64, i128, isize, u8, u16, u32, u64, u128, usize, f32, f64);

impl PartialEq<str> for Value {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == Some(other)
    }
}

impl PartialEq<&str> for Value {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == Some(*other)
    }
}

impl PartialEq<Value> for str {
    fn eq(&self, other: &Value) -> bool {
        other == self
    }
}

impl PartialEq<Value> for &str {
    fn eq(&self, other: &Value) -> bool {
        other == *self
    }
}

/// A string value equal to the `String`, as in `serde_json`.
///
/// # Examples
///
/// ```
/// use blazingly_json::json;
///
/// assert_eq!(json!("a"), String::from("a"));
/// assert_eq!(String::from("a"), json!("a"));
/// assert_ne!(json!(1), String::from("1"));
/// ```
impl PartialEq<String> for Value {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.as_str() == Some(other.as_str())
    }
}

impl PartialEq<Value> for String {
    #[inline]
    fn eq(&self, other: &Value) -> bool {
        other == self
    }
}

/// Deserializes a typed value directly from an owned [`Value`].
///
/// # Errors
///
/// Returns an error when the value does not match `T`.
pub fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    T::deserialize(value)
}
