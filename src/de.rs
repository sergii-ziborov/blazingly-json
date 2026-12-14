use crate::decimal::DECIMAL_TOKEN;
use crate::map_key::KeyDeserializer;
use crate::raw::RAW_JSON_TOKEN;
use crate::raw_value::RAW_VALUE_TOKEN;
use crate::swar::find_string_special;
use crate::{Error, Limits, Result};
use core::fmt;
use core::str;
use serde::de::value::BorrowedStrDeserializer;
use serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};
use serde::Deserialize;

use crate::prelude::*;

#[inline]
pub(crate) fn compact_number_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    if bytes.get(index) == Some(&b'-') {
        index += 1;
    }

    match bytes.get(index).copied()? {
        b'0' => {
            index += 1;
            if bytes.get(index).is_some_and(u8::is_ascii_digit) {
                return None;
            }
        }
        b'1'..=b'9' => {
            index += 1;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
        }
        _ => return None,
    }

    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == fraction_start {
            return None;
        }
    }

    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exponent_start = index;
        while bytes.get(index).is_some_and(u8::is_ascii_digit) {
            index += 1;
        }
        if index == exponent_start {
            return None;
        }
    }

    Some(index)
}

#[inline]
fn compact_number_array_end(bytes: &[u8], start: usize, remaining_depth: usize) -> Option<usize> {
    if remaining_depth < 1 {
        return None;
    }
    let mut index = start;
    if bytes.get(index) != Some(&b'[') {
        return None;
    }
    index += 1;
    if bytes.get(index) == Some(&b']') {
        return Some(index + 1);
    }

    loop {
        index = compact_number_end(bytes, index)?;
        match bytes.get(index) {
            Some(b',') => index += 1,
            Some(b']') => return Some(index + 1),
            _ => return None,
        }
    }
}

#[inline]
fn find_string_hot(bytes: &[u8]) -> Option<usize> {
    if bytes.len() < 8 {
        bytes
            .iter()
            .position(|&byte| byte < 0x20 || matches!(byte, b'"' | b'\\'))
    } else {
        find_string_special(bytes)
    }
}

#[inline]
fn compact_plain_string_end(bytes: &[u8], start: usize) -> Option<usize> {
    if bytes.get(start) != Some(&b'"') {
        return None;
    }
    let content_start = start + 1;
    let special = content_start + find_string_special(&bytes[content_start..])?;
    (bytes[special] == b'"').then_some(special + 1)
}

#[inline]
fn compact_scalar_end(bytes: &[u8], start: usize) -> Option<usize> {
    match bytes.get(start).copied()? {
        b'"' => compact_plain_string_end(bytes, start),
        b'-' | b'0'..=b'9' => compact_number_end(bytes, start),
        b't' if bytes.get(start..start + 4) == Some(b"true") => Some(start + 4),
        b'f' if bytes.get(start..start + 5) == Some(b"false") => Some(start + 5),
        b'n' if bytes.get(start..start + 4) == Some(b"null") => Some(start + 4),
        _ => None,
    }
}

#[inline]
const fn compact_raw_allowed(limits: &Limits) -> bool {
    limits.max_string == usize::MAX
        && limits.max_number == usize::MAX
        && limits.max_collection == usize::MAX
}

#[inline]
fn compact_flat_object_array_end(
    bytes: &[u8],
    start: usize,
    remaining_depth: usize,
) -> Option<usize> {
    if bytes.get(start..start + 2) == Some(b"[]") {
        return (remaining_depth >= 1).then_some(start + 2);
    }
    if remaining_depth < 2 {
        return None;
    }
    if bytes.get(start..start + 2) != Some(b"[{") {
        return None;
    }

    let mut index = start + 2;
    loop {
        if bytes.get(index) != Some(&b'}') {
            loop {
                index = compact_plain_string_end(bytes, index)?;
                if bytes.get(index) != Some(&b':') {
                    return None;
                }
                index = compact_scalar_end(bytes, index + 1)?;
                match bytes.get(index) {
                    Some(b',') => index += 1,
                    Some(b'}') => break,
                    _ => return None,
                }
            }
        }

        index += 1;
        match bytes.get(index) {
            Some(b',') if bytes.get(index + 1) == Some(&b'{') => index += 2,
            Some(b']') => return Some(index + 1),
            _ => return None,
        }
    }
}

/// How a container failed to end, before the error text is built.
#[derive(Clone, Copy)]
enum EndError {
    TrailingComma,
    Trailing,
    Eof,
}

struct BorrowedRawMap<'de> {
    raw: Option<&'de str>,
    key_emitted: bool,
}

impl<'de> BorrowedRawMap<'de> {
    #[inline]
    const fn new(raw: &'de str) -> Self {
        Self {
            raw: Some(raw),
            key_emitted: false,
        }
    }
}

impl<'de> MapAccess<'de> for BorrowedRawMap<'de> {
    type Error = Error;

    #[inline]
    fn next_key_seed<K>(&mut self, seed: K) -> Result<Option<K::Value>>
    where
        K: DeserializeSeed<'de>,
    {
        if self.raw.is_none() || self.key_emitted {
            return Ok(None);
        }
        self.key_emitted = true;
        seed.deserialize(BorrowedStrDeserializer::<Error>::new(RAW_VALUE_TOKEN))
            .map(Some)
    }

    #[inline]
    fn next_value_seed<V>(&mut self, seed: V) -> Result<V::Value>
    where
        V: DeserializeSeed<'de>,
    {
        if !self.key_emitted {
            return Err(Error::message("raw value requested before its marker"));
        }
        let raw = self
            .raw
            .take()
            .ok_or_else(|| Error::message("raw value was already consumed"))?;
        seed.deserialize(BorrowedStrDeserializer::<Error>::new(raw))
    }
}

/// A zero-copy Serde deserializer over a UTF-8 JSON slice.
pub struct Deserializer<'de> {
    input: &'de [u8],
    source: Option<&'de str>,
    index: usize,
    depth: usize,
    limits: Limits,
    value_pending: bool,
    open_limits: bool,
    /// Reused buffer for decoding escaped strings, from the second one on;
    /// `None` until the first is decoded. See `parse_escaped_string`.
    scratch: Option<String>,
}

#[inline]
const fn limits_are_open(limits: Limits) -> bool {
    limits.max_input == usize::MAX
        && limits.max_string == usize::MAX
        && limits.max_number == usize::MAX
        && limits.max_collection == usize::MAX
}

/// A low-level, allocation-free cursor for routing selected object fields.
///
/// Prefer normal Serde deserialization for application models. `JsonCursor` is
/// intended for protocol envelopes whose hot path must inspect a few fields
/// and defer large nested values as [`crate::RawJson`].
pub struct JsonCursor<'de> {
    deserializer: Deserializer<'de>,
}

/// Streaming view over one JSON object visited by [`JsonCursor::object`].
pub struct Object<'cursor, 'de> {
    deserializer: &'cursor mut Deserializer<'de>,
    first: bool,
    finished: bool,
    members: usize,
}

/// One object member. The value must be consumed with one of this type's
/// methods before requesting the next field or finishing the object.
///
/// Dropping an unread field is treated as an error on the next
/// [`Object::next_field`] call or when the object is completed.
#[must_use = "unread object fields leave the cursor in an invalid state"]
pub struct Field<'cursor, 'de> {
    name: Cow<'de, str>,
    deserializer: &'cursor mut Deserializer<'de>,
}

impl<'de> JsonCursor<'de> {
    /// Creates a cursor over a byte slice.
    #[must_use]
    #[inline]
    pub const fn from_slice(input: &'de [u8]) -> Self {
        Self::from_slice_with(input, Limits::DEFAULT)
    }

    /// Creates a cursor over a byte slice with explicit resource limits.
    #[must_use]
    #[inline]
    pub const fn from_slice_with(input: &'de [u8], limits: Limits) -> Self {
        Self {
            deserializer: Deserializer::from_slice_with(input, limits),
        }
    }

    /// Creates a cursor over a UTF-8 string.
    #[must_use]
    #[inline]
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &'de str) -> Self {
        Self::from_str_with(input, Limits::DEFAULT)
    }

    /// Creates a cursor over a UTF-8 string with explicit resource limits.
    #[must_use]
    #[inline]
    pub fn from_str_with(input: &'de str, limits: Limits) -> Self {
        Self {
            deserializer: Deserializer::from_str_with(input, limits),
        }
    }

    /// Visits the next value as an object.
    ///
    /// Unvisited fields are validated and skipped before this method returns.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON or when the next value is not an
    /// object.
    #[inline]
    pub fn object<T>(
        &mut self,
        visitor: impl FnOnce(&mut Object<'_, 'de>) -> Result<T>,
    ) -> Result<T> {
        self.deserializer.ensure_input_limit()?;
        visit_object(&mut self.deserializer, visitor)
    }

    /// Verifies that no trailing value or garbage remains.
    ///
    /// # Errors
    ///
    /// Returns an error when non-whitespace input remains.
    #[inline]
    pub fn end(&mut self) -> Result<()> {
        self.deserializer.end()
    }
}

impl<'de> Object<'_, 'de> {
    /// Returns the next field, or `None` after the closing brace.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed object syntax.
    #[inline]
    pub fn next_field(&mut self) -> Result<Option<Field<'_, 'de>>> {
        if self.finished {
            return Ok(None);
        }
        if self.deserializer.value_pending {
            return Err(self.deserializer.error("object value was not consumed"));
        }
        self.deserializer.skip_whitespace();
        if self.deserializer.input.get(self.deserializer.index) == Some(&b'}') {
            self.deserializer.index += 1;
            self.deserializer.leave();
            self.finished = true;
            return Ok(None);
        }
        if self.first {
            self.first = false;
        } else {
            self.deserializer.expect_byte(b',')?;
            if self.deserializer.peek() == Some(b'}') {
                return Err(self.deserializer.error("trailing comma in object"));
            }
        }
        self.members += 1;
        self.deserializer.check_collection(self.members)?;
        let name = self.deserializer.parse_string()?;
        self.deserializer.expect_byte(b':')?;
        self.deserializer.value_pending = true;
        Ok(Some(Field {
            name,
            deserializer: self.deserializer,
        }))
    }

    #[inline]
    fn finish(&mut self) -> Result<()> {
        while let Some(field) = self.next_field()? {
            field.skip()?;
        }
        Ok(())
    }

    /// Locates an unlocated error returned by the visitor, such as a missing,
    /// duplicate or unknown field. When a field name was read but its value was
    /// not, the error is positioned after that name, like `serde_json`.
    #[cold]
    #[inline(never)]
    fn locate(&self, error: Error) -> Error {
        if self.deserializer.value_pending {
            self.deserializer
                .locate_at(error, self.deserializer.index.saturating_sub(1))
        } else {
            self.deserializer.locate(error)
        }
    }
}

impl Drop for Object<'_, '_> {
    fn drop(&mut self) {
        if !self.finished {
            self.deserializer.leave();
        }
    }
}

impl<'de> Field<'_, 'de> {
    /// Returns this member's decoded field name.
    #[must_use]
    #[inline]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Skips and validates this member's value without constructing it.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON.
    #[inline]
    pub fn skip(self) -> Result<()> {
        self.deserializer.value_pending = false;
        self.deserializer.skip_value()
    }

    /// Captures this member's value without allocating.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON.
    #[inline]
    pub fn raw(self) -> Result<crate::RawJson<'de>> {
        self.deserializer.value_pending = false;
        self.deserializer.capture_raw().map(crate::RawJson::new)
    }

    /// Decodes this member as a string, borrowing when it has no escapes.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is not a valid JSON string.
    #[inline]
    pub fn string(self) -> Result<Cow<'de, str>> {
        self.deserializer.value_pending = false;
        self.deserializer.parse_string_value()
    }

    /// Decodes this member as a boolean.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is not `true` or `false`.
    #[inline]
    pub fn boolean(self) -> Result<bool> {
        self.deserializer.value_pending = false;
        self.deserializer.parse_bool()
    }

    /// Decodes this member as an unsigned 64-bit integer.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is not an unsigned JSON integer.
    #[inline]
    pub fn unsigned(self) -> Result<u64> {
        self.deserializer.value_pending = false;
        self.deserializer.parse_u64_value()
    }

    /// Decodes this member as a signed 64-bit integer.
    ///
    /// # Errors
    ///
    /// Returns an error when the value is not a signed JSON integer.
    #[inline]
    pub fn signed(self) -> Result<i64> {
        self.deserializer.value_pending = false;
        self.deserializer.parse_i64_value()
    }

    /// Deserializes this member into a Serde type.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON or a type mismatch.
    #[inline]
    pub fn deserialize<T: Deserialize<'de>>(self) -> Result<T> {
        self.deserializer.value_pending = false;
        T::deserialize(&mut *self.deserializer)
    }

    /// Decodes this member as a [`Decimal`](crate::Decimal), exactly: from a
    /// JSON number, with the digits and scale as written (never through an
    /// `f64`), or from a string in plain notation (`"19.90"`).
    ///
    /// # Errors
    ///
    /// Returns an error when the value is neither, or does not fit a `Decimal`
    /// (38 digits, scale 0..=38).
    #[inline]
    pub fn decimal(self) -> Result<crate::Decimal> {
        self.deserialize()
    }

    /// Visits this member as a nested object.
    ///
    /// Unvisited nested fields are validated and skipped.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON or when the value is not an object.
    #[inline]
    pub fn object<T>(self, visitor: impl FnOnce(&mut Object<'_, 'de>) -> Result<T>) -> Result<T> {
        self.deserializer.value_pending = false;
        visit_object(self.deserializer, visitor)
    }

    /// Reads JSON `null` as `None` and otherwise applies `read`.
    ///
    /// Used by generated `JsonObject` codecs so a present null is distinct
    /// from an absent field.
    ///
    /// # Errors
    ///
    /// Returns an error for malformed JSON or when `read` fails.
    #[inline]
    pub fn optional<T>(self, read: impl FnOnce(Self) -> Result<T>) -> Result<Option<T>> {
        if self.deserializer.peek() == Some(b'n') {
            self.deserializer.value_pending = false;
            self.deserializer.parse_literal(b"null")?;
            Ok(None)
        } else {
            read(self).map(Some)
        }
    }
}

#[inline]
fn visit_object<'de, T>(
    deserializer: &mut Deserializer<'de>,
    visitor: impl FnOnce(&mut Object<'_, 'de>) -> Result<T>,
) -> Result<T> {
    deserializer.expect_open(b'{', "expected an object")?;
    deserializer.enter()?;
    let mut object = Object {
        deserializer,
        first: true,
        finished: false,
        members: 0,
    };
    let value = match visitor(&mut object) {
        Ok(value) => value,
        Err(error) => return Err(object.locate(error)),
    };
    object.finish()?;
    Ok(value)
}

impl<'de> Deserializer<'de> {
    #[must_use]
    pub const fn from_slice(input: &'de [u8]) -> Self {
        Self::from_slice_with(input, Limits::DEFAULT)
    }

    #[must_use]
    pub const fn from_slice_with(input: &'de [u8], limits: Limits) -> Self {
        Self {
            input,
            source: None,
            index: 0,
            depth: 0,
            limits,
            value_pending: false,
            open_limits: limits_are_open(limits),
            scratch: None,
        }
    }

    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(input: &'de str) -> Self {
        Self::from_str_with(input, Limits::DEFAULT)
    }

    #[must_use]
    pub fn from_str_with(input: &'de str, limits: Limits) -> Self {
        Self {
            input: input.as_bytes(),
            source: Some(input),
            index: 0,
            depth: 0,
            limits,
            value_pending: false,
            open_limits: limits_are_open(limits),
            scratch: None,
        }
    }

    /// Verifies that the input contains no second value or trailing garbage.
    ///
    /// # Errors
    ///
    /// Returns an error when non-whitespace input remains.
    pub fn end(&mut self) -> Result<()> {
        self.skip_whitespace();
        if self.index == self.input.len() {
            Ok(())
        } else {
            Err(self.error("trailing characters"))
        }
    }

    /// Turns this deserializer into an iterator over whitespace-separated JSON
    /// values, like `serde_json`'s `Deserializer::into_iter`.
    ///
    /// Values that end in a delimiter (`{}`, `[]`, strings) may follow one
    /// another directly (`{}{}`); a number or literal must be followed by
    /// whitespace, the end of input, or one of `"{}[],:`. The iterator stops
    /// for good after the first error. See
    /// [`StreamDeserializer`](crate::StreamDeserializer).
    #[must_use]
    #[allow(clippy::should_implement_trait)]
    pub fn into_iter<T: Deserialize<'de>>(self) -> crate::stream::StreamDeserializer<'de, T> {
        crate::stream::StreamDeserializer::new(self)
    }

    // Helpers for the value streams (`stream.rs`, `read.rs`). They sit off the
    // hot paths, and the end-of-input check never builds an `Error`: locating
    // one counts lines from byte 0, which would make a stream loop O(n^2).

    /// Skips whitespace and reports whether the input is exhausted.
    #[inline]
    pub(crate) fn at_end(&mut self) -> bool {
        self.skip_whitespace();
        self.index == self.input.len()
    }

    /// Current position in the input.
    #[inline]
    pub(crate) const fn index(&self) -> usize {
        self.index
    }

    /// The byte at the current position, without skipping whitespace.
    #[inline]
    pub(crate) fn current_byte(&self) -> Option<u8> {
        self.byte()
    }

    /// Whether a value that started with `started_with` may end here: after a
    /// number or literal the next byte must be whitespace, the end of input or
    /// one of `"{}[],:` (`serde_json`'s `peek_end_of_value`). Containers and
    /// strings delimit themselves.
    #[inline]
    pub(crate) fn after_value_ok(&self, started_with: u8) -> bool {
        matches!(started_with, b'{' | b'[' | b'"')
            || matches!(
                self.byte(),
                None | Some(
                    b' ' | b'\n' | b'\r' | b'\t' | b'"' | b'{' | b'}' | b'[' | b']' | b',' | b':'
                )
            )
    }

    /// The error for a value that is followed by a byte it may not touch.
    #[cold]
    #[inline(never)]
    pub(crate) fn trailing_characters(&self) -> Error {
        self.error("trailing characters")
    }

    /// Deserializes the next value, locating any unlocated error like
    /// [`from_str_with`] does.
    #[inline]
    pub(crate) fn deserialize_next<T: Deserialize<'de>>(&mut self) -> Result<T> {
        T::deserialize(&mut *self).map_err(|error| self.locate(error))
    }

    /// Applies `Limits::max_input` to the whole input, like [`from_str_with`].
    #[inline]
    pub(crate) fn check_input_limit(&self) -> Result<()> {
        self.ensure_input_limit()
    }

    /// A syntax error at the current position, or an `Eof` error when the
    /// parser has run out of input there: input that ends early is `Eof`,
    /// whatever the parser was expecting.
    fn error(&self, message: impl Into<Cow<'static, str>>) -> Error {
        if self.index >= self.input.len() {
            self.eof(message)
        } else {
            Error::syntax(message, self.input, self.index)
        }
    }

    /// A syntax error at the current position even when that is the end of the
    /// input: the offending byte was consumed already (a bad escape, a lone
    /// surrogate) and no continuation can make the document valid.
    fn malformed(&self, message: impl Into<Cow<'static, str>>) -> Error {
        Error::syntax(message, self.input, self.index)
    }
    /// An unknown escape, located at the character after the backslash (the
    /// one just consumed), like `serde_json` and the `Document` parser.
    #[cold]
    #[inline(never)]
    fn invalid_escape(&self) -> Error {
        Error::syntax("invalid string escape", self.input, self.index - 1)
    }
    fn eof(&self, message: impl Into<Cow<'static, str>>) -> Error {
        Error::eof(message, self.input, self.index)
    }

    /// An `Eof` error located at the end of the input, for a token that was
    /// cut short and whose error would otherwise point into its middle.
    #[cold]
    #[inline(never)]
    fn eof_at_end(&self, message: &'static str) -> Error {
        Error::eof(message, self.input, self.input.len())
    }

    /// `Eof` when the input ends inside `token` (the rest of the input is a
    /// proper prefix of it), otherwise a syntax error at the current position.
    #[cold]
    #[inline(never)]
    fn token_error(&self, token: &[u8], message: &'static str) -> Error {
        let rest = self.input.get(self.index..).unwrap_or_default();
        if crate::error::cut_short(rest, token) {
            self.eof_at_end(message)
        } else {
            self.error(message)
        }
    }

    /// A high surrogate escape that no `\u` follows.
    #[cold]
    #[inline(never)]
    fn lone_high_surrogate(&self) -> Error {
        self.token_error(b"\\u", "high surrogate without low surrogate")
    }

    fn limit_err(&self, message: impl Into<Cow<'static, str>>) -> Error {
        Error::limit_at(message, self.input, self.index)
    }

    fn data_err(&self, message: impl Into<Cow<'static, str>>) -> Error {
        Error::data_at(message, self.input, self.index)
    }

    /// Data error positioned after the value consumed so far, like `serde_json`.
    #[cold]
    #[inline(never)]
    fn out_of_range(&self, message: &'static str) -> Error {
        Error::data_after(message, self.input, self.index)
    }

    /// The next JSON value is not of the requested type.
    ///
    /// A value that starts like some other well-formed JSON value (`{`, `[`,
    /// `"`, a number, `true`, `false` or `null`) is a Data error located at its
    /// start. Scalars are checked in full first, so malformed input stays
    /// Syntax and input that ends early stays Eof. The cursor is left on the
    /// error, so call this only after a failed match on the value's first byte.
    #[cold]
    #[inline(never)]
    fn type_mismatch(&mut self, message: &'static str) -> Error {
        let start = self.index;
        match self.input.get(start) {
            None => self.eof("unexpected end of input"),
            Some(b'{' | b'[') => self.data_err(message),
            Some(b'"' | b'-' | b'0'..=b'9' | b't' | b'f' | b'n') => match self.skip_value_at() {
                Ok(()) => {
                    self.index = start;
                    self.data_err(message)
                }
                Err(error) => error,
            },
            Some(_) => self.error("expected a JSON value"),
        }
    }

    /// Restarts at `start` and decides whether a number that does not fit the
    /// requested integer or float type is malformed (Syntax) or well-formed but
    /// out of range (Data, located after the number).
    #[cold]
    #[inline(never)]
    fn number_out_of_range(&mut self, start: usize, message: &'static str) -> Error {
        self.index = start;
        match self.skip_number() {
            Ok(()) => self.out_of_range(message),
            Err(error) => error,
        }
    }

    /// Locates an error that has no position, such as one raised by a visitor
    /// through `serde::de::Error::custom`, after the input consumed so far.
    #[cold]
    #[inline(never)]
    fn locate(&self, error: Error) -> Error {
        error.fix_position(self.input, self.index)
    }

    /// Like [`Self::locate`], at an explicit position. An error raised for an
    /// object key (a duplicate or unknown field) is put just before the key's
    /// colon, which is where `serde_json` reports it.
    #[cold]
    #[inline(never)]
    fn locate_at(&self, error: Error, index: usize) -> Error {
        error.fix_position(self.input, index)
    }

    /// Locates an unlocated error that escaped a map visitor after a value. The
    /// position is the end of that value plus any whitespace and a closing `}`,
    /// but never a `,`, as in `serde_json`'s `end_map`. The container's own
    /// look-ahead for the separator must not move the reported position.
    #[cold]
    #[inline(never)]
    fn locate_map_end(&self, error: Error, from: usize) -> Error {
        let mut index = from;
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = self.input.get(index) {
            index += 1;
        }
        if self.input.get(index) == Some(&b'}') {
            index += 1;
        }
        error.fix_position(self.input, index)
    }

    #[inline]
    fn located<T>(&self, result: Result<T>) -> Result<T> {
        result.map_err(|error| self.locate(error))
    }

    #[inline]
    fn ensure_input_limit(&self) -> Result<()> {
        if self.open_limits || self.input.len() <= self.limits.max_input {
            Ok(())
        } else {
            Err(self.limit_err("input exceeds configured limit"))
        }
    }

    #[inline]
    fn check_collection(&self, count: usize) -> Result<()> {
        if self.open_limits || count <= self.limits.max_collection {
            Ok(())
        } else {
            Err(self.limit_err("collection exceeds configured limit"))
        }
    }

    /// `max_string` counts source payload bytes between the quotes, before
    /// escape decoding. Materialize, skip, and raw capture all use this unit.
    #[inline]
    fn check_string_len(&self, len: usize) -> Result<()> {
        if self.open_limits || len <= self.limits.max_string {
            Ok(())
        } else {
            Err(self.limit_err("string exceeds configured limit"))
        }
    }

    #[inline]
    fn check_number_len(&self, len: usize) -> Result<()> {
        if self.open_limits || len <= self.limits.max_number {
            Ok(())
        } else {
            Err(self.limit_err("number exceeds configured limit"))
        }
    }

    #[inline]
    fn utf8_source(&mut self) -> Result<&'de str> {
        if let Some(source) = self.source {
            return Ok(source);
        }
        let source = match crate::utf8::from_utf8(self.input) {
            Ok(source) => source,
            // The input ends inside a multi-byte character. Nothing the
            // parser can finish (a string needs its closing quote, a number
            // or literal is ASCII) reaches that tail, so the text before it
            // is enough, and a value that does reach it ends early (`Eof`).
            Err(err) if err.error_len().is_none() => {
                crate::utf8::from_utf8(&self.input[..err.valid_up_to()])
                    .map_err(|_| self.malformed("input is not valid UTF-8"))?
            }
            Err(_) => return Err(self.malformed("input is not valid UTF-8")),
        };
        self.source = Some(source);
        Ok(source)
    }

    #[inline]
    fn byte(&self) -> Option<u8> {
        let index = self.index;
        if index < self.input.len() {
            Some(self.input[index])
        } else {
            None
        }
    }

    #[inline]
    fn peek(&mut self) -> Option<u8> {
        self.skip_whitespace();
        self.byte()
    }

    #[inline]
    fn skip_whitespace(&mut self) {
        let bytes = self.input;
        let mut index = self.index;
        while index < bytes.len() {
            match bytes[index] {
                b' ' | b'\n' | b'\r' | b'\t' => index += 1,
                _ => break,
            }
        }
        self.index = index;
    }

    #[inline]
    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.byte() == Some(expected) {
            self.index += 1;
            Ok(())
        } else {
            Err(self.expect_byte_error(expected))
        }
    }

    #[cold]
    #[inline(never)]
    fn expect_byte_error(&self, expected: u8) -> Error {
        match expected {
            b',' => self.error("expected `,`"),
            b':' => self.error("expected `:`"),
            b'{' => self.error("expected `{`"),
            b'}' => self.error("expected `}`"),
            _ => self.error(crate::error::concat(&[
                "expected `",
                char::from(expected).encode_utf8(&mut [0; 4]),
                "`",
            ])),
        }
    }

    #[cold]
    #[inline(never)]
    fn trailing_comma(&self, message: &'static str) -> Error {
        self.error(message)
    }

    /// Steps over the `,` before the next element or member of a container
    /// that is already open, and returns `false` at its `closing` byte.
    ///
    /// The container's opening already checked the input limit, so it is not
    /// checked again for every element: this runs once per element of every
    /// array and object, where the redundant checks and the second and third
    /// whitespace skips of the general helpers were measurable.
    #[inline]
    fn next_member(&mut self, first: bool, closing: u8, trailing: &'static str) -> Result<bool> {
        self.skip_whitespace();
        match self.byte() {
            Some(byte) if byte == closing => Ok(false),
            Some(b',') if !first => {
                self.index += 1;
                self.skip_whitespace();
                if self.byte() == Some(closing) {
                    Err(self.trailing_comma(trailing))
                } else {
                    Ok(true)
                }
            }
            _ if !first => Err(self.expect_byte_error(b',')),
            _ => Ok(true),
        }
    }

    /// The `:` after an object key, inside an object that is already open.
    #[inline]
    fn expect_colon(&mut self) -> Result<()> {
        self.skip_whitespace();
        if self.byte() == Some(b':') {
            self.index += 1;
            Ok(())
        } else {
            Err(self.expect_byte_error(b':'))
        }
    }

    /// Opens the `[` or `{` of a value requested by type, so a value of another
    /// JSON type is a Data error rather than a syntax error.
    #[inline]
    fn expect_open(&mut self, expected: u8, message: &'static str) -> Result<()> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.byte() == Some(expected) {
            self.index += 1;
            Ok(())
        } else {
            Err(self.type_mismatch(message))
        }
    }

    /// Steps over the `closing` byte of a container whose visitor is done. A
    /// failure only says what was wrong: the error is built by
    /// [`Self::end_error`] and only when nothing else failed first (a visitor
    /// error wins), so a container whose visitor failed allocates no second
    /// error to throw away.
    #[inline]
    fn end_container(&mut self, closing: u8) -> core::result::Result<(), EndError> {
        self.skip_whitespace();
        match self.input.get(self.index) {
            Some(byte) if *byte == closing => {
                self.index += 1;
                Ok(())
            }
            Some(b',') => {
                self.index += 1;
                self.skip_whitespace();
                if self.input.get(self.index) == Some(&closing) {
                    Err(EndError::TrailingComma)
                } else {
                    Err(EndError::Trailing)
                }
            }
            Some(_) => Err(EndError::Trailing),
            None => Err(EndError::Eof),
        }
    }

    #[cold]
    #[inline(never)]
    fn end_error(&self, end: EndError, object: bool) -> Error {
        let (trailing_comma, unexpected_end) = if object {
            ("trailing comma in object", "unexpected end of object")
        } else {
            ("trailing comma in array", "unexpected end of array")
        };
        match end {
            EndError::TrailingComma => self.error(trailing_comma),
            EndError::Trailing => self.error("trailing characters"),
            EndError::Eof => self.eof(unexpected_end),
        }
    }

    #[inline]
    fn parse_literal(&mut self, literal: &[u8]) -> Result<()> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        self.eat_literal(literal)
    }

    #[inline]
    fn eat_literal(&mut self, literal: &[u8]) -> Result<()> {
        let end = self.index.saturating_add(literal.len());
        if self.input.get(self.index..end) == Some(literal) {
            self.index = end;
            Ok(())
        } else {
            Err(self.token_error(literal, "expected JSON literal"))
        }
    }

    #[inline]
    fn parse_bool(&mut self) -> Result<bool> {
        self.ensure_input_limit()?;
        match self.peek() {
            Some(b't') => {
                self.eat_literal(b"true")?;
                Ok(true)
            }
            Some(b'f') => {
                self.eat_literal(b"false")?;
                Ok(false)
            }
            _ => Err(self.type_mismatch("expected a boolean")),
        }
    }

    /// Consumes `null` for a unit value.
    #[inline]
    fn parse_null(&mut self) -> Result<()> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.input.get(self.index..self.index.saturating_add(4)) == Some(b"null") {
            self.index += 4;
            Ok(())
        } else {
            Err(self.type_mismatch("expected null"))
        }
    }

    #[inline]
    fn enter(&mut self) -> Result<()> {
        if self.depth >= self.limits.max_depth {
            return Err(self.limit_err("recursion limit exceeded"));
        }
        self.depth += 1;
        Ok(())
    }

    #[inline]
    fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    #[inline]
    fn borrowed_span(&self, start: usize, end: usize) -> Result<&'de str> {
        if let Some(source) = self.source {
            Ok(&source[start..end])
        } else {
            crate::utf8::from_utf8(&self.input[start..end]).map_err(|_| self.invalid_utf8())
        }
    }

    #[cold]
    #[inline(never)]
    fn invalid_utf8(&self) -> Error {
        self.malformed("input is not valid UTF-8")
    }

    /// Parses an object key, which must be a string.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn parse_string(&mut self) -> Result<Cow<'de, str>> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.byte() != Some(b'"') {
            return Err(self.expected_string());
        }
        self.parse_string_at()
    }

    /// Parses a string value, where another JSON type is a Data error.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn parse_string_value(&mut self) -> Result<Cow<'de, str>> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.byte() != Some(b'"') {
            return Err(self.type_mismatch("expected a string"));
        }
        self.parse_string_at()
    }

    // The string readers are forced inline so each caller still gets one
    // straight-line string path, as before the key and value variants were split;
    // with plain `#[inline]` the cursor decoder lost about 4%.
    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn parse_string_at(&mut self) -> Result<Cow<'de, str>> {
        self.index += 1;
        let start = self.index;

        let Some(relative) = find_string_hot(&self.input[self.index..]) else {
            return Err(self.unterminated_string());
        };
        let special = self.index + relative;
        match self.input[special] {
            b'"' => {
                self.check_string_len(special - start)?;
                self.index = special + 1;
                Ok(Cow::Borrowed(self.borrowed_span(start, special)?))
            }
            b'\\' => {
                self.index = special;
                self.parse_escaped_string(start)
            }
            _ => {
                self.index = special;
                Err(self.control_in_string())
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn expected_string(&self) -> Error {
        self.error("expected a string")
    }

    #[cold]
    #[inline(never)]
    fn unterminated_string(&self) -> Error {
        self.eof_at_end("unterminated string")
    }

    #[cold]
    #[inline(never)]
    fn control_in_string(&self) -> Error {
        self.error("control character in string")
    }

    /// Hands a string value to `visitor`, where another JSON type is a Data
    /// error.
    #[inline]
    fn visit_json_string<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        if self.byte() != Some(b'"') {
            return Err(self.type_mismatch("expected a string"));
        }
        let result = self.visit_string_at(visitor);
        self.located(result)
    }

    #[allow(clippy::inline_always)]
    #[inline(always)]
    fn visit_string_at<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        self.index += 1;
        let start = self.index;
        let Some(relative) = find_string_hot(&self.input[self.index..]) else {
            return Err(self.unterminated_string());
        };
        let special = self.index + relative;
        match self.input[special] {
            b'"' => {
                self.check_string_len(special - start)?;
                self.index = special + 1;
                visitor.visit_borrowed_str(self.borrowed_span(start, special)?)
            }
            b'\\' => {
                self.index = special;
                match self.parse_escaped_string(start)? {
                    Cow::Borrowed(value) => visitor.visit_borrowed_str(value),
                    Cow::Owned(value) => visitor.visit_string(value),
                }
            }
            _ => {
                self.index = special;
                Err(self.control_in_string())
            }
        }
    }

    fn parse_escaped_string(&mut self, start: usize) -> Result<Cow<'de, str>> {
        let source = self.utf8_source()?;
        if !self.open_limits {
            self.check_escaped_string_len(start)?;
        }
        let Some(mut output) = self.scratch.take() else {
            // The first escaped string of this deserializer (the only one in
            // many one-shot parses): decode straight into the result. A
            // scratch buffer here would cost an allocation, a copy and a free
            // for nothing; it is used from the second escaped string on.
            self.scratch = Some(String::new());
            let mut output = String::with_capacity(self.index - start + 24);
            output.push_str(&source[start..self.index]);
            self.decode_escapes(source, &mut output)?;
            return Ok(Cow::Owned(output));
        };
        // Decode into the reused scratch buffer and copy the result out once,
        // as `serde_json` does. Sizing a fresh `String` up front instead needs
        // a second scan to the closing quote, which cost more than the copy
        // (about 10% on escape-heavy strings).
        output.clear();
        output.push_str(&source[start..self.index]);
        let result = self.decode_escapes(source, &mut output);
        let value = result.map(|()| Cow::Owned(String::from(output.as_str())));
        self.scratch = Some(output);
        value
    }

    /// `max_string` is the source payload between quotes. Checking it before
    /// decoding keeps materialize, skip, and raw on the same unit and rejects
    /// oversize tokens before they become a `String`. A quote preceded by an
    /// odd backslash run is escaped; runs before distinct candidates are
    /// disjoint, keeping the scan linear.
    #[cold]
    #[inline(never)]
    fn check_escaped_string_len(&self, start: usize) -> Result<()> {
        let estimated = escaped_payload_len(&self.input[self.index..]);
        self.check_string_len((self.index - start).saturating_add(estimated))
    }

    /// Decodes from the first `\` (at `self.index`) through the closing quote.
    fn decode_escapes(&mut self, source: &'de str, output: &mut String) -> Result<()> {
        loop {
            let Some(relative) = find_string_special(&self.input[self.index..]) else {
                return Err(self.unterminated_string());
            };
            if relative > 0 {
                let segment_end = self.index + relative;
                output.push_str(&source[self.index..segment_end]);
                self.index = segment_end;
            }
            match self.input[self.index] {
                b'"' => {
                    self.index += 1;
                    return Ok(());
                }
                b'\\' => {
                    self.index += 1;
                    let escaped = self
                        .input
                        .get(self.index)
                        .copied()
                        .ok_or_else(|| self.error("unterminated escape"))?;
                    self.index += 1;
                    match escaped {
                        b'"' => output.push('"'),
                        b'\\' => output.push('\\'),
                        b'/' => output.push('/'),
                        b'b' => output.push('\u{0008}'),
                        b'f' => output.push('\u{000c}'),
                        b'n' => output.push('\n'),
                        b'r' => output.push('\r'),
                        b't' => output.push('\t'),
                        b'u' => {
                            let code = self.parse_hex_quad()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.input.get(self.index..self.index + 2) != Some(b"\\u") {
                                    return Err(self.lone_high_surrogate());
                                }
                                self.index += 2;
                                let low = self.parse_hex_quad()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.malformed("invalid low surrogate"));
                                }
                                let scalar = 0x1_0000
                                    + ((u32::from(code) - 0xD800) << 10)
                                    + (u32::from(low) - 0xDC00);
                                output.push(
                                    char::from_u32(scalar)
                                        .ok_or_else(|| self.malformed("invalid Unicode scalar"))?,
                                );
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(self.malformed("unexpected low surrogate"));
                            } else {
                                output.push(
                                    char::from_u32(u32::from(code))
                                        .ok_or_else(|| self.malformed("invalid Unicode scalar"))?,
                                );
                            }
                        }
                        _ => return Err(self.invalid_escape()),
                    }
                }
                _ => return Err(self.error("control character in string")),
            }
        }
    }

    #[inline]
    fn skip_string_at(&mut self) -> Result<()> {
        if self.byte() != Some(b'"') {
            return Err(self.expected_string());
        }
        self.index += 1;
        let start = self.index;

        loop {
            let Some(relative) = find_string_hot(&self.input[self.index..]) else {
                return Err(self.unterminated_string());
            };
            let special = self.index + relative;
            match self.input[special] {
                b'"' => {
                    self.check_string_len(special.saturating_sub(start))?;
                    if self.source.is_none() {
                        crate::utf8::from_utf8(&self.input[start..special])
                            .map_err(|_| self.invalid_utf8())?;
                    }
                    self.index = special + 1;
                    return Ok(());
                }
                b'\\' => {
                    self.index = special + 1;
                    let escaped = self
                        .input
                        .get(self.index)
                        .copied()
                        .ok_or_else(|| self.error("unterminated escape"))?;
                    self.index += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't' => {}
                        b'u' => {
                            let code = self.parse_hex_quad()?;
                            if (0xD800..=0xDBFF).contains(&code) {
                                if self.input.get(self.index..self.index + 2) != Some(b"\\u") {
                                    return Err(self.lone_high_surrogate());
                                }
                                self.index += 2;
                                let low = self.parse_hex_quad()?;
                                if !(0xDC00..=0xDFFF).contains(&low) {
                                    return Err(self.malformed("invalid low surrogate"));
                                }
                            } else if (0xDC00..=0xDFFF).contains(&code) {
                                return Err(self.malformed("unexpected low surrogate"));
                            }
                        }
                        _ => return Err(self.invalid_escape()),
                    }
                }
                _ => {
                    self.index = special;
                    return Err(self.error("control character in string"));
                }
            }
        }
    }

    #[inline]
    fn skip_value(&mut self) -> Result<()> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        self.skip_value_at()
    }

    #[inline(never)]
    fn skip_value_at(&mut self) -> Result<()> {
        match self.input.get(self.index).copied() {
            Some(b'n') => self.skip_literal_at(b"null"),
            Some(b't') => self.skip_literal_at(b"true"),
            Some(b'f') => self.skip_literal_at(b"false"),
            Some(b'"') => self.skip_string_at(),
            Some(b'-' | b'0'..=b'9') => self.skip_number(),
            Some(b'[') => self.skip_array_at(),
            Some(b'{') => self.skip_object_at(),
            Some(_) => Err(self.error("expected a JSON value")),
            None => Err(self.eof("unexpected end of input")),
        }
    }

    #[inline]
    fn skip_literal_at(&mut self, literal: &[u8]) -> Result<()> {
        let end = self.index.saturating_add(literal.len());
        if self.input.get(self.index..end) == Some(literal) {
            self.index = end;
            Ok(())
        } else {
            Err(self.token_error(literal, "expected JSON literal"))
        }
    }

    #[inline(never)]
    fn skip_array_at(&mut self) -> Result<()> {
        debug_assert_eq!(self.input.get(self.index), Some(&b'['));
        self.index += 1;
        self.enter()?;
        let result = (|| {
            self.skip_whitespace();
            if self.input.get(self.index) == Some(&b']') {
                self.index += 1;
                return Ok(());
            }
            let mut count = 0;
            loop {
                count += 1;
                self.check_collection(count)?;
                self.skip_value_at()?;
                self.skip_whitespace();
                match self.input.get(self.index) {
                    Some(b',') => {
                        self.index += 1;
                        self.skip_whitespace();
                    }
                    Some(b']') => {
                        self.index += 1;
                        return Ok(());
                    }
                    _ => return Err(self.error("expected `,` or `]`")),
                }
            }
        })();
        self.leave();
        result
    }

    #[inline(never)]
    fn skip_object_at(&mut self) -> Result<()> {
        debug_assert_eq!(self.input.get(self.index), Some(&b'{'));
        self.index += 1;
        self.enter()?;
        let result = (|| {
            self.skip_whitespace();
            if self.input.get(self.index) == Some(&b'}') {
                self.index += 1;
                return Ok(());
            }
            let mut count = 0;
            loop {
                count += 1;
                self.check_collection(count)?;
                self.skip_string_at()?;
                self.skip_whitespace();
                if self.input.get(self.index) != Some(&b':') {
                    return Err(self.error("expected `:`"));
                }
                self.index += 1;
                self.skip_whitespace();
                self.skip_value_at()?;
                self.skip_whitespace();
                match self.input.get(self.index) {
                    Some(b',') => {
                        self.index += 1;
                        self.skip_whitespace();
                    }
                    Some(b'}') => {
                        self.index += 1;
                        return Ok(());
                    }
                    _ => return Err(self.error("expected `,` or `}`")),
                }
            }
        })();
        self.leave();
        result
    }

    #[inline]
    fn capture_raw(&mut self) -> Result<&'de str> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        let start = self.index;
        let remaining_depth = self.limits.max_depth.saturating_sub(self.depth);
        // Compact recognizers only see remaining depth. When the caller set a
        // finite string, number, or collection budget, use the general parser
        // so `[1,2]` and `[1, 2]` are rejected the same way.
        if compact_raw_allowed(&self.limits) {
            if let Some(end) = compact_number_array_end(self.input, start, remaining_depth)
                .or_else(|| compact_flat_object_array_end(self.input, start, remaining_depth))
            {
                self.index = end;
            } else {
                self.skip_value_at()?;
            }
        } else {
            self.skip_value_at()?;
        }
        self.borrowed_span(start, self.index)
    }

    #[inline]
    fn skip_number(&mut self) -> Result<()> {
        let bytes = self.input;
        let mut index = self.index;

        if bytes.get(index) == Some(&b'-') {
            index += 1;
        }

        match bytes.get(index).copied() {
            Some(b'0') => {
                index += 1;
                if bytes.get(index).is_some_and(u8::is_ascii_digit) {
                    self.index = index;
                    return Err(self.error("leading zero in number"));
                }
            }
            Some(b'1'..=b'9') => {
                index += 1;
                while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                    index += 1;
                }
            }
            _ => {
                self.index = index;
                return Err(self.error("invalid number"));
            }
        }

        if bytes.get(index) == Some(&b'.') {
            index += 1;
            let fraction_start = index;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            if index == fraction_start {
                self.index = index;
                return Err(self.error("fraction has no digits"));
            }
        }

        if matches!(bytes.get(index), Some(b'e' | b'E')) {
            index += 1;
            if matches!(bytes.get(index), Some(b'+' | b'-')) {
                index += 1;
            }
            let exponent_start = index;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            if index == exponent_start {
                self.index = index;
                return Err(self.error("exponent has no digits"));
            }
        }

        self.check_number_len(index.saturating_sub(self.index))?;
        self.index = index;
        Ok(())
    }

    /// Fewer than four bytes follow `\u`: `Eof` if they are all hex digits (the
    /// escape may simply be cut short), otherwise a syntax error.
    #[cold]
    #[inline(never)]
    fn incomplete_unicode_escape(&self) -> Error {
        let rest = self.input.get(self.index..).unwrap_or_default();
        if rest.iter().all(u8::is_ascii_hexdigit) {
            self.eof_at_end("incomplete Unicode escape")
        } else {
            self.error("incomplete Unicode escape")
        }
    }

    fn parse_hex_quad(&mut self) -> Result<u16> {
        let end = self.index.saturating_add(4);
        let digits = self
            .input
            .get(self.index..end)
            .ok_or_else(|| self.incomplete_unicode_escape())?;
        let mut value = 0_u16;
        for &digit in digits {
            value = value
                .checked_mul(16)
                .and_then(|value| value.checked_add(u16::from(hex_value(digit)?)))
                .ok_or_else(|| self.error("invalid Unicode escape"))?;
        }
        self.index = end;
        Ok(value)
    }

    #[inline]
    fn parse_number(&mut self) -> Result<ParsedNumber<'de>> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        let start = self.index;
        let negative = self.input.get(self.index) == Some(&b'-');
        if negative {
            self.index += 1;
        }

        let mut magnitude = Some(0_u64);
        match self.input.get(self.index).copied() {
            Some(b'0') => {
                self.index += 1;
                if self.input.get(self.index).is_some_and(u8::is_ascii_digit) {
                    return Err(self.error("leading zero in number"));
                }
            }
            Some(first @ b'1'..=b'9') => {
                self.index += 1;
                // The run of digits is found first, a word at a time, then read
                // only when it can fit a `u64` (20 digits at most): a wide
                // integer is skipped rather than checked at each digit.
                let rest = self.input.get(self.index..).unwrap_or_default();
                let run = crate::swar::digit_run(rest);
                magnitude = if run < 20 {
                    rest[..run]
                        .iter()
                        .try_fold(u64::from(first - b'0'), |value, &digit| {
                            value.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
                        })
                } else {
                    None
                };
                self.index += run;
            }
            _ if !negative => return Err(self.type_mismatch("expected a number")),
            _ => return Err(self.error("invalid number")),
        }

        // A float token is scanned once, by the number converter. Anything it
        // declines (a malformed or non-finite token) takes the scan below, so
        // error texts and positions do not change.
        #[cfg(not(feature = "arbitrary_precision"))]
        if matches!(self.input.get(self.index), Some(b'.' | b'e' | b'E')) {
            if let Some((value, consumed)) = crate::float::parse_f64_outlined(&self.input[start..])
                .filter(|&(value, _)| value.is_finite())
            {
                self.index = start + consumed;
                self.check_number_len(consumed)?;
                return Ok(ParsedNumber {
                    raw: self.number_text(start)?,
                    float: true,
                    negative,
                    magnitude,
                    value: Some(value),
                });
            }
        }
        let mut float = false;
        if self.input.get(self.index) == Some(&b'.') {
            float = true;
            self.index += 1;
            let fraction_start = self.index;
            while self.input.get(self.index).is_some_and(u8::is_ascii_digit) {
                self.index += 1;
            }
            if self.index == fraction_start {
                return Err(self.error("fraction has no digits"));
            }
        }

        if matches!(self.input.get(self.index), Some(b'e' | b'E')) {
            float = true;
            self.index += 1;
            if matches!(self.input.get(self.index), Some(b'+' | b'-')) {
                self.index += 1;
            }
            let exponent_start = self.index;
            while self.input.get(self.index).is_some_and(u8::is_ascii_digit) {
                self.index += 1;
            }
            if self.index == exponent_start {
                return Err(self.error("exponent has no digits"));
            }
        }

        self.check_number_len(self.index.saturating_sub(start))?;
        Ok(ParsedNumber {
            raw: self.number_text(start)?,
            float,
            negative,
            magnitude,
            #[cfg(not(feature = "arbitrary_precision"))]
            value: None,
        })
    }

    /// The string branch of `deserialize_any`, out of line (a tail call): the
    /// string reader's state is then not part of the frame of
    /// `deserialize_any`, which a `Value` parse takes once per nesting level.
    #[inline(never)]
    fn visit_any_string<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        self.visit_json_string(visitor)
    }

    /// Reads and visits the number tokens [`Self::plain_number`] leaves, out
    /// of line for the same reason as [`Self::visit_any_string`].
    #[inline(never)]
    fn visit_parsed_number<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        let number = self.parse_number()?;
        self.located(number.visit_any(visitor))
    }

    /// A number token at the cursor that needs no text and no error: an
    /// integer of 1 to 18 digits (read with no checks per digit) or a float
    /// whose integer part is that short, and the cursor moved past it.
    /// Anything else (a leading zero, `-0`, 19 or more integer digits, a token
    /// over `max_number`, an input over `max_input`, a token the converter
    /// declines, a float with `arbitrary_precision`) is left for
    /// [`Self::parse_number`], which keeps every error text and position.
    #[inline]
    fn plain_number(&mut self) -> Option<PlainNumber> {
        let input = self.input;
        let start = self.index;
        let mut index = start;
        let negative = *input.get(index)? == b'-';
        index += usize::from(negative);
        let first = *input.get(index)?;
        let begin = index;
        let mut value = u64::from(first.wrapping_sub(b'0'));
        if value > 9 {
            return None;
        }
        index += 1;
        // At most 19 digits are looked at: a longer integer is not this
        // token's to read, so it is not walked to its end only to be handed on.
        let limit = input.len().min(begin + 19);
        while index < limit {
            let digit = input[index].wrapping_sub(b'0');
            if digit > 9 {
                break;
            }
            value = value.wrapping_mul(10).wrapping_add(u64::from(digit));
            index += 1;
        }
        let digits = index - begin;
        if digits > 18 || (first == b'0' && digits > 1) {
            return None;
        }
        if matches!(input.get(index), Some(b'.' | b'e' | b'E')) {
            #[cfg(feature = "arbitrary_precision")]
            return None;
            #[cfg(not(feature = "arbitrary_precision"))]
            {
                let (value, consumed) = crate::float::parse_f64_outlined(&input[start..])
                    .filter(|&(value, _)| value.is_finite())?;
                if !(self.open_limits
                    || (input.len() <= self.limits.max_input && consumed <= self.limits.max_number))
                {
                    return None;
                }
                self.index = start + consumed;
                return Some(PlainNumber::Float(value));
            }
        }
        if (negative && value == 0)
            || !(self.open_limits
                || (input.len() <= self.limits.max_input
                    && index - start <= self.limits.max_number))
        {
            return None;
        }
        self.index = index;
        Some(if negative {
            PlainNumber::Signed(-i64::try_from(value).ok()?)
        } else {
            PlainNumber::Unsigned(value)
        })
    }

    /// Reads a number token of the common shape (at most 19 digits and no
    /// exponent, within the limits) in one word-at-a-time pass and returns it
    /// packed (`Plain::pack`), or `0` and no change at all for anything else:
    /// every other token, every malformed one and every limit error is left to
    /// [`scan_decimal_input`](Self::scan_decimal_input), so each error keeps
    /// its text and position. The number is in the result as bits, not text,
    /// which is what makes this cheaper than that function.
    #[inline(never)]
    fn scan_decimal_plain(&mut self) -> u128 {
        if !(self.open_limits || self.input.len() <= self.limits.max_input) {
            return 0;
        }
        let bytes = self.input;
        let mut start = self.index;
        while let Some(b' ' | b'\n' | b'\r' | b'\t') = bytes.get(start) {
            start += 1;
        }
        let Some(plain) = bytes.get(start..).and_then(crate::decimal::scan_plain) else {
            return 0;
        };
        if !(self.open_limits || plain.len <= self.limits.max_number) {
            return 0;
        }
        self.index = start + plain.len;
        plain.pack()
    }

    /// Reads the value a `Decimal` asks for: a number token (checked against
    /// the grammar and `max_number`, never converted to a float) or a string.
    /// Anything else, an object shaped like the number token included, is a
    /// type error. Not generic and never inlined: see
    /// [`Deserializer::deserialize_newtype_struct`].
    #[inline(never)]
    fn scan_decimal_input(&mut self) -> Result<DecimalInput<'de>> {
        self.ensure_input_limit()?;
        match self.peek() {
            Some(b'-' | b'0'..=b'9') => {
                let start = self.index;
                self.skip_number()?;
                self.number_text(start).map(DecimalInput::Token)
            }
            Some(b'"') => self.parse_string_at().map(DecimalInput::Text),
            _ => Err(self.type_mismatch("expected a decimal number")),
        }
    }

    /// The text of the number token that ends at the cursor. A cursor made
    /// from a string already holds valid UTF-8, so only `from_slice` checks.
    #[inline]
    fn number_text(&self, start: usize) -> Result<&'de str> {
        if let Some(source) = self.source {
            Ok(&source[start..self.index])
        } else {
            str::from_utf8(&self.input[start..self.index])
                .map_err(|_| self.error("number is not ASCII"))
        }
    }

    #[inline]
    fn parse_u64_value(&mut self) -> Result<u64> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        let start = self.index;
        let mut value = match self.input.get(start).copied() {
            Some(b'0') => 0,
            Some(first @ b'1'..=b'9') => u64::from(first - b'0'),
            _ => return Err(self.type_mismatch("expected an unsigned integer")),
        };
        self.index += 1;

        if value == 0 && self.input.get(self.index).is_some_and(u8::is_ascii_digit) {
            return Err(self.error("leading zero in number"));
        }

        while let Some(digit @ b'0'..=b'9') = self.input.get(self.index).copied() {
            value = value
                .checked_mul(10)
                .and_then(|value| value.checked_add(u64::from(digit - b'0')))
                .ok_or_else(|| self.number_out_of_range(start, "integer is out of range"))?;
            self.index += 1;
        }

        if matches!(self.input.get(self.index), Some(b'.' | b'e' | b'E')) {
            self.index = start;
            return Err(self.type_mismatch("expected an unsigned integer"));
        }
        self.check_number_len(self.index.saturating_sub(start))?;
        Ok(value)
    }

    #[inline]
    fn parse_i64_value(&mut self) -> Result<i64> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        let start = self.index;
        let negative = self.input.get(self.index) == Some(&b'-');
        if negative {
            self.index += 1;
        }
        let mut magnitude = match self.input.get(self.index).copied() {
            Some(b'0') => 0,
            Some(first @ b'1'..=b'9') => u64::from(first - b'0'),
            // Without a sign this is another JSON type; after one it is malformed.
            _ if !negative => return Err(self.type_mismatch("expected an integer")),
            _ => return Err(self.error("invalid number")),
        };
        self.index += 1;

        if magnitude == 0 && self.input.get(self.index).is_some_and(u8::is_ascii_digit) {
            return Err(self.error("leading zero in number"));
        }
        while let Some(digit @ b'0'..=b'9') = self.input.get(self.index).copied() {
            magnitude = magnitude
                .checked_mul(10)
                .and_then(|value| value.checked_add(u64::from(digit - b'0')))
                .ok_or_else(|| self.number_out_of_range(start, "integer is out of range"))?;
            self.index += 1;
        }
        if matches!(self.input.get(self.index), Some(b'.' | b'e' | b'E')) {
            self.index = start;
            return Err(self.type_mismatch("expected an integer"));
        }

        self.check_number_len(self.index.saturating_sub(start))?;
        if negative {
            if magnitude == (i64::MAX as u64) + 1 {
                Ok(i64::MIN)
            } else {
                i64::try_from(magnitude)
                    .map(|value| -value)
                    .map_err(|_| self.out_of_range("integer is out of range"))
            }
        } else {
            i64::try_from(magnitude).map_err(|_| self.out_of_range("integer is out of range"))
        }
    }

    #[inline]
    fn numeric_start(&mut self) -> Result<usize> {
        self.ensure_input_limit()?;
        self.skip_whitespace();
        let start = self.index;
        let unsigned_start = if self.input.get(start) == Some(&b'-') {
            start + 1
        } else {
            start
        };
        let first = self.input.get(unsigned_start).copied();
        if !first.is_some_and(|first| first.is_ascii_digit()) {
            // `start` is where the value begins, so this is Syntax for `-x`
            // and Data for a string, `true`, an array and so on.
            return Err(self.type_mismatch("expected a number"));
        }
        if first == Some(b'0')
            && self
                .input
                .get(unsigned_start + 1)
                .is_some_and(u8::is_ascii_digit)
        {
            return Err(self.error("leading zero in number"));
        }
        Ok(start)
    }

    #[inline]
    fn parse_f32_value(&mut self) -> Result<f32> {
        let start = self.numeric_start()?;
        let (value, consumed) = crate::float::parse_f32(&self.input[start..])
            .ok_or_else(|| self.number_out_of_range(start, "number is out of range"))?;
        self.index = start + consumed;
        self.check_number_len(consumed)?;
        if value.is_finite() {
            Ok(value)
        } else {
            Err(self.out_of_range("number is out of range"))
        }
    }

    #[inline]
    fn parse_f64_value(&mut self) -> Result<f64> {
        let start = self.numeric_start()?;
        let (value, consumed) = crate::float::parse_f64(&self.input[start..])
            .ok_or_else(|| self.number_out_of_range(start, "number is out of range"))?;
        self.index = start + consumed;
        self.check_number_len(consumed)?;
        if value.is_finite() {
            Ok(value)
        } else {
            Err(self.out_of_range("number is out of range"))
        }
    }
}

/// The source length of a string payload from its first `\` (the start of
/// `rest`) up to the closing quote, or to the end of the input when there is
/// none: the unit `max_string` is checked in before an escaped string is
/// decoded, by both `Value` and `Document`. A quote preceded by an odd
/// backslash run is escaped; runs before distinct candidates are disjoint,
/// keeping the scan linear.
#[cold]
#[inline(never)]
pub(crate) fn escaped_payload_len(rest: &[u8]) -> usize {
    let mut probe = 0;
    loop {
        let Some(found) = memchr::memchr(b'"', &rest[probe..]) else {
            return rest.len();
        };
        let pos = probe + found;
        let mut run = 0;
        while run < pos && rest[pos - 1 - run] == b'\\' {
            run += 1;
        }
        if run % 2 == 0 {
            return pos;
        }
        probe = pos + 1;
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// What [`Deserializer::scan_decimal_input`] read.
enum DecimalInput<'de> {
    /// The text of a number token.
    Token(&'de str),
    /// The decoded content of a string.
    Text(Cow<'de, str>),
}

/// What [`Deserializer::plain_number`] read.
enum PlainNumber {
    /// A non-negative integer below 10^18.
    Unsigned(u64),
    /// A negative integer above -10^18.
    Signed(i64),
    #[cfg(not(feature = "arbitrary_precision"))]
    Float(f64),
}

#[derive(Clone, Copy)]
struct ParsedNumber<'de> {
    raw: &'de str,
    float: bool,
    negative: bool,
    magnitude: Option<u64>,
    /// The finished value of a float token the fused scan converted.
    #[cfg(not(feature = "arbitrary_precision"))]
    value: Option<f64>,
}

impl<'de> ParsedNumber<'de> {
    fn visit_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        #[cfg(not(feature = "arbitrary_precision"))]
        if let Some(value) = self.value {
            return visitor.visit_f64(value);
        }
        if self.float || self.raw == "-0" {
            // With `arbitrary_precision`, a float and `-0` keep their text,
            // handed over borrowed in `serde_json`'s arbitrary-precision token
            // map.
            #[cfg(feature = "arbitrary_precision")]
            return visitor.visit_map(crate::number::NumberTokenMap::new(Cow::Borrowed(self.raw)));
            #[cfg(not(feature = "arbitrary_precision"))]
            {
                let value = crate::float::parse_f64_outlined(self.raw.as_bytes())
                    .filter(|&(_, consumed)| consumed == self.raw.len())
                    .map(|(value, _)| value)
                    .ok_or_else(|| Error::message("number is out of range"))?;
                if !value.is_finite() {
                    return Err(Error::message("number is out of range"));
                }
                return visitor.visit_f64(value);
            }
        }
        if self.negative {
            match self.checked_i64() {
                Some(value) => visitor.visit_i64(value),
                None => self.visit_wide(visitor),
            }
        } else {
            match self.magnitude {
                Some(value) => visitor.visit_u64(value),
                None => self.visit_wide(visitor),
            }
        }
    }

    /// An integer outside i64/u64 keeps its digits, in every build, handed
    /// over borrowed in `serde_json`'s arbitrary-precision token map. (It cannot
    /// go through `visit_u128`: serde's buffer for untagged, internally tagged
    /// and flattened data has no 128-bit variant, and the token map survives
    /// it.)
    #[cold]
    #[inline(never)]
    fn visit_wide<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_map(crate::number::NumberTokenMap::new(Cow::Borrowed(self.raw)))
    }

    #[inline]
    fn checked_i64(&self) -> Option<i64> {
        let magnitude = self.magnitude?;
        if self.negative {
            if magnitude == (i64::MAX as u64) + 1 {
                Some(i64::MIN)
            } else {
                i64::try_from(magnitude).ok().map(|value| -value)
            }
        } else {
            i64::try_from(magnitude).ok()
        }
    }
}

/// Parses exactly one JSON number token, with no surrounding whitespace, into
/// a [`crate::Number`] (`Number::from_str`). An integer outside i64/u64 keeps
/// its digits.
pub(crate) fn number_from_str(input: &str) -> Result<crate::Number> {
    let mut deserializer = Deserializer::from_str(input);
    if !matches!(input.as_bytes().first(), Some(b'-' | b'0'..=b'9')) {
        return Err(deserializer.error("invalid number"));
    }
    let number = deserializer.parse_number()?;
    if deserializer.index != input.len() {
        return Err(deserializer.error("trailing characters"));
    }
    deserializer.located(number.visit_any(crate::number::NumberVisitor))
}

/// Deserializes one complete JSON value from a byte slice.
///
/// # Errors
///
/// Returns an error for malformed JSON, trailing data, or a Serde type mismatch.
#[inline]
pub fn from_slice<'de, T: Deserialize<'de>>(input: &'de [u8]) -> Result<T> {
    from_slice_with(input, Limits::DEFAULT)
}

/// Deserializes one complete JSON value from a byte slice with explicit limits.
///
/// # Errors
///
/// Returns an error for malformed JSON, trailing data, a limit violation, or a
/// Serde type mismatch.
#[inline]
pub fn from_slice_with<'de, T: Deserialize<'de>>(input: &'de [u8], limits: Limits) -> Result<T> {
    match crate::utf8::from_utf8(input) {
        Ok(text) => from_str_with(text, limits),
        Err(err) => Err(crate::error::invalid_utf8(input, err, |text| {
            from_str_with::<T>(text, limits)
        })),
    }
}

/// Deserializes one complete JSON value from a string.
///
/// # Errors
///
/// Returns an error for malformed JSON, trailing data, or a Serde type mismatch.
#[inline]
pub fn from_str<'de, T: Deserialize<'de>>(input: &'de str) -> Result<T> {
    from_str_with(input, Limits::DEFAULT)
}

/// Deserializes one complete JSON value from a string with explicit limits.
///
/// # Errors
///
/// Returns an error for malformed JSON, trailing data, a limit violation, or a
/// Serde type mismatch.
#[inline]
pub fn from_str_with<'de, T: Deserialize<'de>>(input: &'de str, limits: Limits) -> Result<T> {
    let mut deserializer = Deserializer::from_str_with(input, limits);
    deserializer.ensure_input_limit()?;
    let value = T::deserialize(&mut deserializer).map_err(|error| deserializer.locate(error))?;
    deserializer.end()?;
    Ok(value)
}

impl<'de> de::Deserializer<'de> for &mut Deserializer<'de> {
    type Error = Error;

    #[inline]
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self.peek() {
            Some(b'n') => {
                self.parse_literal(b"null")?;
                self.located(visitor.visit_unit())
            }
            Some(b't' | b'f') => {
                let value = self.parse_bool()?;
                self.located(visitor.visit_bool(value))
            }
            Some(b'"') => self.visit_any_string(visitor),
            Some(b'[') => self.deserialize_seq(visitor),
            Some(b'{') => self.deserialize_map(visitor),
            Some(b'-' | b'0'..=b'9') => {
                match self.plain_number() {
                    // An integer of up to 18 digits: no text, no wide path.
                    Some(PlainNumber::Unsigned(value)) => {
                        return self.located(visitor.visit_u64(value));
                    }
                    Some(PlainNumber::Signed(value)) => {
                        return self.located(visitor.visit_i64(value));
                    }
                    #[cfg(not(feature = "arbitrary_precision"))]
                    Some(PlainNumber::Float(value)) => {
                        return self.located(visitor.visit_f64(value));
                    }
                    None => {}
                }
                self.visit_parsed_number(visitor)
            }
            Some(_) => Err(self.error("expected a JSON value")),
            None => Err(self.eof("unexpected end of input")),
        }
    }

    #[inline]
    fn deserialize_bool<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_bool()?;
        self.located(visitor.visit_bool(value))
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = i8::try_from(self.parse_i64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_i8(value))
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = i16::try_from(self.parse_i64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_i16(value))
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = i32::try_from(self.parse_i64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_i32(value))
    }

    #[inline]
    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_i64_value()?;
        self.located(visitor.visit_i64(value))
    }

    fn deserialize_i128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_integer()?;
        self.located(visitor.visit_i128(value))
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = u8::try_from(self.parse_u64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_u8(value))
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = u16::try_from(self.parse_u64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_u16(value))
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = u32::try_from(self.parse_u64_value()?)
            .map_err(|_| self.out_of_range("integer is out of range"))?;
        self.located(visitor.visit_u32(value))
    }

    #[inline]
    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_u64_value()?;
        self.located(visitor.visit_u64(value))
    }

    fn deserialize_u128<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_unsigned()?;
        self.located(visitor.visit_u128(value))
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_f32_value()?;
        self.located(visitor.visit_f32(value))
    }

    #[inline]
    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_f64_value()?;
        self.located(visitor.visit_f64(value))
    }

    fn deserialize_char<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_string_value()?;
        let mut characters = value.chars();
        let character = characters
            .next()
            .ok_or_else(|| self.out_of_range("expected one character"))?;
        if characters.next().is_some() {
            return Err(self.out_of_range("expected one character"));
        }
        self.located(visitor.visit_char(character))
    }

    #[inline]
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.visit_json_string(visitor)
    }

    #[inline]
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        let value = self.parse_string_value()?;
        self.located(match value {
            Cow::Borrowed(value) => visitor.visit_str(value),
            Cow::Owned(value) => visitor.visit_string(value),
        })
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    #[inline]
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if self.peek() == Some(b'n') {
            self.parse_literal(b"null")?;
            self.located(visitor.visit_none())
        } else {
            visitor.visit_some(self)
        }
    }

    fn deserialize_unit<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.parse_null()?;
        self.located(visitor.visit_unit())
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
        // `RawJson` takes the same marker map as `RawValue`, never a bare
        // string, so no other deserializer can hand it unvalidated text.
        if name == RAW_JSON_TOKEN {
            visitor.visit_map(BorrowedRawMap::new(self.capture_raw()?))
        } else if name == RAW_VALUE_TOKEN {
            let raw = self.capture_raw()?;
            visitor.visit_map(BorrowedRawMap::new(raw))
        } else if name == DECIMAL_TOKEN {
            // The scan is not generic, so a newtype struct that is not a
            // `Decimal` pays only for this branch.
            let packed = self.scan_decimal_plain();
            if packed != 0 {
                let result = visitor.visit_map(crate::number::PackedTokenMap::new(packed));
                return self.located(result);
            }
            let result = match self.scan_decimal_input()? {
                DecimalInput::Token(text) => {
                    visitor.visit_map(crate::number::NumberTokenMap::new(Cow::Borrowed(text)))
                }
                DecimalInput::Text(text) => visitor.visit_str(&text),
            };
            self.located(result)
        } else {
            visitor.visit_newtype_struct(self)
        }
    }

    #[inline]
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.expect_open(b'[', "expected an array")?;
        self.enter()?;
        let value = visitor.visit_seq(SliceSeqAccess {
            deserializer: self,
            first: true,
            finished: false,
            count: 0,
        });
        let end = self.end_container(b']');
        self.leave();
        match (value, end) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), _) => Err(self.locate(error)),
            (Ok(_), Err(end)) => Err(self.end_error(end, false)),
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
        self.complex_or_tuple(name, length, visitor)
    }

    #[inline]
    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.expect_open(b'{', "expected an object")?;
        self.enter()?;
        let mut access = SliceMapAccess {
            deserializer: self,
            first: true,
            finished: false,
            value_pending: false,
            count: 0,
        };
        let value = visitor.visit_map(&mut access);
        let key_pending = access.value_pending;
        let pending = if key_pending {
            Err(access.deserializer.error("object value was not consumed"))
        } else {
            Ok(())
        };
        // Where the key's colon is: errors raised for the key are located there.
        let colon = self.index.wrapping_sub(1);
        let after_value = self.index;

        let end = self.end_container(b'}');
        self.leave();
        match (value, pending, end) {
            (Ok(value), Ok(()), Ok(())) => Ok(value),
            (Err(error), _, _) | (_, Err(error), _) => Err(if key_pending {
                self.locate_at(error, colon)
            } else {
                self.locate_map_end(error, after_value)
            }),
            (Ok(_), Ok(()), Err(end)) => Err(self.end_error(end, true)),
        }
    }

    #[inline]
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        self.expect_open(b'{', "expected an object")?;
        self.enter()?;
        let mut access = StructMapAccess {
            deserializer: self,
            first: true,
            finished: false,
            value_pending: false,
            count: 0,
        };
        let value = visitor.visit_map(&mut access);
        let key_pending = access.value_pending;
        let pending = if key_pending {
            Err(access.deserializer.error("object value was not consumed"))
        } else {
            Ok(())
        };
        // Where the key's colon is: errors raised for the key are located there.
        let colon = self.index.wrapping_sub(1);
        let after_value = self.index;

        let end = self.end_container(b'}');
        self.leave();
        match (value, pending, end) {
            (Ok(value), Ok(()), Ok(())) => Ok(value),
            (Err(error), _, _) | (_, Err(error), _) => Err(if key_pending {
                self.locate_at(error, colon)
            } else {
                self.locate_map_end(error, after_value)
            }),
            (Ok(_), Ok(()), Err(end)) => Err(self.end_error(end, true)),
        }
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        match self.peek() {
            Some(b'"') => {
                let value = self.parse_string()?;
                self.located(match value {
                    Cow::Borrowed(value) => visitor.visit_enum(value.into_deserializer()),
                    Cow::Owned(value) => visitor.visit_enum(value.into_deserializer()),
                })
            }
            Some(b'{') => {
                self.expect_byte(b'{')?;
                self.enter()?;
                let value = visitor.visit_enum(SliceEnumAccess { deserializer: self });
                self.located(value)
            }
            _ => Err(self.type_mismatch("expected an enum string or object")),
        }
    }

    #[inline]
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.visit_json_string(visitor)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.skip_value()?;
        visitor.visit_unit()
    }
}

impl Deserializer<'_> {
    fn parse_integer<T: str::FromStr>(&mut self) -> Result<T> {
        self.skip_whitespace();
        let start = self.index;
        let number = self.parse_number()?;
        if number.float {
            self.index = start;
            return Err(self.data_err("expected an integer"));
        }
        number
            .raw
            .parse()
            .map_err(|_| self.out_of_range("integer is out of range"))
    }

    fn parse_unsigned<T: str::FromStr>(&mut self) -> Result<T> {
        self.skip_whitespace();
        let start = self.index;
        let number = self.parse_number()?;
        if number.float || number.raw.starts_with('-') {
            self.index = start;
            return Err(self.data_err("expected an unsigned integer"));
        }
        number
            .raw
            .parse()
            .map_err(|_| self.out_of_range("integer is out of range"))
    }
}

struct SliceSeqAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
    first: bool,
    finished: bool,
    count: usize,
}

impl<'de> SeqAccess<'de> for SliceSeqAccess<'_, 'de> {
    type Error = Error;

    #[inline]
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.finished {
            return Ok(None);
        }
        if !self
            .deserializer
            .next_member(self.first, b']', "trailing comma in array")?
        {
            self.finished = true;
            return Ok(None);
        }
        self.first = false;
        self.count += 1;
        self.deserializer.check_collection(self.count)?;
        seed.deserialize(&mut *self.deserializer).map(Some)
    }
}

struct SliceMapAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
    first: bool,
    finished: bool,
    value_pending: bool,
    count: usize,
}

impl<'de> MapAccess<'de> for SliceMapAccess<'_, 'de> {
    type Error = Error;

    #[inline]
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.finished {
            return Ok(None);
        }
        if self.value_pending {
            return Err(self.deserializer.error("object value was not consumed"));
        }
        if !self
            .deserializer
            .next_member(self.first, b'}', "trailing comma in object")?
        {
            self.finished = true;
            return Ok(None);
        }
        self.first = false;
        self.count += 1;
        self.deserializer.check_collection(self.count)?;
        if self.deserializer.byte() != Some(b'"') {
            return Err(self.deserializer.expected_string());
        }
        let key = self.deserializer.parse_string_at()?;
        self.deserializer.expect_colon()?;
        self.value_pending = true;
        seed.deserialize(KeyDeserializer { key }).map(Some)
    }

    #[inline]
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        if !self.value_pending {
            return Err(self.deserializer.error("object key was not consumed"));
        }
        self.value_pending = false;
        seed.deserialize(&mut *self.deserializer)
    }
}

/// A struct field name. Built only once the cursor is on the key's opening
/// quote, so it goes straight to the string reader.
struct StructKeyDeserializer<'a, 'de> {
    de: &'a mut Deserializer<'de>,
}

impl<'de> de::Deserializer<'de> for StructKeyDeserializer<'_, 'de> {
    type Error = Error;

    #[inline]
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.de.visit_string_at(visitor)
    }

    #[inline]
    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.de.visit_string_at(visitor)
    }

    #[inline]
    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.de.visit_string_at(visitor)
    }

    #[inline]
    fn deserialize_identifier<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.de.visit_string_at(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct
        enum ignored_any
    }
}

struct StructMapAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
    first: bool,
    finished: bool,
    value_pending: bool,
    count: usize,
}

impl<'de> MapAccess<'de> for StructMapAccess<'_, 'de> {
    type Error = Error;

    #[inline]
    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        if self.finished {
            return Ok(None);
        }
        if self.value_pending {
            return Err(self.deserializer.error("object value was not consumed"));
        }
        if !self
            .deserializer
            .next_member(self.first, b'}', "trailing comma in object")?
        {
            self.finished = true;
            return Ok(None);
        }
        self.first = false;
        self.count += 1;
        self.deserializer.check_collection(self.count)?;
        if self.deserializer.byte() != Some(b'"') {
            return Err(self.deserializer.expected_string());
        }
        let key = seed.deserialize(StructKeyDeserializer {
            de: self.deserializer,
        })?;
        self.deserializer.expect_colon()?;
        self.value_pending = true;
        Ok(Some(key))
    }

    #[inline]
    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        if !self.value_pending {
            return Err(self.deserializer.error("object key was not consumed"));
        }
        self.value_pending = false;
        seed.deserialize(&mut *self.deserializer)
    }
}

struct SliceEnumAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
}

impl<'de, 'a> EnumAccess<'de> for SliceEnumAccess<'a, 'de> {
    type Error = Error;
    type Variant = SliceVariantAccess<'a, 'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(self, seed: V) -> Result<(V::Value, Self::Variant)> {
        let key = self.deserializer.parse_string()?;
        // An unknown variant is reported right after its name, before the colon.
        let value = seed.deserialize(KeyDeserializer { key })?;
        self.deserializer.expect_byte(b':')?;
        Ok((
            value,
            SliceVariantAccess {
                deserializer: self.deserializer,
            },
        ))
    }
}

struct SliceVariantAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
}

impl SliceVariantAccess<'_, '_> {
    fn finish(self) -> Result<()> {
        self.deserializer.expect_byte(b'}')?;
        self.deserializer.leave();
        Ok(())
    }
}

impl<'de> VariantAccess<'de> for SliceVariantAccess<'_, 'de> {
    type Error = Error;

    fn unit_variant(self) -> Result<()> {
        self.deserializer.parse_null()?;
        self.finish()
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value> {
        let value = seed.deserialize(&mut *self.deserializer)?;
        self.finish()?;
        Ok(value)
    }

    fn tuple_variant<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value> {
        let value = de::Deserializer::deserialize_tuple(&mut *self.deserializer, length, visitor)?;
        self.finish()?;
        Ok(value)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        let value =
            de::Deserializer::deserialize_struct(&mut *self.deserializer, "", fields, visitor)?;
        self.finish()?;
        Ok(value)
    }
}

impl fmt::Debug for Deserializer<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Deserializer")
            .field("index", &self.index)
            .field("remaining", &self.input.len().saturating_sub(self.index))
            .finish()
    }
}

// ---------------------------------------------------------------- Complex
//
// At the end of the file so that no line above it moves: the size probes
// compare their binaries byte for byte, and a panic location holds its line.
// Nothing here is reached unless a program reads a `Complex` with float parts.

impl<'de> Deserializer<'de> {
    /// `deserialize_tuple_struct`. A `Complex` with float parts names itself
    /// with a private name (`complex::serde::ANY_TOKEN` or `PAIR_TOKEN`): its
    /// `[re, im]` is read with each part parsed in place, as a typed float
    /// field is, and any other input as without the name (`deserialize_any`,
    /// or `deserialize_seq` for `pair`), so every error keeps its text and
    /// position. Any other name is a tuple.
    #[inline]
    fn complex_or_tuple<V: Visitor<'de>>(
        &mut self,
        name: &'static str,
        length: usize,
        visitor: V,
    ) -> Result<V::Value> {
        let Some(any) = crate::complex::serde::hook(name) else {
            return de::Deserializer::deserialize_tuple(self, length, visitor);
        };
        if self.peek() == Some(b'[') {
            self.float_parts(visitor)
        } else {
            other_shape(self, any, visitor)
        }
    }

    /// `deserialize_seq` with the elements read by [`FloatPart`], at the `[`.
    fn float_parts<V: Visitor<'de>>(&mut self, visitor: V) -> Result<V::Value> {
        self.ensure_input_limit()?;
        self.index += 1;
        self.enter()?;
        let value = visitor.visit_seq(FloatPartsAccess {
            deserializer: self,
            first: true,
            finished: false,
            count: 0,
        });
        let end = self.end_container(b']');
        self.leave();
        match (value, end) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), _) => Err(self.locate(error)),
            (Ok(_), Err(end)) => Err(self.end_error(end, false)),
        }
    }

    /// The float token at the cursor, finite, within the limits and ending
    /// where the JSON grammar ends it, read and stepped over; `None` and no
    /// change for anything else (a string, a malformed or out-of-range number,
    /// a limit), which the general path then reads or refuses with its error.
    #[inline]
    fn scan_float<F: ScanFloat>(&mut self) -> Option<F> {
        let input = self.input;
        let start = self.index;
        let digits = start + usize::from(input.get(start) == Some(&b'-'));
        // A leading zero before another digit is the general path's error.
        if input.get(digits) == Some(&b'0') && input.get(digits + 1).is_some_and(u8::is_ascii_digit)
        {
            return None;
        }
        let (value, consumed) = F::parse(input.get(start..)?)?;
        let end = start + consumed;
        if !value.finite()
            || matches!(
                input.get(end),
                Some(b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
            )
            || !(self.open_limits
                || (input.len() <= self.limits.max_input && consumed <= self.limits.max_number))
        {
            return None;
        }
        self.index = end;
        Some(value)
    }
}

/// The float types [`Deserializer::scan_float`] reads.
trait ScanFloat: Copy {
    fn parse(bytes: &[u8]) -> Option<(Self, usize)>;
    fn finite(self) -> bool;
}

impl ScanFloat for f64 {
    #[inline]
    fn parse(bytes: &[u8]) -> Option<(Self, usize)> {
        crate::float::parse_f64(bytes)
    }
    #[inline]
    fn finite(self) -> bool {
        self.is_finite()
    }
}

impl ScanFloat for f32 {
    #[inline]
    fn parse(bytes: &[u8]) -> Option<(Self, usize)> {
        crate::float::parse_f32(bytes)
    }
    #[inline]
    fn finite(self) -> bool {
        self.is_finite()
    }
}

/// The elements of a `Complex` array read by [`Deserializer::float_parts`]:
/// what [`SliceSeqAccess`] does, with [`FloatPart`] for each element.
struct FloatPartsAccess<'a, 'de> {
    deserializer: &'a mut Deserializer<'de>,
    first: bool,
    finished: bool,
    count: usize,
}

impl<'de> SeqAccess<'de> for FloatPartsAccess<'_, 'de> {
    type Error = Error;

    #[inline]
    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.finished {
            return Ok(None);
        }
        if !self
            .deserializer
            .next_member(self.first, b']', "trailing comma in array")?
        {
            self.finished = true;
            return Ok(None);
        }
        self.first = false;
        self.count += 1;
        self.deserializer.check_collection(self.count)?;
        seed.deserialize(FloatPart {
            de: &mut *self.deserializer,
        })
        .map(Some)
    }
}

/// One float part of a `Complex`, at its first byte. An `f64` part asks for
/// any value and an `f32` part for `Decimal`'s newtype (`complex::part`); a
/// number token is parsed in place to that type, rounded once, and anything
/// else (a `"NaN"` word, an error) goes to the general path. Every other
/// request is passed on unchanged.
struct FloatPart<'a, 'de> {
    de: &'a mut Deserializer<'de>,
}

/// A `Complex` that is not an array: the path it takes without its name.
#[cold]
#[inline(never)]
fn other_shape<'de, V: Visitor<'de>>(
    de: &mut Deserializer<'de>,
    any: bool,
    visitor: V,
) -> Result<V::Value> {
    if any {
        de::Deserializer::deserialize_any(de, visitor)
    } else {
        de::Deserializer::deserialize_seq(de, visitor)
    }
}

/// A part [`FloatPart`] does not read itself (a `"NaN"` word, an error), out
/// of the hot loop.
#[cold]
#[inline(never)]
fn any_part<'de, V: Visitor<'de>>(de: &mut Deserializer<'de>, visitor: V) -> Result<V::Value> {
    de::Deserializer::deserialize_any(de, visitor)
}

/// The same for an `f32` part.
#[cold]
#[inline(never)]
fn newtype_part<'de, V: Visitor<'de>>(
    de: &mut Deserializer<'de>,
    name: &'static str,
    visitor: V,
) -> Result<V::Value> {
    de::Deserializer::deserialize_newtype_struct(de, name, visitor)
}

macro_rules! pass_on {
    ($($method:ident)*) => {$(
        #[inline]
        fn $method<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
            de::Deserializer::$method(self.de, visitor)
        }
    )*};
}

impl<'de> de::Deserializer<'de> for FloatPart<'_, 'de> {
    type Error = Error;

    #[inline]
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        if let Some(value) = self.de.scan_float::<f64>() {
            return self.de.located(visitor.visit_f64(value));
        }
        any_part(self.de, visitor)
    }

    #[inline]
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        if crate::complex::serde::same(name, crate::complex::serde::F32_PART_TOKEN) {
            if let Some(value) = self.de.scan_float::<f32>() {
                return self.de.located(visitor.visit_f32(value));
            }
        }
        newtype_part(self.de, name, visitor)
    }

    pass_on! {
        deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32 deserialize_i64
        deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32 deserialize_u64
        deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char deserialize_str
        deserialize_string deserialize_bytes deserialize_byte_buf deserialize_option
        deserialize_unit deserialize_seq deserialize_map deserialize_identifier
        deserialize_ignored_any
    }

    fn deserialize_unit_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_unit_struct(self.de, name, visitor)
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, length: usize, visitor: V) -> Result<V::Value> {
        de::Deserializer::deserialize_tuple(self.de, length, visitor)
    }

    fn deserialize_tuple_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        length: usize,
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_tuple_struct(self.de, name, length, visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_struct(self.de, name, fields, visitor)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value> {
        de::Deserializer::deserialize_enum(self.de, name, variants, visitor)
    }
}
