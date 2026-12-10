//! Building a [`Map`] from a parse: keys are appended straight into the vector
//! tier's key text, so no key is allocated on its own, and a parsed object
//! of any size stays in the vector tier (sorted once at the end).
use core::fmt;
use serde::de::{DeserializeSeed, Visitor};

use super::small::{fits, Small};
use super::Map;
use crate::prelude::*;
use crate::Value;

/// Collects the entries of one object in source order; [`ObjectBuilder::finish`]
/// sorts them and keeps the last value of a repeated key.
pub(crate) struct ObjectBuilder {
    small: Small,
    /// Set once the key text would outgrow `u32` offsets (4 GiB of keys in
    /// one object, 64-bit targets only): the entries then go into a tree.
    spill: Option<spill::Spill>,
}

/// A parsed key: its range in the builder's key text, or (once the builder
/// has spilled into a tree) an owned string.
pub(crate) enum ParsedKey {
    Span(usize, usize),
    Owned(String),
}

/// Deserializes one object key into an [`ObjectBuilder`].
pub(crate) enum KeySeed<'b> {
    Append(&'b mut String),
    Owned,
}

impl ObjectBuilder {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            small: Small::new(),
            spill: None,
        }
    }

    /// A builder for an object of exactly `len` entries whose keys have
    /// `key_bytes` bytes in all.
    #[inline]
    pub(crate) fn with_capacity(len: usize, key_bytes: usize) -> Self {
        let mut builder = Self::new();
        if fits(0, key_bytes) {
            builder.small = Small::with_capacity(len, key_bytes);
        } else {
            builder.go_spill();
        }
        builder
    }

    /// The seed for the next key.
    #[inline]
    pub(crate) fn key_seed(&mut self) -> KeySeed<'_> {
        if self.spill.is_some() {
            KeySeed::Owned
        } else {
            KeySeed::Append(self.small.key_text())
        }
    }

    /// The text of a key from [`ObjectBuilder::key_seed`].
    #[cfg(feature = "arbitrary_precision")]
    pub(crate) fn key_str<'k>(&'k mut self, key: &'k ParsedKey) -> &'k str {
        match key {
            ParsedKey::Span(start, len) => self
                .small
                .key_text()
                .get(*start..*start + *len)
                .unwrap_or_default(),
            ParsedKey::Owned(key) => key,
        }
    }

    /// Adds an entry whose key came from [`ObjectBuilder::key_seed`].
    #[inline]
    pub(crate) fn push(&mut self, key: ParsedKey, value: Value) {
        match key {
            ParsedKey::Span(start, len) => self.small.push_span(start, len, value),
            ParsedKey::Owned(key) => self.spilled().insert(key, value),
        }
    }

    /// Adds an entry from a key that is already text (a document's tape).
    #[inline]
    pub(crate) fn push_str(&mut self, key: &str, value: Value) {
        let value = match &mut self.spill {
            Some(tree) => return tree.insert(key.to_owned(), value),
            None => match self.small.push_unsorted(key, value) {
                Ok(()) => return,
                Err(back) => back,
            },
        };
        self.spilled().insert(key.to_owned(), value);
    }

    /// The tree, moving the entries so far into it first.
    fn spilled(&mut self) -> &mut spill::Spill {
        if self.spill.is_none() {
            self.go_spill();
        }
        match &mut self.spill {
            Some(tree) => tree,
            None => unreachable!("the builder has just spilled"),
        }
    }

    #[cold]
    #[inline(never)]
    #[cfg_attr(not(target_pointer_width = "64"), allow(clippy::unused_self))]
    fn go_spill(&mut self) {
        // The vector was filled in source order; inserting in that order
        // keeps the last value of a repeated key.
        #[cfg(target_pointer_width = "64")]
        {
            self.spill = Some(spill::Spill::from_small(core::mem::take(&mut self.small)));
        }
        #[cfg(not(target_pointer_width = "64"))]
        unreachable!("key text always fits u32 offsets on this target");
    }

    /// The map, sorted, with the last value of each repeated key.
    #[inline]
    pub(crate) fn finish(mut self) -> Map {
        if let Some(tree) = self.spill {
            return tree.finish();
        }
        self.small.finish_parse();
        Map::from_small(self.small)
    }
}

/// The tree a parse falls back to when the key text would outgrow `u32`
/// offsets. That needs more than 4 GiB of keys in one object, so only 64-bit
/// targets have it; elsewhere [`fits`] is always true and the type is empty.
#[cfg(target_pointer_width = "64")]
mod spill {
    use alloc::collections::BTreeMap;

    use super::{Map, Small};
    use crate::prelude::*;
    use crate::Value;

    pub(crate) struct Spill(BTreeMap<String, Value>);

    impl Spill {
        pub(super) fn from_small(small: Small) -> Self {
            Self(small.into_tree())
        }

        pub(super) fn insert(&mut self, key: String, value: Value) {
            self.0.insert(key, value);
        }

        pub(super) fn finish(self) -> Map {
            Map::from_tree(self.0)
        }
    }
}

#[cfg(not(target_pointer_width = "64"))]
mod spill {
    use super::Map;
    use crate::prelude::*;
    use crate::Value;

    pub(crate) enum Spill {}

    impl Spill {
        pub(super) fn insert(&mut self, _: String, _: Value) {
            match *self {}
        }

        pub(super) fn finish(self) -> Map {
            match self {}
        }
    }
}

impl<'de> DeserializeSeed<'de> for KeySeed<'_> {
    type Value = ParsedKey;

    #[inline]
    fn deserialize<D: serde::Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> Result<ParsedKey, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for KeySeed<'_> {
    type Value = ParsedKey;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a string")
    }

    #[inline]
    fn visit_str<E>(self, key: &str) -> Result<ParsedKey, E> {
        Ok(match self {
            Self::Append(keys) if fits(keys.len(), key.len()) => {
                let start = keys.len();
                keys.push_str(key);
                ParsedKey::Span(start, key.len())
            }
            _ => ParsedKey::Owned(key.to_owned()),
        })
    }

    /// A key from a format with byte strings (CBOR, `MessagePack`): UTF-8 text,
    /// as `String::deserialize` took it.
    fn visit_bytes<E: serde::de::Error>(self, key: &[u8]) -> Result<ParsedKey, E> {
        match core::str::from_utf8(key) {
            Ok(key) => self.visit_str(key),
            Err(_) => Err(E::invalid_value(serde::de::Unexpected::Bytes(key), &self)),
        }
    }

    fn visit_byte_buf<E: serde::de::Error>(self, key: Vec<u8>) -> Result<ParsedKey, E> {
        match String::from_utf8(key) {
            Ok(key) => self.visit_string(key),
            Err(error) => Err(E::invalid_value(
                serde::de::Unexpected::Bytes(error.as_bytes()),
                &self,
            )),
        }
    }

    #[inline]
    fn visit_string<E>(self, key: String) -> Result<ParsedKey, E> {
        Ok(match self {
            Self::Append(keys) if fits(keys.len(), key.len()) => {
                let start = keys.len();
                keys.push_str(&key);
                ParsedKey::Span(start, key.len())
            }
            _ => ParsedKey::Owned(key),
        })
    }
}
