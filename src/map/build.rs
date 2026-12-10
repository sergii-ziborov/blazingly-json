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
    /// Set once the object has more entries than the small tier holds.
    large: Option<Large>,
}

/// From this many entries, an object whose size is known up front is sorted
/// once and its tree built bottom-up; below it, inserting one entry at a time
/// is faster (sorting needs a scratch buffer as large as the entries).
const BULK_MIN: usize = 512;

/// The entries of an object too large for the small tier.
enum Large {
    /// The object's size was known up front: the entries are collected and
    /// sorted once, and the tree is built bottom-up from them.
    Pairs(Vec<(String, Value)>),
    /// The object outgrew the small tier while being read: the entries go
    /// into the tree as they come, as they did in 0.2.
    Tree(BTreeMap<String, Value>),
}

impl Large {
    #[inline]
    fn push(&mut self, key: String, value: Value) {
        match self {
            Self::Pairs(pairs) => pairs.push((key, value)),
            Self::Tree(tree) => {
                tree.insert(key, value);
            }
        }
    }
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
        if len > BULK_MIN {
            Self {
                small: Small::new(),
                large: Some(Large::Pairs(Vec::with_capacity(len))),
            }
        } else if len > SMALL_MAX {
            Self {
                small: Small::new(),
                large: Some(Large::Tree(BTreeMap::new())),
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
                    large.push(key, value);
                }
            }
            ParsedKey::Owned(key) => {
                if self.large.is_none() {
                    self.go_large();
                }
                if let Some(large) = &mut self.large {
                    large.push(key, value);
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
            large.push(key.to_owned(), value);
        }
    }

    #[cold]
    #[inline(never)]
    fn go_large(&mut self) {
        // The small tier was filled in source order; inserting in that order
        // keeps the last value of a repeated key.
        let mut small = core::mem::take(&mut self.small);
        small.sort_dedup();
        self.large = Some(Large::Tree(small.into_pairs().collect()));
    }

    /// The map, sorted, with the last value of each repeated key.
    #[inline]
    pub(crate) fn finish(mut self) -> Map {
        match self.large {
            Some(Large::Pairs(pairs)) => return Map::from_btree(pairs.into_iter().collect()),
            Some(Large::Tree(tree)) => return Map::from_btree(tree),
            None => {}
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
