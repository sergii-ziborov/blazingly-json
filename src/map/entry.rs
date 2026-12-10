//! The entry API of [`Map`](super::Map).
use alloc::collections::btree_map;
use core::mem;

use super::small::Small;
use super::{Map, Repr};
use crate::prelude::*;
use crate::Value;

/// One key of a [`Map`], present or not, from [`Map::entry`].
pub enum Entry<'a> {
    Vacant(VacantEntry<'a>),
    Occupied(OccupiedEntry<'a>),
}

/// A key that is not in the map.
pub struct VacantEntry<'a>(VacantRepr<'a>);

enum VacantRepr<'a> {
    Small {
        map: &'a mut Map,
        key: String,
        index: usize,
    },
    Large(btree_map::VacantEntry<'a, String, Value>),
}

/// A key that is in the map.
pub struct OccupiedEntry<'a>(OccupiedRepr<'a>);

enum OccupiedRepr<'a> {
    Small { small: &'a mut Small, index: usize },
    Large(btree_map::OccupiedEntry<'a, String, Value>),
}

impl<'a> Entry<'a> {
    /// The key.
    #[must_use]
    pub fn key(&self) -> &str {
        match self {
            Self::Vacant(entry) => entry.key(),
            Self::Occupied(entry) => entry.key(),
        }
    }

    /// The value, inserting `default` first if the key is vacant.
    #[allow(clippy::must_use_candidate)]
    pub fn or_insert(self, default: Value) -> &'a mut Value {
        match self {
            Self::Vacant(entry) => entry.insert(default),
            Self::Occupied(entry) => entry.into_mut(),
        }
    }

    /// The value, inserting the result of `default` first if the key is vacant.
    #[allow(clippy::must_use_candidate)]
    pub fn or_insert_with<F: FnOnce() -> Value>(self, default: F) -> &'a mut Value {
        match self {
            Self::Vacant(entry) => entry.insert(default()),
            Self::Occupied(entry) => entry.into_mut(),
        }
    }

    /// The value, inserting `Value::Null` first if the key is vacant.
    #[allow(clippy::must_use_candidate)]
    pub fn or_default(self) -> &'a mut Value {
        self.or_insert_with(Value::default)
    }

    /// Calls `update` on the value if the key is present.
    #[must_use]
    pub fn and_modify<F: FnOnce(&mut Value)>(self, update: F) -> Self {
        match self {
            Self::Occupied(mut entry) => {
                update(entry.get_mut());
                Self::Occupied(entry)
            }
            vacant @ Self::Vacant(_) => vacant,
        }
    }
}

impl<'a> VacantEntry<'a> {
    pub(super) fn small(map: &'a mut Map, key: String, index: usize) -> Self {
        Self(VacantRepr::Small { map, key, index })
    }

    pub(super) fn large(entry: btree_map::VacantEntry<'a, String, Value>) -> Self {
        Self(VacantRepr::Large(entry))
    }

    /// The key.
    #[must_use]
    pub fn key(&self) -> &str {
        match &self.0 {
            VacantRepr::Small { key, .. } => key,
            VacantRepr::Large(entry) => entry.key(),
        }
    }

    /// Takes back the key.
    #[must_use]
    pub fn into_key(self) -> String {
        match self.0 {
            VacantRepr::Small { key, .. } => key,
            VacantRepr::Large(entry) => entry.into_key(),
        }
    }

    /// Inserts `value` under the key and returns it, mutably.
    #[allow(clippy::must_use_candidate)]
    pub fn insert(self, value: Value) -> &'a mut Value {
        match self.0 {
            VacantRepr::Small { map, key, index } => map.insert_new(index, key, value),
            VacantRepr::Large(entry) => entry.insert(value),
        }
    }
}

impl<'a> OccupiedEntry<'a> {
    pub(super) fn small(map: &'a mut Map, index: usize) -> Self {
        match &mut map.repr {
            Repr::Small(small) => Self(OccupiedRepr::Small { small, index }),
            Repr::Large(_) => unreachable!("a small-tier entry of a large map"),
        }
    }

    pub(super) fn large(entry: btree_map::OccupiedEntry<'a, String, Value>) -> Self {
        Self(OccupiedRepr::Large(entry))
    }

    /// The key.
    #[must_use]
    pub fn key(&self) -> &str {
        match &self.0 {
            OccupiedRepr::Small { small, index } => small.entry(*index).0,
            OccupiedRepr::Large(entry) => entry.key(),
        }
    }

    /// The value.
    #[must_use]
    pub fn get(&self) -> &Value {
        match &self.0 {
            OccupiedRepr::Small { small, index } => small.entry(*index).1,
            OccupiedRepr::Large(entry) => entry.get(),
        }
    }

    /// The value, mutably.
    pub fn get_mut(&mut self) -> &mut Value {
        match &mut self.0 {
            OccupiedRepr::Small { small, index } => small.value_mut(*index),
            OccupiedRepr::Large(entry) => entry.get_mut(),
        }
    }

    /// The value, mutably, for as long as the map is borrowed.
    #[must_use]
    pub fn into_mut(self) -> &'a mut Value {
        match self.0 {
            OccupiedRepr::Small { small, index } => small.value_mut(index),
            OccupiedRepr::Large(entry) => entry.into_mut(),
        }
    }

    /// Replaces the value, returning the old one.
    pub fn insert(&mut self, value: Value) -> Value {
        mem::replace(self.get_mut(), value)
    }

    /// Removes the entry, returning its value.
    #[allow(clippy::must_use_candidate)]
    pub fn remove(self) -> Value {
        self.remove_entry().1
    }

    /// Removes the entry, returning its key and value.
    #[allow(clippy::must_use_candidate)]
    pub fn remove_entry(self) -> (String, Value) {
        match self.0 {
            OccupiedRepr::Small { small, index } => {
                let slot = small.remove_at(index);
                let key = small.removed_key(&slot);
                small.compact_if_sparse();
                (key, slot.value)
            }
            OccupiedRepr::Large(entry) => entry.remove_entry(),
        }
    }
}
