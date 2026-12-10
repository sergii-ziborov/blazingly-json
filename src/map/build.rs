//! Building a [`Map`] from a parse: keys are appended straight into the small
//! tier's key text, so no key is allocated on its own.
use alloc::collections::BTreeMap;
use core::fmt;
use serde::de::{DeserializeSeed, Visitor};

use super::small::{fits, Small};
use super::{Map, SMALL_MAX};
use crate::prelude::*;
use crate::Value;

/// Collects the entries of one object in source order; [`ObjectBuilder::finish`]
/// sorts them and keeps the last value of a repeated key.
pub(crate) struct ObjectBuilder {
    small: Small,
    /// Set once the object has more entries than the small tier holds: the
    /// entries then go into the tree as they come, as they did in 0.2.
    large: Option<BTreeMap<String, Value>>,
}
/// A parsed key: its range in the builder's key text, or (in the large tier,
/// or when the text would outgrow `u32` offsets) an owned string.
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
            large: None,
        }
    }

    /// A builder for an object of exactly `len` entries whose keys have
    /// `key_bytes` bytes in all.
    #[inline]
    pub(crate) fn with_capacity(len: usize, key_bytes: usize) -> Self {
        if len > SMALL_MAX {
            Self {
                small: Small::new(),
                large: Some(BTreeMap::new()),
            }
        } else {
            Self {
                small: Small::with_capacity(len, key_bytes),
                large: None,
            }
        }
    }

    /// The seed for the next key.
    #[inline]
    pub(crate) fn key_seed(&mut self) -> KeySeed<'_> {
        if self.large.is_some() {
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
            ParsedKey::Span(start, len) if self.small.len() < SMALL_MAX => {
                self.small.push_span(start, len, value);
            }
            ParsedKey::Span(start, len) => {
                let key = self
                    .small
                    .key_text()
                    .get(start..start + len)
                    .unwrap_or_default()
                    .to_owned();
                self.go_large();
                if let Some(large) = &mut self.large {
                    large.insert(key, value);
                }
            }
            ParsedKey::Owned(key) => {
                if self.large.is_none() {
                    self.go_large();
                }
                if let Some(large) = &mut self.large {
                    large.insert(key, value);
                }
            }
        }
    }

    /// Adds an entry from a key that is already text (a document's tape).
    #[inline]
    pub(crate) fn push_str(&mut self, key: &str, mut value: Value) {
        if self.large.is_none() {
            if self.small.len() == SMALL_MAX {
                self.go_large();
            } else {
                match self.small.push_unsorted(key, value) {
                    Ok(()) => return,
                    Err(back) => {
                        self.go_large();
                        value = back;
                    }
                }
            }
        }
        if let Some(large) = &mut self.large {
            large.insert(key.to_owned(), value);
        }
    }

    #[cold]
    #[inline(never)]
    fn go_large(&mut self) {
        // The small tier was filled in source order; inserting in that order
        // keeps the last value of a repeated key.
        self.large = Some(core::mem::take(&mut self.small).into_tree());
    }

    /// The map, sorted, with the last value of each repeated key.
    #[inline]
    pub(crate) fn finish(mut self) -> Map {
        if let Some(large) = self.large {
            // Repeated keys may have brought it back to the small tier's
            // size; it stays a tree all the same (the tiers are invisible),
            // which keeps the conversion out of every parse.
            return Map::from_tree(large);
        }
        self.small.sort_dedup();
        self.small.trim();
        Map::from_small(self.small)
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
        formatter.write_str("a string key")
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
