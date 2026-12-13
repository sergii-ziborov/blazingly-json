#[cfg(target_pointer_width = "64")]
use crate::map::{KeySeed, Order};
use crate::map::{ObjectBuilder, ParsedKey};
use crate::{Decimal, Error, Map, Number};
use core::fmt;
use core::mem;
use core::ops::{Index, IndexMut};
use serde::de::{DeserializeOwned, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::prelude::*;

pub use crate::raw_value::{to_raw_value, RawValue};

/// An owned JSON value.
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
            .get_or_insert_null(index)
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
        deserializer.deserialize_any(ValueVisitor {
            wide: None,
            #[cfg(target_pointer_width = "64")]
            before: None,
        })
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
    /// Set for an element of an array: the element before it, whose size an
    /// array or object read here takes as its first room (see
    /// [`ElementSeed`]).
    #[cfg(target_pointer_width = "64")]
    before: Option<&'a Value>,
}

/// The most entries or elements, and bytes of key text, an array or object
/// reserves because the element before it in the same array had as many: one
/// big element does not make every small one after it reserve as much.
#[cfg(target_pointer_width = "64")]
const LIKE_MAX: usize = 64;
#[cfg(target_pointer_width = "64")]
const LIKE_TEXT_MAX: usize = 1024;

/// The room for an array that is an element of an array: as many elements as
/// the element before it, when that was an array too (capped).
#[cfg(target_pointer_width = "64")]
#[inline(never)]
fn elements_like(before: Option<&Value>) -> usize {
    match before {
        Some(Value::Array(values)) => values.len().min(LIKE_MAX),
        _ => 0,
    }
}

/// The room for an object that is an element of an array: as many entries and
/// bytes of key text as the element before it, when that was an object too
/// (capped), and the order its keys were sorted into, to try first.
#[cfg(target_pointer_width = "64")]
#[inline(never)]
fn entries_like(before: Option<&Value>) -> Option<(usize, usize, Order)> {
    match before {
        Some(Value::Object(values)) => values
            .parse_room()
            .filter(|&(entries, _, _)| entries > 0)
            .map(|(entries, key_bytes, order)| {
                (entries.min(LIKE_MAX), key_bytes.min(LIKE_TEXT_MAX), order)
            }),
        _ => None,
    }
}

/// The seed for the first key of an object: the builder's, with the room of
/// the element before it (see [`entries_like`]) where [`SIBLINGS`] is true.
#[cfg(target_pointer_width = "64")]
#[inline]
fn first_seed<'b>(builder: &'b mut ObjectBuilder, before: Option<&Value>) -> KeySeed<'b> {
    builder.first_key_seed(entries_like(before))
}

/// Reads an element of an array as a `Value` sized like `.0`, the element
/// before it: the elements of an array (records, rows, points) are mostly of
/// one shape, and a container that gets its room at once needs neither the
/// reallocations of growing nor the one of giving back what it did not use.
#[cfg(target_pointer_width = "64")]
struct ElementSeed<'a>(Option<&'a Value>);

#[cfg(target_pointer_width = "64")]
impl<'de> serde::de::DeserializeSeed<'de> for ElementSeed<'_> {
    type Value = Value;

    #[inline]
    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor {
            wide: None,
            before: self.0,
        })
    }
}

/// The vector of an array: room for as many elements as the parser says it
/// has or, for an element of an array, as the element before it had.
#[cfg(target_pointer_width = "64")]
#[inline(never)]
fn new_elements(hint: Option<usize>, before: Option<&Value>) -> Vec<Value> {
    Vec::with_capacity(hint.unwrap_or(0).max(elements_like(before)))
}

/// The end of an array that is an element of an array: gives back the room
/// the guess of [`elements_like`] left unused when the array is empty, or by
/// the rule a parsed object's entries follow (at least four elements and a
/// quarter of the room). An array that outgrew its guess has grown as any
/// other and keeps its room as any other.
#[cfg(target_pointer_width = "64")]
#[inline(never)]
fn trim_elements(values: &mut Vec<Value>, before: Option<&Value>) {
    let guess = elements_like(before);
    let spare = values.capacity() - values.len();
    if guess > 0
        && values.capacity() == guess
        && (values.is_empty() || (spare >= 4 && spare * 4 >= guess))
    {
        values.shrink_to_fit();
    }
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

    #[cfg(not(target_pointer_width = "64"))]
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        let mut values = Vec::with_capacity(sequence.size_hint().unwrap_or(0));
        while let Some(value) = sequence.next_element()? {
            values.push(value);
        }
        Ok(Value::Array(values))
    }

    #[cfg(target_pointer_width = "64")]
    fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Self::Value, A::Error> {
        // The room is made, and given back, out of line: an array is one level
        // of the recursion, whose frame must not grow.
        let mut values = new_elements(sequence.size_hint(), self.before);
        // Each element is read with the one before it at hand, to be sized
        // like it.
        while let Some(value) = sequence.next_element_seed(ElementSeed(values.last()))? {
            values.push(value);
        }
        if self.before.is_some() {
            trim_elements(&mut values, self.before);
        }
        Ok(Value::Array(values))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        // Keys go straight into the map's key text: no key is allocated on
        // its own.
        let mut builder = ObjectBuilder::new();
        // A parser's map does not know its size: its keys are read, and its
        // entries added, out of line (`next_key`, `put`), so
        // that neither the string reader nor the map insertion is part of the
        // frame this function adds to every nesting level of a parse. A map
        // that knows its size, such as the parser's number token map, is read
        // in place. The check is a constant once `A` is known.
        //
        // A number kept as text arrives as serde_json's one-entry token map.
        // Its key is told apart without being copied.
        #[cfg(target_pointer_width = "64")]
        let first_key = first(&mut map, &mut builder, self.before)?;
        #[cfg(not(target_pointer_width = "64"))]
        let first_key = first(&mut map, &mut builder)?;
        let mut key = match first_key {
            None => return Ok(Value::Object(Map::new())),
            // With `arbitrary_precision` the token is strict: a map that
            // starts with it is a number or an error.
            #[cfg(feature = "arbitrary_precision")]
            Some(FirstKey::Token(_)) => {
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
            Some(FirstKey::Token(token)) => match token_first(&mut map, &mut builder, token)? {
                Ok(number) => return Ok(number),
                Err(next) => next,
            },
            Some(FirstKey::Other(key)) => Some(key),
        };
        // One recursion site for every entry.
        while let Some(name) = key {
            let value = map.next_value()?;
            if map.size_hint().is_some() {
                builder.push(name, value);
                key = map.next_key_seed(builder.key_seed())?;
            } else {
                put(&mut builder, name, value);
                #[cfg(target_pointer_width = "64")]
                let next = next_key(&mut map, builder.key_seed())?;
                #[cfg(not(target_pointer_width = "64"))]
                let next = next_key(&mut map, &mut builder)?;
                key = next;
            }
        }
        let values = builder.finish();
        // Any other object is just an object. The check is a length comparison
        // for an ordinary one, so the parsing loop above is the plain one.
        #[cfg(not(feature = "arbitrary_precision"))]
        if let Some(number) = token_object_number(&values) {
            return Ok(Value::Number(number));
        }
        Ok(Value::Object(values))
    }
}

/// The first key of a map: see `ValueVisitor::visit_map`. It is read like
/// every other key, through the builder's seed (one copy of the key reader
/// per map type, not two), and then told apart from the number token. A
/// call of its own in an unoptimized build too, so its temporaries are not
/// in that frame. `before` is set for an element of an array: the map gets
/// the room of the element before it on 64-bit targets.
#[inline]
fn first<'de, A: MapAccess<'de>>(
    map: &mut A,
    builder: &mut ObjectBuilder,
    #[cfg(target_pointer_width = "64")] before: Option<&Value>,
) -> Result<Option<FirstKey>, A::Error> {
    #[cfg(not(target_pointer_width = "64"))]
    let key = if map.size_hint().is_some() {
        map.next_key_seed(builder.key_seed())?
    } else {
        next_key(map, builder)?
    };
    #[cfg(target_pointer_width = "64")]
    let key = if map.size_hint().is_some() {
        map.next_key_seed(first_seed(builder, before))?
    } else {
        next_key(map, first_seed(builder, before))?
    };
    Ok(key.map(|key| {
        if builder.is_token(&key) {
            FirstKey::Token(key)
        } else {
            FirstKey::Other(key)
        }
    }))
}

/// A key of a map that does not know its size, out of line: see
/// `ValueVisitor::visit_map`. The first key and the later ones are read by
/// this one function.
#[cfg(target_pointer_width = "64")]
#[inline(never)]
fn next_key<'de, A: MapAccess<'de>>(
    map: &mut A,
    seed: KeySeed<'_>,
) -> Result<Option<ParsedKey>, A::Error> {
    map.next_key_seed(seed)
}

#[cfg(not(target_pointer_width = "64"))]
#[inline(never)]
fn next_key<'de, A: MapAccess<'de>>(
    map: &mut A,
    builder: &mut ObjectBuilder,
) -> Result<Option<ParsedKey>, A::Error> {
    map.next_key_seed(builder.key_seed())
}

/// An entry of such a map, out of line for the same reason: the arguments
/// and result of the insertion are not part of the frame either.
#[inline(never)]
fn put(builder: &mut ObjectBuilder, key: ParsedKey, value: Value) {
    builder.push(key, value);
}

/// The rare object whose first key is the number token, out of line so that its
/// buffer is not part of every nesting level's frame: `Ok` with the number, or
/// `Err` with the next key once the entries read so far are in `builder`.
#[cfg(not(feature = "arbitrary_precision"))]
#[inline(never)]
#[allow(clippy::type_complexity)]
fn token_first<'de, A: MapAccess<'de>>(
    map: &mut A,
    builder: &mut ObjectBuilder,
    token: ParsedKey,
) -> Result<Result<Value, Option<ParsedKey>>, A::Error> {
    let mut read = WideRead::new();
    let value = map.next_value_seed(WideValueSeed(&mut read))?;
    if read.converted {
        // The next key is read as a string of its own: the token's entry has
        // to be in the builder first, because a pushed key must be the last
        // text appended to the key text. It is read with the builder's seed
        // type, so the map's key reader is not compiled a second time.
        let Some(key) = map.next_key_seed(crate::map::KeySeed::Owned)? else {
            return Ok(Ok(value));
        };
        // More entries follow: an ordinary object after all. The token's key
        // is still the last text appended.
        builder.push(token, Value::String(value_text(&read, &value)));
        let key = match key {
            ParsedKey::Owned(key) => builder.key_seed().visit_str(&key)?,
            span @ ParsedKey::Span(..) => span,
        };
        return Ok(Err(Some(key)));
    }
    builder.push(token, value);
    Ok(Err(map.next_key_seed(builder.key_seed())?))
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

/// The first key of a map being read as a `Value`, appended to the builder's
/// key text: the number token, or any other key.
#[cfg_attr(feature = "arbitrary_precision", allow(dead_code))]
enum FirstKey {
    Token(ParsedKey),
    Other(ParsedKey),
}

/// Reads the value of a number token map as a `Value`, telling whether it was
/// a string of the digits of a wide integer, which is then the number.
#[cfg(not(feature = "arbitrary_precision"))]
struct WideValueSeed<'a>(&'a mut WideRead);

#[cfg(not(feature = "arbitrary_precision"))]
impl<'de> serde::de::DeserializeSeed<'de> for WideValueSeed<'_> {
    type Value = Value;

    fn deserialize<D: serde::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(ValueVisitor {
            wide: Some(self.0),
            #[cfg(target_pointer_width = "64")]
            before: None,
        })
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
    let (key, Value::String(text)) = values.only_parsed_entry()? else {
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

impl fmt::Display for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match crate::to_string(self) {
            Ok(encoded) => formatter.write_str(&encoded),
            Err(_) => Err(fmt::Error),
        }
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

/// Deserializes a typed value directly from an owned [`Value`].
///
/// # Errors
///
/// Returns an error when the value does not match `T`.
pub fn from_value<T: DeserializeOwned>(value: Value) -> Result<T, Error> {
    T::deserialize(value)
}
