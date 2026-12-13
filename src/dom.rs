//! A read-only JSON document stored as one flat tape.
//!
//! [`Document`] is the fast way to parse JSON you only need to read. It is
//! built in one pass into a single `Vec` of 16-byte nodes in document order
//! (pre-order): a container node records its length and the index just past its
//! last descendant, so a whole subtree is skipped in O(1) and an object's
//! members are its key and value nodes in source order. Strings that contain no
//! escape point into the input; strings with escapes are decoded once into one
//! shared buffer owned by the document. A parse therefore performs about two
//! allocations however large the input is, and dropping the document frees two
//! buffers, where [`crate::Value`] allocates every string, array and object
//! node separately.
//!
//! The grammar, error categories and limits are the same as
//! [`crate::from_str`]`::<Value>`: a document parses exactly when `Value` does,
//! and [`Document::to_value`] returns the equal `Value`. (A one-member object
//! `{"$serde_json::private::Number":"<digits of an integer outside i64/u64>"}`
//! stays an object in the document, as it is the token this crate's `Value`
//! reads as that number without `arbitrary_precision`; `to_value` applies the
//! same rule, so the two still agree.)
//!
//! An integer outside `i64`/`u64` is not rounded: it is stored as a node
//! pointing at its digits in the input, so it costs no allocation and is
//! serialized back exactly, as `Value` keeps it. With the `arbitrary_precision`
//! feature a number with a fraction or exponent, and `-0`, are stored that way
//! too and serialized back verbatim. Integers in range stay `u64`/`i64` nodes.
//! [`DocValue::number_text`] returns the text; [`DocValue::as_i128`] and
//! [`DocValue::as_u128`] read an integer that fits 128 bits,
//! [`DocValue::as_f64`] converts it on each call (`None` when it is too large
//! for `f64`), [`DocValue::as_number`] copies it into a [`Number`], and
//! [`DocValue::as_u64`]/[`DocValue::as_i64`] are `None` for it.
//!
//! ```
//! use blazingly_json::Document;
//!
//! let doc = Document::parse(r#"{"id":7,"tags":["a","b\n"],"ok":true}"#).unwrap();
//! let root = doc.root();
//! assert_eq!(root.get("id").and_then(|v| v.as_u64()), Some(7));
//! assert_eq!(root.get("tags").and_then(|v| v.at(1)).and_then(|v| v.as_str()), Some("b\n"));
//! let tags: Vec<&str> = root.get("tags").unwrap().elements().filter_map(|v| v.as_str()).collect();
//! assert_eq!(tags, ["a", "b\n"]);
//! assert_eq!(blazingly_json::to_string(&doc).unwrap(), r#"{"id":7,"tags":["a","b\n"],"ok":true}"#);
//! ```

// Offsets and lengths are stored as `u32`; `parse_with` rejects inputs that
// do not fit, so every narrowing cast below is lossless.
#![allow(clippy::cast_possible_truncation)]
// The two `as i64` casts are on values bounded well below `i64::MAX` (a digit
// count, and a magnitude checked to be at most 2^63 whose wrap is intended).
#![allow(clippy::cast_possible_wrap)]

use crate::swar::find_string_special;
#[cfg(target_pointer_width = "64")]
use crate::swar::native;
use crate::{Decimal, Error, Limits, Map, Number, Result, Value};
use core::fmt;
use core::str;
use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

use crate::prelude::*;

/// One tape entry. Sixteen bytes: a tag plus an eight-byte payload.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Node {
    Null,
    True,
    False,
    U64(u64),
    I64(i64),
    F64(f64),
    /// A number kept as its text, `source[start..start + len]`: an integer
    /// outside `i64`/`u64` and, with `arbitrary_precision`, also a float or
    /// `-0`.
    Num {
        start: u32,
        len: u32,
    },
    /// A string with no escapes: `source[start..start + len]`.
    Str {
        start: u32,
        len: u32,
    },
    /// A decoded string: `strings[start..start + len]`.
    Esc {
        start: u32,
        len: u32,
    },
    /// `len` elements follow; the subtree ends before node `end`.
    Array {
        len: u32,
        end: u32,
    },
    /// `len` key/value pairs follow (keys are `Str`/`Esc` nodes); the subtree
    /// ends before node `end`.
    Object {
        len: u32,
        end: u32,
    },
}

const _: () = assert!(core::mem::size_of::<Node>() == 16);

/// The tape is reserved as `input.len() / NODE_ESTIMATE_DIVISOR + NODE_ESTIMATE_SLACK` nodes up
/// front. The benchmark documents have one node per ~12 input bytes, so on a
/// 64-bit host len/8 rarely regrows while keeping a document of a few hundred
/// KB within one ordinary heap block, and pages that are reserved but never
/// written cost nothing there. A 32-bit target is a microcontroller more often
/// than not, where the reservation is real memory: len/12 is the typical
/// density itself, and a denser document regrows (the unused part of the
/// reservation is released after parsing either way).
#[cfg(target_pointer_width = "64")]
const NODE_ESTIMATE_DIVISOR: usize = 8;
#[cfg(target_pointer_width = "64")]
const NODE_ESTIMATE_SLACK: usize = 4;
#[cfg(not(target_pointer_width = "64"))]
const NODE_ESTIMATE_DIVISOR: usize = 12;
// A small message is denser than a large document, and a regrow costs more
// than a few spare nodes.
#[cfg(not(target_pointer_width = "64"))]
const NODE_ESTIMATE_SLACK: usize = 8;

/// A parsed JSON document that borrows its input.
///
/// See the [module documentation](self) for the layout.
#[derive(Clone)]
pub struct Document<'a> {
    source: &'a str,
    nodes: Vec<Node>,
    strings: String,
}

/// A view of one value inside a [`Document`].
///
/// It is `Copy` and holds a reference to the document plus a node index.
#[derive(Clone, Copy)]
pub struct DocValue<'d> {
    doc: &'d Document<'d>,
    index: usize,
}

impl<'a> Document<'a> {
    /// Parses a document from a string.
    ///
    /// # Errors
    ///
    /// Returns the error [`crate::from_str`] returns for `Value` on the same
    /// input.
    pub fn parse(input: &'a str) -> Result<Self> {
        Self::parse_with(input, Limits::DEFAULT)
    }

    /// Parses a document from bytes, validating UTF-8 first.
    ///
    /// # Errors
    ///
    /// Returns a syntax error for invalid UTF-8, otherwise as [`Self::parse`].
    pub fn parse_slice(input: &'a [u8]) -> Result<Self> {
        Self::parse_slice_with(input, Limits::DEFAULT)
    }

    /// [`Self::parse_slice`] with explicit limits.
    ///
    /// # Errors
    ///
    /// As [`Self::parse_slice`], plus limit violations.
    pub fn parse_slice_with(input: &'a [u8], limits: Limits) -> Result<Self> {
        match crate::utf8::from_utf8(input) {
            Ok(text) => Self::parse_with(text, limits),
            Err(err) => Err(crate::error::invalid_utf8(input, err, |text| {
                Self::parse_with(text, limits)
            })),
        }
    }

    /// [`Self::parse`] with explicit limits.
    ///
    /// # Errors
    ///
    /// As [`Self::parse`], plus limit violations. Inputs of 4 GiB or more are
    /// rejected as a limit error because offsets are stored as `u32`.
    pub fn parse_with(input: &'a str, limits: Limits) -> Result<Self> {
        let bytes = input.as_bytes();
        if bytes.len() > limits.max_input {
            return Err(Error::limit_at("input exceeds configured limit", bytes, 0));
        }
        if bytes.len() >= u32::MAX as usize {
            return Err(Error::limit_at("document exceeds 4 GiB", bytes, 0));
        }
        let mut parser = Parser {
            bytes,
            source: input,
            pos: 0,
            nodes: Vec::with_capacity(bytes.len() / NODE_ESTIMATE_DIVISOR + NODE_ESTIMATE_SLACK),
            strings: String::new(),
            limits,
            open: limits.max_string == usize::MAX
                && limits.max_number == usize::MAX
                && limits.max_collection == usize::MAX,
        };
        parser.parse()?;
        let strings = parser.strings;
        let mut nodes = parser.nodes;
        // Give back what the estimate reserved and the document did not use,
        // when that is a real share: a `Document` is kept, and on a device
        // without virtual memory reserved is spent. Shrinking in place is
        // cheap; a document that fills its estimate pays nothing.
        if nodes.capacity() - nodes.len() > nodes.len() / 8 + 16 {
            nodes.shrink_to_fit();
        }
        Ok(Self {
            source: input,
            nodes,
            strings,
        })
    }

    /// The root value.
    #[must_use]
    pub fn root(&self) -> DocValue<'_> {
        DocValue {
            doc: self,
            index: 0,
        }
    }

    /// The input this document borrows from.
    #[must_use]
    pub const fn source(&self) -> &'a str {
        self.source
    }

    /// Number of tape nodes (values plus object keys).
    #[must_use]
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Converts the whole document into an owned [`Value`].
    #[must_use]
    pub fn to_value(&self) -> Value {
        self.root().to_value()
    }

    #[inline]
    fn str_of(&self, node: Node) -> Option<&str> {
        match node {
            Node::Str { start, len } => {
                Some(&self.source[start as usize..start as usize + len as usize])
            }
            Node::Esc { start, len } => {
                Some(&self.strings[start as usize..start as usize + len as usize])
            }
            _ => None,
        }
    }

    #[inline]
    fn num_text(&self, node: Node) -> &str {
        match node {
            Node::Num { start, len } => &self.source[start as usize..start as usize + len as usize],
            _ => "",
        }
    }

    /// Index of the node after the subtree rooted at `index`.
    #[inline]
    fn next_sibling(&self, index: usize) -> usize {
        match self.nodes[index] {
            Node::Array { end, .. } | Node::Object { end, .. } => end as usize,
            _ => index + 1,
        }
    }
}

impl fmt::Debug for Document<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.root(), formatter)
    }
}

impl Serialize for Document<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error> {
        self.root().serialize(serializer)
    }
}

impl<'d> DocValue<'d> {
    #[inline]
    fn node(&self) -> Node {
        self.doc.nodes[self.index]
    }

    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self.node(), Node::Null)
    }

    #[must_use]
    pub fn is_boolean(&self) -> bool {
        matches!(self.node(), Node::True | Node::False)
    }

    #[must_use]
    pub fn is_number(&self) -> bool {
        matches!(
            self.node(),
            Node::U64(_) | Node::I64(_) | Node::F64(_) | Node::Num { .. }
        )
    }

    #[must_use]
    pub fn is_string(&self) -> bool {
        matches!(self.node(), Node::Str { .. } | Node::Esc { .. })
    }

    #[must_use]
    pub fn is_array(&self) -> bool {
        matches!(self.node(), Node::Array { .. })
    }

    #[must_use]
    pub fn is_object(&self) -> bool {
        matches!(self.node(), Node::Object { .. })
    }

    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self.node() {
            Node::True => Some(true),
            Node::False => Some(false),
            _ => None,
        }
    }

    /// The number, with the same integer/float classification as [`Value`].
    /// A number kept as text is copied out.
    #[must_use]
    pub fn as_number(&self) -> Option<Number> {
        match self.node() {
            Node::U64(value) => Some(Number::from(value)),
            Node::I64(value) => Some(Number::from(value)),
            Node::F64(value) => Number::from_f64(value),
            node @ Node::Num { .. } => Some(Number::from_valid_text(Cow::Borrowed(
                self.doc.num_text(node),
            ))),
            _ => None,
        }
    }

    /// The text of a number the document keeps as text, exactly as written:
    /// in every build an integer outside `i64`/`u64`, and with
    /// `arbitrary_precision` also a float or `-0`. `None` for every other
    /// value, including integers in range.
    #[must_use]
    pub fn number_text(&self) -> Option<&'d str> {
        match self.node() {
            node @ Node::Num { .. } => Some(self.doc.num_text(node)),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self.node() {
            Node::U64(value) => Some(value),
            Node::I64(value) => u64::try_from(value).ok(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        match self.node() {
            Node::U64(value) => i64::try_from(value).ok(),
            Node::I64(value) => Some(value),
            _ => None,
        }
    }

    /// The number as an `i128`, when it is an integer that fits; an integer
    /// outside the 64-bit range included.
    #[must_use]
    pub fn as_i128(&self) -> Option<i128> {
        match self.node() {
            Node::U64(value) => Some(i128::from(value)),
            Node::I64(value) => Some(i128::from(value)),
            node @ Node::Num { .. } => crate::number::text_i128(self.doc.num_text(node)),
            _ => None,
        }
    }

    /// The number as a `u128`, when it is a nonnegative integer that fits; an
    /// integer outside the 64-bit range included.
    #[must_use]
    pub fn as_u128(&self) -> Option<u128> {
        match self.node() {
            Node::U64(value) => Some(u128::from(value)),
            Node::I64(value) => u128::try_from(value).ok(),
            node @ Node::Num { .. } => crate::number::text_u128(self.doc.num_text(node)),
            _ => None,
        }
    }

    /// The number as an `f64`. A number kept as text is converted with correct
    /// rounding on each call, and `None` when it is too large for `f64`.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_f64(&self) -> Option<f64> {
        match self.node() {
            Node::U64(value) => Some(value as f64),
            Node::I64(value) => Some(value as f64),
            Node::F64(value) => Some(value),
            node @ Node::Num { .. } => crate::number::text_f64(self.doc.num_text(node)),
            _ => None,
        }
    }

    /// The value as a [`Decimal`], exactly: an integer, a number the document
    /// keeps as text (an integer outside the 64-bit range, and with
    /// `arbitrary_precision` a fraction or exponent too, with its scale as
    /// written), or a string in plain notation (`"19.90"`). `None` for anything
    /// else, **a floating-point number included**: without
    /// `arbitrary_precision` the document stores a fraction as an `f64` and the
    /// digits that were written are gone. Send amounts as strings, or enable
    /// `arbitrary_precision`, to read them from a `Document`.
    /// [`DocValue::as_decimal_lossy`] accepts an `f64` too.
    ///
    /// # Examples
    ///
    /// ```
    /// use blazingly_json::Document;
    ///
    /// let doc = Document::parse(r#"{"gross":"19.90","units":7}"#).unwrap();
    /// let root = doc.root();
    /// assert_eq!(root.get("gross").unwrap().as_decimal().unwrap().to_string(), "19.90");
    /// assert_eq!(root.get("units").unwrap().as_decimal().unwrap().to_string(), "7");
    /// ```
    #[must_use]
    pub fn as_decimal(&self) -> Option<Decimal> {
        match self.node() {
            Node::U64(value) => Some(Decimal::from(value)),
            Node::I64(value) => Some(Decimal::from(value)),
            node @ Node::Num { .. } => {
                Decimal::from_json_number(self.doc.num_text(node).as_bytes()).ok()
            }
            Node::Str { .. } | Node::Esc { .. } => {
                crate::decimal::serde::parse_plain(self.as_str()?).ok()
            }
            _ => None,
        }
    }

    /// Like [`DocValue::as_decimal`], and a floating-point number too when its
    /// shortest text has at most 15 significant digits: see
    /// [`Number::as_decimal_lossy`] for what that does and does not guarantee.
    #[must_use]
    pub fn as_decimal_lossy(&self) -> Option<Decimal> {
        match self.node() {
            Node::F64(value) => crate::decimal::serde::from_f64_guarded(value).ok(),
            _ => self.as_decimal(),
        }
    }

    /// The decoded string. Borrowed from the input when it had no escapes,
    /// otherwise from the document's decoded-string buffer.
    #[must_use]
    pub fn as_str(&self) -> Option<&'d str> {
        self.doc.str_of(self.node())
    }

    /// Element count of an array or member count of an object.
    #[must_use]
    pub fn len(&self) -> Option<usize> {
        match self.node() {
            Node::Array { len, .. } | Node::Object { len, .. } => Some(len as usize),
            _ => None,
        }
    }

    /// True for an empty array or object; false for anything else.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }

    /// Looks up an object member. With duplicate keys the last one wins, as in
    /// [`Value`]. This is a linear scan over the object's members.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<Self> {
        let mut found = None;
        for (name, value) in self.members() {
            if name == key {
                found = Some(value);
            }
        }
        found
    }

    /// The array element at `index`, reached by skipping `index` siblings
    /// (each skip is O(1)).
    #[must_use]
    pub fn at(&self, index: usize) -> Option<Self> {
        self.elements().nth(index)
    }

    /// Resolves an RFC 6901 JSON Pointer.
    #[must_use]
    pub fn pointer(&self, pointer: &str) -> Option<Self> {
        if pointer.is_empty() {
            return Some(*self);
        }
        if !pointer.starts_with('/') {
            return None;
        }
        pointer.split('/').skip(1).try_fold(*self, |value, token| {
            let token = if token.contains('~') {
                Cow::Owned(token.replace("~1", "/").replace("~0", "~"))
            } else {
                Cow::Borrowed(token)
            };
            match value.node() {
                Node::Object { .. } => value.get(&token),
                Node::Array { .. } => {
                    if token.is_empty() || (token.len() > 1 && token.starts_with('0')) {
                        return None;
                    }
                    value.at(token.parse().ok()?)
                }
                _ => None,
            }
        })
    }

    /// Iterates over an array's elements. Empty for any other value.
    #[must_use]
    pub fn elements(&self) -> Elements<'d> {
        match self.node() {
            Node::Array { len, .. } => Elements {
                doc: self.doc,
                next: self.index + 1,
                remaining: len as usize,
            },
            _ => Elements {
                doc: self.doc,
                next: 0,
                remaining: 0,
            },
        }
    }

    /// Iterates over an object's members in source order. Empty for any other
    /// value.
    #[must_use]
    pub fn members(&self) -> Members<'d> {
        match self.node() {
            Node::Object { len, .. } => Members {
                doc: self.doc,
                next: self.index + 1,
                remaining: len as usize,
            },
            _ => Members {
                doc: self.doc,
                next: 0,
                remaining: 0,
            },
        }
    }

    /// Converts this value into an owned [`Value`].
    #[must_use]
    pub fn to_value(&self) -> Value {
        self.doc.build_value(self.index, None).0
    }
}

impl Document<'_> {
    /// `order` is set for an element of an array: the order the object before
    /// it was sorted into (see `ObjectBuilder::finish_ordered`).
    fn build_value(&self, index: usize, order: Option<&mut crate::map::Order>) -> (Value, usize) {
        match self.nodes[index] {
            Node::Null => (Value::Null, index + 1),
            Node::True => (Value::Bool(true), index + 1),
            Node::False => (Value::Bool(false), index + 1),
            Node::U64(value) => (Value::from(value), index + 1),
            Node::I64(value) => (Value::from(value), index + 1),
            Node::F64(value) => (Value::from(value), index + 1),
            node @ Node::Num { .. } => (
                Value::Number(Number::from_valid_text(Cow::Borrowed(self.num_text(node)))),
                index + 1,
            ),
            node @ (Node::Str { .. } | Node::Esc { .. }) => (
                Value::String(self.str_of(node).unwrap_or_default().to_owned()),
                index + 1,
            ),
            Node::Array { len, end } => {
                let mut values = Vec::with_capacity(len as usize);
                let mut next = index + 1;
                let mut order = crate::map::Order::default();
                for _ in 0..len {
                    let (value, after) = self.build_value(next, Some(&mut order));
                    values.push(value);
                    next = after;
                }
                (Value::Array(values), end as usize)
            }
            Node::Object { len, end } => {
                // The tape knows the member count, and the key lengths are in
                // the key nodes: the map is built with exact capacity, its
                // key text included.
                let mut key_bytes = 0;
                let mut next = index + 1;
                for _ in 0..len {
                    if let Node::Str { len, .. } | Node::Esc { len, .. } = self.nodes[next] {
                        key_bytes += len as usize;
                    }
                    next = self.next_sibling(next + 1);
                }
                let mut builder = crate::map::ObjectBuilder::with_capacity(len as usize, key_bytes);
                let mut next = index + 1;
                for _ in 0..len {
                    let key = self.str_of(self.nodes[next]).unwrap_or_default();
                    let (value, after) = self.build_value(next + 1, None);
                    builder.push_str(key, value);
                    next = after;
                }
                let map: Map<String, Value> = match order {
                    Some(order) => builder.finish_ordered(order),
                    None => builder.finish(),
                };
                // `Value` reads the number token alone as a number when its
                // text is an integer outside i64/u64 (without
                // `arbitrary_precision`). The document keeps it as an object,
                // and the value built from it follows `Value`'s rule.
                #[cfg(not(feature = "arbitrary_precision"))]
                if let Some(number) = crate::value::token_object_number(&map) {
                    return (Value::Number(number), end as usize);
                }
                (Value::Object(map), end as usize)
            }
        }
    }
}

/// Iterator over the elements of an array, from [`DocValue::elements`].
#[derive(Clone)]
pub struct Elements<'d> {
    doc: &'d Document<'d>,
    next: usize,
    remaining: usize,
}

impl core::fmt::Debug for Elements<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Elements")
            .field("remaining", &self.remaining)
            .finish_non_exhaustive()
    }
}
impl<'d> Iterator for Elements<'d> {
    type Item = DocValue<'d>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let index = self.next;
        self.next = self.doc.next_sibling(index);
        Some(DocValue {
            doc: self.doc,
            index,
        })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for Elements<'_> {}

/// Iterator over `(key, value)` members of an object, from
/// [`DocValue::members`].
#[derive(Clone)]
pub struct Members<'d> {
    doc: &'d Document<'d>,
    next: usize,
    remaining: usize,
}

impl core::fmt::Debug for Members<'_> {
    fn fmt(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        formatter
            .debug_struct("Members")
            .field("remaining", &self.remaining)
            .finish_non_exhaustive()
    }
}
impl<'d> Iterator for Members<'d> {
    type Item = (&'d str, DocValue<'d>);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let key = self
            .doc
            .str_of(self.doc.nodes[self.next])
            .unwrap_or_default();
        let index = self.next + 1;
        self.next = self.doc.next_sibling(index);
        Some((
            key,
            DocValue {
                doc: self.doc,
                index,
            },
        ))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for Members<'_> {}

impl fmt::Debug for DocValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match crate::to_string(self) {
            Ok(text) => formatter.write_str(&text),
            Err(_) => Err(fmt::Error),
        }
    }
}

impl fmt::Display for DocValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, formatter)
    }
}

impl Serialize for DocValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> core::result::Result<S::Ok, S::Error> {
        match self.node() {
            Node::Null => serializer.serialize_unit(),
            Node::True => serializer.serialize_bool(true),
            Node::False => serializer.serialize_bool(false),
            Node::U64(value) => serializer.serialize_u64(value),
            Node::I64(value) => serializer.serialize_i64(value),
            Node::F64(value) => serializer.serialize_f64(value),
            node @ Node::Num { .. } => {
                crate::number::serialize_text(self.doc.num_text(node), serializer)
            }
            node @ (Node::Str { .. } | Node::Esc { .. }) => {
                serializer.serialize_str(self.doc.str_of(node).unwrap_or_default())
            }
            Node::Array { len, .. } => {
                let mut seq = serializer.serialize_seq(Some(len as usize))?;
                for element in self.elements() {
                    seq.serialize_element(&element)?;
                }
                seq.end()
            }
            Node::Object { len, .. } => {
                let mut map = serializer.serialize_map(Some(len as usize))?;
                for (key, value) in self.members() {
                    map.serialize_entry(key, &value)?;
                }
                map.end()
            }
        }
    }
}

// ------------------------------------------------------------------ parser

/// Pushes an enclosing container. The stack starts empty (a flat document
/// never allocates it); the first nested container reserves sixteen frames.
#[inline]
fn push_frame(stack: &mut Vec<Frame>, frame: Frame) {
    if stack.capacity() == 0 {
        stack.reserve_exact(16);
    }
    stack.push(frame);
}

#[derive(Clone, Copy)]
struct Frame {
    node: u32,
    count: u32,
    object: bool,
}

struct Parser<'a> {
    bytes: &'a [u8],
    source: &'a str,
    pos: usize,
    nodes: Vec<Node>,
    /// Decoded escaped strings, back to back; `Node::Esc` holds ranges.
    strings: String,
    limits: Limits,
    /// No string, number or collection budget is finite.
    open: bool,
}

/// Absolute position of the first `"`, `\` or control byte at or after `pos`.
///
/// Reads whole blocks past the end of the string being scanned (the rest of
/// the input is always readable), so only the last few bytes of the input
/// are ever scanned one at a time. The block test is a branch-free "any byte
/// matches" fold that LLVM lowers to SSE2 compares and `pmovmskb` without
/// any `unsafe` or `std::arch`; the exact lane is then found with SWAR.
#[cfg(target_pointer_width = "64")]
#[inline(always)]
#[allow(clippy::inline_always)]
fn scan_string(bytes: &[u8], mut pos: usize) -> Option<usize> {
    // Most strings are short keys: one SWAR word finds their end exactly.
    if let Some(word) = bytes.get(pos..pos + native::BYTES) {
        let lanes = native::special_lanes(native::load(word));
        if lanes != 0 {
            return Some(pos + (lanes.trailing_zeros() / 8) as usize);
        }
        pos += native::BYTES;
    }
    while let Some(block) = bytes.get(pos..pos + 16) {
        let block: &[u8; 16] = block.try_into().unwrap_or(&[0; 16]);
        if any_special(block) {
            return Some(pos + locate_special(block));
        }
        pos += 16;
    }
    find_string_special(bytes.get(pos..)?).map(|relative| pos + relative)
}

/// The same question on a 32-bit target: no SIMD to fold a block with and a
/// four-byte word, so one SWAR loop (see [`crate::swar`]).
#[cfg(not(target_pointer_width = "64"))]
#[inline(always)]
#[allow(clippy::inline_always)]
fn scan_string(bytes: &[u8], pos: usize) -> Option<usize> {
    find_string_special(bytes.get(pos..)?).map(|relative| pos + relative)
}
// Bitwise, not lazy, operators: the fold must stay branch-free to vectorize.
#[cfg(target_pointer_width = "64")]
#[inline(always)]
#[allow(clippy::inline_always, clippy::needless_bitwise_bool)]
fn any_special(block: &[u8; 16]) -> bool {
    let mut found = 0_u8;
    for &byte in block {
        found |= u8::from((byte == b'"') | (byte == b'\\') | (byte < 0x20));
    }
    found != 0
}
/// All eight bytes are ASCII digits.
#[cfg(target_pointer_width = "64")]
#[inline(always)]
#[allow(clippy::inline_always)]
const fn eight_digits(word: u64) -> bool {
    ((word & 0xF0F0_F0F0_F0F0_F0F0)
        | (((word.wrapping_add(0x0606_0606_0606_0606)) & 0xF0F0_F0F0_F0F0_F0F0) >> 4))
        == 0x3333_3333_3333_3333
}

/// Value of eight ASCII digits, first byte most significant.
#[cfg(target_pointer_width = "64")]
#[inline(always)]
#[allow(clippy::inline_always)]
const fn parse_eight(word: u64) -> u64 {
    let word = (word & 0x0F0F_0F0F_0F0F_0F0F).wrapping_mul(2561) >> 8;
    let word = (word & 0x00FF_00FF_00FF_00FF).wrapping_mul(6_553_601) >> 16;
    (word & 0x0000_FFFF_0000_FFFF).wrapping_mul(42_949_672_960_001) >> 32
}

/// All four bytes are ASCII digits: the 32-bit targets' step, as `eight_digits`
/// is the 64-bit ones'. Always compiled so the host tests check it.
#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
#[inline(always)]
#[allow(clippy::inline_always)]
const fn four_digits(word: u32) -> bool {
    ((word & 0xF0F0_F0F0) | (((word.wrapping_add(0x0606_0606)) & 0xF0F0_F0F0) >> 4)) == 0x3333_3333
}

/// Value of four ASCII digits, first byte most significant.
#[cfg_attr(target_pointer_width = "64", allow(dead_code))]
#[inline(always)]
#[allow(clippy::inline_always)]
const fn parse_four(word: u32) -> u32 {
    let word = (word & 0x0F0F_0F0F).wrapping_mul(2561) >> 8;
    (word & 0x00FF_00FF).wrapping_mul(6_553_601) >> 16
}

/// The value of a run of ASCII digits, or `None` when it overflows `u64`.
#[inline]
fn wide_magnitude(digits: &[u8]) -> Option<u64> {
    digits.iter().try_fold(0_u64, |value, &digit| {
        value.checked_mul(10)?.checked_add(u64::from(digit - b'0'))
    })
}

/// Consumes ASCII digits from `index`, folding them into `value` (wrapping;
/// callers only trust it for at most 19 digits). Returns the end index.
#[inline(always)]
#[allow(clippy::inline_always)]
fn accumulate_digits(bytes: &[u8], mut index: usize, value: &mut u64) -> usize {
    #[cfg(target_pointer_width = "64")]
    while let Some(chunk) = bytes.get(index..index + 8) {
        let word = u64::from_le_bytes(chunk.try_into().unwrap_or([0; 8]));
        if !eight_digits(word) {
            break;
        }
        *value = value
            .wrapping_mul(100_000_000)
            .wrapping_add(parse_eight(word));
        index += 8;
    }
    #[cfg(not(target_pointer_width = "64"))]
    while let Some(chunk) = bytes.get(index..index + 4) {
        let word = u32::from_le_bytes(chunk.try_into().unwrap_or([0; 4]));
        if !four_digits(word) {
            break;
        }
        *value = value
            .wrapping_mul(10_000)
            .wrapping_add(u64::from(parse_four(word)));
        index += 4;
    }
    while let Some(&digit @ b'0'..=b'9') = bytes.get(index) {
        *value = value.wrapping_mul(10).wrapping_add(u64::from(digit - b'0'));
        index += 1;
    }
    index
}

/// Hex digit values; `0xFF` for anything else.
const HEX: [u8; 256] = {
    let mut table = [0xFF_u8; 256];
    let mut index = 0;
    while index < 10 {
        table[b'0' as usize + index] = index as u8;
        index += 1;
    }
    let mut index = 0;
    while index < 6 {
        table[b'a' as usize + index] = 10 + index as u8;
        table[b'A' as usize + index] = 10 + index as u8;
        index += 1;
    }
    table
};

/// Exact offset of the first special byte in a block known to hold one.
#[cfg(target_pointer_width = "64")]
#[inline(always)]
#[allow(clippy::inline_always)]
fn locate_special(block: &[u8; 16]) -> usize {
    let low = native::special_lanes(native::load(&block[..8]));
    if low != 0 {
        return (low.trailing_zeros() / 8) as usize;
    }
    let high = native::special_lanes(native::load(&block[8..]));
    8 + (high.trailing_zeros() / 8) as usize
}

impl Parser<'_> {
    // ---- errors (all cold)

    #[cold]
    #[inline(never)]
    fn error(&self, message: &'static str) -> Error {
        self.error_at(message, self.pos)
    }

    /// A missing value.
    #[cold]
    #[inline(never)]
    fn eof(&self) -> Error {
        Error::eof("unexpected end of input", self.bytes, self.pos)
    }

    /// A syntax error at `pos`, or an `Eof` error when `pos` is the end of
    /// the input: input that ends early is `Eof`, whatever was expected.
    #[cold]
    #[inline(never)]
    fn error_at(&self, message: &'static str, pos: usize) -> Error {
        if pos >= self.bytes.len() {
            Error::eof(message, self.bytes, pos)
        } else {
            Error::syntax(message, self.bytes, pos)
        }
    }

    /// A syntax error at `pos` even when that is the end of the input: the
    /// offending byte was consumed already (a bad escape, a lone surrogate)
    /// and no continuation can make the document valid.
    #[cold]
    #[inline(never)]
    fn malformed_at(&self, message: &'static str, pos: usize) -> Error {
        Error::syntax(message, self.bytes, pos)
    }
    /// `Eof` at the end of the input when the input from `pos` on is a
    /// proper prefix of `token` (it ends inside the token), otherwise a syntax
    /// error at `pos`.
    #[cold]
    #[inline(never)]
    fn token_error(&self, token: &[u8], message: &'static str, pos: usize) -> Error {
        let rest = self.bytes.get(pos..).unwrap_or_default();
        if crate::error::cut_short(rest, token) {
            Error::eof(message, self.bytes, self.bytes.len())
        } else {
            self.error_at(message, pos)
        }
    }

    #[cold]
    #[inline(never)]
    fn limit(&self, message: &'static str) -> Error {
        Error::limit_at(message, self.bytes, self.pos)
    }

    /// Like `Value`, a number over `max_number` is reported at its end.
    #[cold]
    #[inline(never)]
    fn number_limit(&self, end: usize) -> Error {
        Error::limit_at("number exceeds configured limit", self.bytes, end)
    }

    /// `max_collection`, checked where `Value` checks it: at the start of each
    /// element, after whitespace. A trailing comma (the close follows) is a
    /// syntax error rather than an element over the limit.
    #[inline]
    fn check_element(&mut self, count: u32, close: u8) -> Result<()> {
        if !self.open && count as usize > self.limits.max_collection && self.peek() != Some(close) {
            return Err(self.limit("collection exceeds configured limit"));
        }
        Ok(())
    }
    // ---- driver

    /// The next non-whitespace byte, leaving `pos` on it.
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn peek(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.pos)?;
        if byte > b' ' {
            return Some(byte);
        }
        self.skip_ws()
    }

    #[inline]
    fn skip_ws(&mut self) -> Option<u8> {
        while let Some(&byte) = self.bytes.get(self.pos) {
            if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                return Some(byte);
            }
            self.pos += 1;
        }
        None
    }

    fn parse(&mut self) -> Result<()> {
        // The innermost open container lives in locals (registers); only the
        // enclosing ones are on `stack`. `depth == 0` means no container.
        let mut stack: Vec<Frame> = Vec::new();
        let mut depth = 0_usize;
        let mut current = Frame {
            node: 0,
            count: 0,
            object: false,
        };
        'value: loop {
            let Some(byte) = self.peek() else {
                return Err(self.eof());
            };
            match byte {
                b'"' => {
                    self.pos += 1;
                    self.parse_string()?;
                }
                b'-' | b'0'..=b'9' => self.parse_number()?,
                b'{' | b'[' => {
                    // Depth is checked after the bracket, as in `Value`.
                    self.pos += 1;
                    if depth >= self.limits.max_depth {
                        return Err(self.limit("recursion limit exceeded"));
                    }
                    let object = byte == b'{';
                    let node = self.nodes.len();
                    self.nodes.push(Node::Null);
                    let close = if object { b'}' } else { b']' };
                    if self.peek() == Some(close) {
                        self.pos += 1;
                        let end = (node + 1) as u32;
                        self.nodes[node] = if object {
                            Node::Object { len: 0, end }
                        } else {
                            Node::Array { len: 0, end }
                        };
                    } else {
                        self.check_element(1, close)?;
                        if depth > 0 {
                            push_frame(&mut stack, current);
                        }
                        depth += 1;
                        current = Frame {
                            node: node as u32,
                            count: 1,
                            object,
                        };
                        if object {
                            self.parse_key()?;
                        }
                        continue 'value;
                    }
                }
                b't' => self.literal(b"true", Node::True)?,
                b'f' => self.literal(b"false", Node::False)?,
                b'n' => self.literal(b"null", Node::Null)?,
                _ => return Err(self.error("expected a JSON value")),
            }

            // A value is complete: close containers until one expects more.
            while depth > 0 {
                let close = if current.object { b'}' } else { b']' };
                match self.peek() {
                    Some(b',') => {
                        self.pos += 1;
                        current.count += 1;
                        self.check_element(current.count, close)?;
                        if current.object {
                            self.parse_key()?;
                        }
                        continue 'value;
                    }
                    Some(byte) if byte == close => {
                        self.pos += 1;
                        let end = self.nodes.len() as u32;
                        let len = current.count;
                        self.nodes[current.node as usize] = if current.object {
                            Node::Object { len, end }
                        } else {
                            Node::Array { len, end }
                        };
                        depth -= 1;
                        if let Some(parent) = stack.pop() {
                            current = parent;
                        }
                    }
                    _ => {
                        return Err(self.error(if current.object {
                            "expected `,` or `}`"
                        } else {
                            "expected `,` or `]`"
                        }))
                    }
                }
            }
            break;
        }

        if self.peek().is_none() {
            Ok(())
        } else {
            Err(self.error("trailing characters"))
        }
    }
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn literal(&mut self, literal: &'static [u8], node: Node) -> Result<()> {
        let end = self.pos + literal.len();
        if self.bytes.get(self.pos..end) == Some(literal) {
            self.pos = end;
            self.nodes.push(node);
            Ok(())
        } else {
            Err(self.token_error(literal, "expected JSON literal", self.pos))
        }
    }

    /// Parses `"key"` and the following `:`.
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn parse_key(&mut self) -> Result<()> {
        if self.peek() != Some(b'"') {
            return Err(self.error("expected a string"));
        }
        self.pos += 1;
        self.parse_string()?;
        if self.peek() != Some(b':') {
            return Err(self.error("expected `:`"));
        }
        self.pos += 1;
        Ok(())
    }

    // ---- strings

    /// `pos` is just after the opening quote.
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn parse_string(&mut self) -> Result<()> {
        let start = self.pos;
        let Some(special) = scan_string(self.bytes, start) else {
            return Err(self.error_at("unterminated string", self.bytes.len()));
        };
        let relative = special - start;
        if self.bytes[special] == b'"' {
            if !self.open && relative > self.limits.max_string {
                return Err(self.limit("string exceeds configured limit"));
            }
            self.nodes.push(Node::Str {
                start: start as u32,
                len: relative as u32,
            });
            self.pos = special + 1;
            Ok(())
        } else {
            // `max_string` counts source bytes between the quotes; like
            // `Value`, an escaped string is measured up to its closing quote
            // before it is decoded, and the error is at the first `\`.
            if !self.open
                && self.bytes[special] == b'\\'
                && relative.saturating_add(crate::de::escaped_payload_len(&self.bytes[special..]))
                    > self.limits.max_string
            {
                return Err(Error::limit_at(
                    "string exceeds configured limit",
                    self.bytes,
                    special,
                ));
            }
            self.parse_escaped(start, special)
        }
    }

    /// Decodes a string with escapes into the arena. `pos` is on the first
    /// `\` (or other special byte) after `start`.
    #[inline(never)]
    fn parse_escaped(&mut self, start: usize, pos: usize) -> Result<()> {
        let bytes = self.bytes;
        let arena_start = self.strings.len();
        self.strings.push_str(&self.source[start..pos]);
        let mut pos = pos;
        loop {
            match bytes[pos] {
                b'"' => {
                    pos += 1;
                    break;
                }
                b'\\' => pos = self.decode_escape(pos)?,
                _ => return Err(self.error_at("control character in string", pos)),
            }
            // Copy the clean run up to the next special byte. It starts and
            // ends next to an ASCII byte, so it is a valid `&str` slice and the
            // arena stays a `String` with no UTF-8 re-validation. (A `Vec<u8>`
            // arena with fixed 16-byte block copies measured the same once
            // the final `String::from_utf8` pass was paid for.)
            let Some(special) = scan_string(bytes, pos) else {
                return Err(self.error_at("unterminated string", bytes.len()));
            };
            if special > pos {
                self.strings.push_str(&self.source[pos..special]);
                pos = special;
            }
        }
        // `max_string` was checked in `parse_string`, before decoding.
        self.pos = pos;
        self.nodes.push(Node::Esc {
            start: arena_start as u32,
            len: (self.strings.len() - arena_start) as u32,
        });
        Ok(())
    }

    /// Decodes the escape at `pos` (a `\`) into the arena and returns the
    /// position after it.
    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn decode_escape(&mut self, pos: usize) -> Result<usize> {
        let bytes = self.bytes;
        let Some(&escaped) = bytes.get(pos + 1) else {
            return Err(self.error_at("unterminated escape", pos + 1));
        };
        let simple = match escaped {
            b'"' => b'"',
            b'\\' => b'\\',
            b'/' => b'/',
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'u' => return self.decode_unicode(pos + 2),
            _ => return Err(self.malformed_at("invalid string escape", pos + 1)),
        };
        self.strings.push(char::from(simple));
        Ok(pos + 2)
    }

    /// `pos` is on the four hex digits after `\u`.
    #[inline]
    fn decode_unicode(&mut self, pos: usize) -> Result<usize> {
        let code = self.hex_quad(pos)?;
        let (scalar, end) = if code & 0xFC00 == 0xD800 {
            if self.bytes.get(pos + 4..pos + 6) != Some(b"\\u") {
                return Err(self.token_error(
                    b"\\u",
                    "high surrogate without low surrogate",
                    pos + 4,
                ));
            }
            let low = self.hex_quad(pos + 6)?;
            if low & 0xFC00 != 0xDC00 {
                return Err(self.malformed_at("invalid low surrogate", pos + 10));
            }
            (
                0x1_0000 + ((u32::from(code) - 0xD800) << 10) + (u32::from(low) - 0xDC00),
                pos + 10,
            )
        } else if code & 0xFC00 == 0xDC00 {
            return Err(self.malformed_at("unexpected low surrogate", pos + 4));
        } else {
            (u32::from(code), pos + 4)
        };
        let Some(decoded) = char::from_u32(scalar) else {
            return Err(self.malformed_at("invalid Unicode scalar", end));
        };
        self.strings.push(decoded);
        Ok(end)
    }

    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn hex_quad(&self, pos: usize) -> Result<u16> {
        let Some(digits) = self.bytes.get(pos..pos + 4) else {
            // Cut short, if what is there are hex digits; else malformed.
            let rest = self.bytes.get(pos..).unwrap_or_default();
            return Err(if rest.iter().all(u8::is_ascii_hexdigit) {
                Error::eof("incomplete Unicode escape", self.bytes, self.bytes.len())
            } else {
                self.error_at("incomplete Unicode escape", pos)
            });
        };
        let nibbles = [
            HEX[digits[0] as usize],
            HEX[digits[1] as usize],
            HEX[digits[2] as usize],
            HEX[digits[3] as usize],
        ];
        if (nibbles[0] | nibbles[1] | nibbles[2] | nibbles[3]) & 0xF0 != 0 {
            return Err(self.malformed_at("invalid Unicode escape", pos));
        }
        Ok(u16::from(nibbles[0]) << 12
            | u16::from(nibbles[1]) << 8
            | u16::from(nibbles[2]) << 4
            | u16::from(nibbles[3]))
    }
    // ---- numbers

    #[inline(always)]
    #[allow(clippy::inline_always)]
    fn parse_number(&mut self) -> Result<()> {
        let bytes = self.bytes;
        let start = self.pos;
        let mut index = start;
        let negative = bytes[index] == b'-';
        if negative {
            index += 1;
        }
        let digits_start = index;
        let mut magnitude: u64 = 0;
        match bytes.get(index) {
            Some(b'0') => {
                index += 1;
                if bytes.get(index).is_some_and(u8::is_ascii_digit) {
                    return Err(self.error_at("leading zero in number", index));
                }
            }
            Some(b'1'..=b'9') => index = accumulate_digits(bytes, index, &mut magnitude),
            _ => return Err(self.error_at("invalid number", index)),
        }
        let int_end = index;
        if matches!(bytes.get(index), Some(b'.' | b'e' | b'E')) {
            #[cfg(feature = "arbitrary_precision")]
            return self.parse_float_text(start, int_end);
            #[cfg(not(feature = "arbitrary_precision"))]
            return self.parse_float(start, digits_start, int_end, magnitude, negative);
        }
        if !self.open && index - start > self.limits.max_number {
            return Err(self.number_limit(index));
        }
        // Up to 19 digits cannot overflow a u64; longer runs are re-checked.
        if index - digits_start > 19 {
            self.parse_long_integer(start, digits_start, index, negative);
            return Ok(());
        }
        // With the feature, `-0` and integers below i64::MIN keep their text,
        // as in `Value`; without it `-0` is a float (below).
        #[cfg(feature = "arbitrary_precision")]
        if negative && (magnitude == 0 || magnitude > i64::MAX as u64 + 1) {
            self.push_text_number(start, index);
            return Ok(());
        }
        let node = if !negative {
            Node::U64(magnitude)
        } else if magnitude == 0 {
            // `-0` is a float, as in `Value`.
            Node::F64(-0.0)
        } else if magnitude <= i64::MAX as u64 + 1 {
            Node::I64((magnitude as i64).wrapping_neg())
        } else {
            // Below i64::MIN: the digits, as in `Value`.
            self.push_text_number(start, index);
            return Ok(());
        };
        self.nodes.push(node);
        self.pos = index;
        Ok(())
    }

    /// Validates the rest of a float token and keeps it as text
    /// (`arbitrary_precision`), with the grammar, error positions and limit
    /// check of [`Self::parse_float`].
    #[cfg(feature = "arbitrary_precision")]
    #[inline(never)]
    fn parse_float_text(&mut self, start: usize, int_end: usize) -> Result<()> {
        let bytes = self.bytes;
        let mut index = int_end;
        if bytes.get(index) == Some(&b'.') {
            index += 1;
            let fraction_start = index;
            while bytes.get(index).is_some_and(u8::is_ascii_digit) {
                index += 1;
            }
            if index == fraction_start {
                return Err(self.error_at("fraction has no digits", index));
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
                return Err(self.error_at("exponent has no digits", index));
            }
        }
        if !self.open && index - start > self.limits.max_number {
            return Err(self.number_limit(index));
        }
        self.push_text_number(start, index);
        Ok(())
    }

    /// An integer of more than 19 digits: a `u64` or `i64` node when it fits,
    /// otherwise its digits as text, as `Value` keeps it. Out of the hot path,
    /// which only reads numbers of up to 19 digits.
    #[cold]
    #[inline(never)]
    fn parse_long_integer(
        &mut self,
        start: usize,
        digits_start: usize,
        end: usize,
        negative: bool,
    ) {
        let node = match wide_magnitude(&self.bytes[digits_start..end]) {
            Some(magnitude) if !negative => Node::U64(magnitude),
            // The leading digit is not 0, so the magnitude is not 0 either.
            Some(magnitude) if magnitude <= i64::MAX as u64 + 1 => {
                Node::I64((magnitude as i64).wrapping_neg())
            }
            _ => {
                self.push_text_number(start, end);
                return;
            }
        };
        self.nodes.push(node);
        self.pos = end;
    }

    #[cold]
    #[inline(never)]
    fn push_text_number(&mut self, start: usize, end: usize) {
        self.nodes.push(Node::Num {
            start: start as u32,
            len: (end - start) as u32,
        });
        self.pos = end;
    }

    /// Validates the rest of a float token, then converts it: exactly with
    /// one IEEE operation when the decimal significand fits in 53 bits and
    /// the power of ten is exact (Clinger's fast path), otherwise with the
    /// standard library's correctly rounded `f64` parser on the validated
    /// token.
    #[cfg(not(feature = "arbitrary_precision"))]
    #[inline(never)]
    fn parse_float(
        &mut self,
        start: usize,
        digits_start: usize,
        int_end: usize,
        mut significand: u64,
        negative: bool,
    ) -> Result<()> {
        let bytes = self.bytes;
        let mut index = int_end;
        let mut fraction_digits = 0_usize;
        if bytes.get(index) == Some(&b'.') {
            index += 1;
            let fraction_start = index;
            index = accumulate_digits(bytes, index, &mut significand);
            fraction_digits = index - fraction_start;
            if fraction_digits == 0 {
                return Err(self.error_at("fraction has no digits", index));
            }
        }
        let mut exponent = 0_i64;
        if matches!(bytes.get(index), Some(b'e' | b'E')) {
            index += 1;
            let exponent_negative = match bytes.get(index) {
                Some(b'-') => {
                    index += 1;
                    true
                }
                Some(b'+') => {
                    index += 1;
                    false
                }
                _ => false,
            };
            let exponent_start = index;
            while let Some(&digit @ b'0'..=b'9') = bytes.get(index) {
                exponent = exponent
                    .saturating_mul(10)
                    .saturating_add(i64::from(digit - b'0'));
                index += 1;
            }
            if index == exponent_start {
                return Err(self.error_at("exponent has no digits", index));
            }
            if exponent_negative {
                exponent = -exponent;
            }
        }
        if !self.open && index - start > self.limits.max_number {
            return Err(self.number_limit(index));
        }

        let significant_digits = (int_end - digits_start) + fraction_digits;
        // The exponent saturates at the i64 range, so this must saturate too.
        let power = exponent.saturating_sub(fraction_digits as i64);
        // Up to 19 digits the significand is exact: try Clinger, then
        // Eisel-Lemire; anything uncertain goes to the shared slow path.
        let exact = if significant_digits <= 19 {
            crate::float::f64_from_parts(negative, significand, power)
        } else {
            None
        };
        let value = match exact {
            Some(value) => value,
            None => self.slow_float(start, index)?,
        };
        if !value.is_finite() {
            return Err(Error::data_after("number is out of range", bytes, index));
        }
        self.nodes.push(Node::F64(value));
        self.pos = index;
        Ok(())
    }

    #[cfg(not(feature = "arbitrary_precision"))]
    #[inline(never)]
    fn slow_float(&self, start: usize, end: usize) -> Result<f64> {
        // The token was validated as a JSON number above; `float` rescans it
        // and, when its fast paths are not certain, runs the exact slow path.
        self.bytes
            .get(start..end)
            .and_then(crate::float::parse_f64)
            .map(|(value, _)| value)
            .ok_or_else(|| self.error_at("invalid number", start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_digit_step_matches_the_scalar_definition() {
        // The 32-bit targets' digit step runs on no 64-bit host, so it is
        // checked against the plain definition here: every four-digit group,
        // and every four-byte word the classifier could be handed (one byte
        // varied over all values, the rest digits, and the other way round).
        for value in 0..10_000_u32 {
            let text = [
                b'0' + (value / 1000) as u8,
                b'0' + (value / 100 % 10) as u8,
                b'0' + (value / 10 % 10) as u8,
                b'0' + (value % 10) as u8,
            ];
            let word = u32::from_le_bytes(text);
            assert!(four_digits(word), "{value}");
            assert_eq!(parse_four(word), value, "{value}");
        }
        for lane in 0..4 {
            for byte in 0..=u8::MAX {
                for fill in [b'0', b'5', b'9', b'/', b':', 0, 0xff] {
                    let mut text = [fill; 4];
                    text[lane] = byte;
                    let digits = text.iter().all(u8::is_ascii_digit);
                    assert_eq!(four_digits(u32::from_le_bytes(text)), digits, "{text:?}");
                }
            }
        }
    }

    #[test]
    fn long_digit_runs_agree_with_the_scalar_fold() {
        // `accumulate_digits` takes the word-wide steps of the target (eight
        // digits, or four) and then single digits; any length must give the
        // plain fold.
        for length in 0..=24_usize {
            for start in 0..3_usize {
                let text: Vec<u8> = (0..start + length)
                    .map(|index| b'0' + (index * 7 % 10) as u8)
                    .collect();
                let mut expected = 0_u64;
                for &digit in &text[start..] {
                    expected = expected
                        .wrapping_mul(10)
                        .wrapping_add(u64::from(digit - b'0'));
                }
                let mut value = 0;
                let end = accumulate_digits(&text, start, &mut value);
                assert_eq!(end, text.len());
                assert_eq!(value, expected, "{length} digits at {start}");
            }
        }
    }

    fn same_as_value(text: &str) {
        let expected = crate::from_str::<Value>(text);
        let actual = Document::parse(text).map(|doc| doc.to_value());
        match (expected, actual) {
            (Ok(expected), Ok(actual)) => assert_eq!(expected, actual, "{text}"),
            (Err(_), Err(_)) => {}
            (expected, actual) => panic!("{text}: Value {expected:?} vs Document {actual:?}"),
        }
    }

    #[test]
    fn agrees_with_value_on_valid_and_invalid_inputs() {
        for text in [
            "null",
            "true",
            "false",
            "0",
            "-0",
            "-0.0",
            "1",
            "-1",
            "18446744073709551615",
            "18446744073709551616",
            "-9223372036854775808",
            "-9223372036854775809",
            "123456789012345678901",
            "340282366920938463463374607431768211456",
            "-170141183460469231731687303715884105729",
            "-123456789012345678901234567890123456789012345678901234567890",
            "1.5",
            "1e3",
            "1E-3",
            "-2.5e+10",
            "1e400",
            "1e-400",
            "0.1",
            "01",
            "1.",
            ".5",
            "1e",
            "-",
            "--1",
            "+1",
            "\"\"",
            "\"abc\"",
            "\"a\\nb\\t\\\"\\\\\\/\\b\\f\\r\"",
            "\"\\u00e9\\ud83d\\ude00\"",
            "\"\\ud800\"",
            "\"\\udc00\"",
            "\"\\ud800\\u0041\"",
            "\"\\x\"",
            "\"\u{1}\"",
            "\"abc",
            "\"abc\\",
            "[]",
            "{}",
            "[1,2,3]",
            "[1,]",
            "[,1]",
            "[1 2]",
            "{\"a\":1,\"b\":[true,null]}",
            "{\"a\":1,}",
            "{\"a\"1}",
            "{1:2}",
            "{\"a\":1,\"a\":2}",
            " [ 1 , { \"x\" : [ ] } ] ",
            "[1] x",
            "[",
            "{",
            "{\"a\"",
            "{\"a\":",
            "[1",
            "nul",
            "truex",
            "[tru]",
            "\"long string with no escapes at all, longer than a word\"",
            "\"long string with an escape at the very end of it\\n\"",
            "{\"text\":\"caf\\u00e9 \\\"quoted\\\" multi\\nline \u{65e5}\u{672c}\"}",
        ] {
            same_as_value(text);
        }
    }

    #[test]
    fn depth_limit_matches_value() {
        let ok = "[".repeat(128) + &"]".repeat(128);
        let too_deep = "[".repeat(129) + &"]".repeat(129);
        same_as_value(&ok);
        same_as_value(&too_deep);
        assert!(Document::parse(&ok).is_ok());
        assert!(Document::parse(&too_deep).is_err());
    }

    #[test]
    fn accessors() {
        let doc = Document::parse(
            r#"{"a":[1,-2,3.5,"x\ty",{"k":null}],"b":{"c":true},"a2":"\u00e9","b":{"c":false}}"#,
        )
        .unwrap();
        let root = doc.root();
        assert_eq!(root.len(), Some(4));
        let a = root.get("a").unwrap();
        assert_eq!(a.len(), Some(5));
        assert_eq!(a.at(0).unwrap().as_u64(), Some(1));
        assert_eq!(a.at(1).unwrap().as_i64(), Some(-2));
        assert_eq!(a.at(2).unwrap().as_f64(), Some(3.5));
        assert_eq!(a.at(3).unwrap().as_str(), Some("x\ty"));
        assert!(a.at(4).unwrap().get("k").unwrap().is_null());
        assert!(a.at(5).is_none());
        // Last duplicate wins, like Value.
        assert_eq!(
            root.get("b").unwrap().get("c").unwrap().as_bool(),
            Some(false)
        );
        assert_eq!(root.get("a2").unwrap().as_str(), Some("\u{e9}"));
        assert_eq!(root.pointer("/a/4/k").map(|v| v.is_null()), Some(true));
        assert_eq!(root.pointer("/a/3").and_then(|v| v.as_str()), Some("x\ty"));
        let keys: Vec<&str> = root.members().map(|(k, _)| k).collect();
        assert_eq!(keys, ["a", "b", "a2", "b"]);
        assert!(root.get("missing").is_none());
        assert_eq!(root.get("b").unwrap().elements().count(), 0);
    }

    #[test]
    fn serialize_round_trips_in_source_order() {
        let text = r#"{"z":1,"a":[true,false,null,-1,2.5,"q\"\n\u00e9"],"m":{}}"#;
        let doc = Document::parse(text).unwrap();
        assert_eq!(
            crate::to_string(&doc).unwrap(),
            "{\"z\":1,\"a\":[true,false,null,-1,2.5,\"q\\\"\\n\u{e9}\"],\"m\":{}}"
        );
    }

    #[test]
    fn limits_match_value() {
        let limits = Limits::DEFAULT
            .max_string(3)
            .max_number(3)
            .max_collection(2);
        for text in [
            "\"abc\"",
            "\"abcd\"",
            "\"a\\nb\"",
            "\"a\\nbc\"",
            "123",
            "1234",
            "1.5",
            "1.25",
            "[1,2]",
            "[1,2,3]",
            "{\"a\":1,\"b\":2}",
            "{\"a\":1,\"b\":2,\"c\":3}",
        ] {
            let expected = crate::from_str_with::<Value>(text, limits).is_ok();
            let actual = Document::parse_with(text, limits).is_ok();
            assert_eq!(expected, actual, "{text}");
        }
    }
}
