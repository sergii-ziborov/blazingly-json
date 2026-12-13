//! [`Map`], the object type of [`Value`], with its iterators and entry API.
//!
//! A map iterates, serializes and prints in key order (by the bytes of the
//! keys), as `BTreeMap` and `serde_json`'s default map do, whatever its size and
//! however it was built.
//!
//! It is stored in one of two tiers, invisible through the API:
//!
//! * the vector tier: one `Vec` of entries sorted by key. A key that is given
//!   as a `String` (to `insert`, `collect`) stays that `String`; the keys of a
//!   parsed object are all copied into one shared `String`, so parsing an
//!   object costs two allocations, however many keys it has. A lookup walks
//!   contiguous memory, comparing the first bytes of each key, after the head
//!   all keys share, as one machine word (a binary search above 64 entries).
//!   Every parsed map starts here, whatever its size, and so does a map grown
//!   by `insert` or `collect` up to 64 entries.
//! * the tree tier: a `BTreeMap<String, Value>`, with `O(log n)` inserts and
//!   removals at any size, as in 0.2.
//!
//! A map in the vector tier moves to the tree when it would change shape
//! there with more than 64 entries: an insert of a new key past 64, or, on a
//! parsed map of more than 64 entries, the ninth insert or `remove` of a key
//! (the first eight are done in place; a value is always changed in place).
//! That one move is `O(n)`; every later change is `O(log n)`. A tree that
//! removals bring to 32 entries or fewer moves back to the vector tier. A
//! `collect` of more than 64 pairs starts in the tree.
use alloc::collections::{btree_map, BTreeMap};
use core::borrow::Borrow;
use core::fmt;
use core::iter::FromIterator;
use core::marker::PhantomData;
use core::mem;
use core::ops::{Index, IndexMut};
use serde::{Deserialize, Serialize};

use crate::prelude::*;
use crate::Value;

mod build;
mod entry;
mod iter;
mod small;

#[cfg(target_pointer_width = "64")]
pub(crate) use build::KeySeed;
pub(crate) use build::{ObjectBuilder, ParsedKey};
pub use entry::{Entry, OccupiedEntry, VacantEntry};
pub(crate) use iter::TransientKey;
pub use iter::{IntoIter, IntoValues, Iter, IterMut, Keys, Values, ValuesMut};
pub(crate) use small::Order;

use small::Small;

/// Most entries the small tier holds; one more moves the map to the large tier.
///
/// Measured against 32 and 48: at 64 the small tier still beats the tree on
/// lookups and on insert/remove (the lookup figures are for keys that differ
/// in their first bytes after the shared head, or are found by binary search
/// among those that do not), and objects of 33 to 64 keys (common in API
/// payloads) parse without a key allocation each.
pub(crate) const SMALL_MAX: usize = 64;
/// [`SMALL_MAX`], for tests.
#[doc(hidden)]
pub const __SMALL_MAX: usize = SMALL_MAX;
/// A large map that removals bring to this many entries moves back to the
/// small tier.
const SHRINK_AT: usize = SMALL_MAX / 2;

/// A JSON object: string keys, iterated in key order.
///
/// Only `Map<String, Value>` (the default parameters) can be built; the type
/// parameters are kept so that code naming `Map<String, Value>` reads as
/// before.
pub struct Map<K = String, V = Value> {
    repr: Repr,
    marker: PhantomData<fn() -> (K, V)>,
}

enum Repr {
    Small(Small),
    Large(Tree),
}

/// The tree tier. On 64-bit targets the tree sits in the map: the map is four
/// words with its tag, and `Value` puts its own tag in the spare values of
/// that one, so `Value` stays 32 bytes, as in 0.2. On smaller targets a tree
/// inline would make `Value` grow from 16 to 24 bytes, so the tree is boxed
/// there: the map is three words, as in 0.2, and `Value` stays 16 bytes.
#[cfg(target_pointer_width = "64")]
type Tree = BTreeMap<String, Value>;
#[cfg(not(target_pointer_width = "64"))]
type Tree = alloc::boxed::Box<BTreeMap<String, Value>>;

#[cfg(target_pointer_width = "64")]
#[inline]
fn tree(map: BTreeMap<String, Value>) -> Tree {
    map
}

// The box is the point: it keeps `Map` three words on these targets.
#[cfg(not(target_pointer_width = "64"))]
#[allow(clippy::unnecessary_box_returns)]
#[inline]
fn tree(map: BTreeMap<String, Value>) -> Tree {
    alloc::boxed::Box::new(map)
}

#[cfg(target_pointer_width = "64")]
#[inline]
fn untree(tree: Tree) -> BTreeMap<String, Value> {
    tree
}

#[cfg(not(target_pointer_width = "64"))]
#[allow(clippy::boxed_local)]
#[inline]
fn untree(tree: Tree) -> BTreeMap<String, Value> {
    *tree
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(mem::size_of::<Value>() == 32);
#[cfg(target_pointer_width = "32")]
const _: () = assert!(mem::size_of::<Value>() == 16 && mem::size_of::<Map>() == 12);

impl Map {
    /// An empty map; does not allocate.
    #[must_use]
    pub const fn new() -> Self {
        Self::from_repr(Repr::Small(Small::new()))
    }

    /// An empty map with room for `capacity` entries (for up to 64 of them:
    /// a larger map grows in a tree, which has no room to reserve).
    #[must_use]
    pub fn with_capacity(capacity: usize) -> Self {
        let capacity = capacity.min(SMALL_MAX);
        Self::from_repr(Repr::Small(Small::with_capacity(capacity, capacity * 8)))
    }

    /// An empty map with room for exactly `entries` entries whose keys,
    /// given as text, have `key_bytes` bytes in all: what `json!` makes for
    /// an object literal. A map of more than 64 entries grows in a tree, so
    /// none is reserved for it.
    #[doc(hidden)]
    #[must_use]
    pub fn __with_capacity(entries: usize, key_bytes: usize) -> Self {
        if entries > SMALL_MAX {
            return Self::new();
        }
        Self::from_small(Small::with_capacity(entries, key_bytes))
    }

    /// An empty map with room for `capacity` entries, for keys that arrive as
    /// `String`s (which the map keeps as they are, so it reserves no key text).
    pub(crate) fn with_entries(capacity: usize) -> Self {
        Self::from_repr(Repr::Small(Small::with_capacity(
            capacity.min(SMALL_MAX),
            0,
        )))
    }

    const fn from_repr(repr: Repr) -> Self {
        Self {
            repr,
            marker: PhantomData,
        }
    }

    fn from_small(small: Small) -> Self {
        Self::from_repr(Repr::Small(small))
    }

    /// A map in the large tier, whatever its size.
    #[cfg_attr(not(target_pointer_width = "64"), allow(dead_code))]
    pub(crate) fn from_tree(map: BTreeMap<String, Value>) -> Self {
        Self::from_repr(Repr::Large(tree(map)))
    }

    fn from_btree(map: BTreeMap<String, Value>) -> Self {
        match small_from_sorted(map) {
            Ok(small) => Self::from_small(small),
            Err(large) => Self::from_repr(Repr::Large(tree(large))),
        }
    }

    /// Builds a map from pairs in any order; of a repeated key the last value
    /// is kept. More than `SMALL_MAX` pairs go straight into a tree, which
    /// keeps their `String`s as they are, as `BTreeMap::from_iter` does.
    pub(crate) fn from_pairs(pairs: Vec<(String, Value)>) -> Self {
        if pairs.len() > SMALL_MAX {
            return Self::from_repr(Repr::Large(tree(pairs.into_iter().collect())));
        }
        #[cfg(target_pointer_width = "64")]
        {
            let mut small = Small::from_pairs(pairs);
            small.finish_parse();
            Self::from_small(small)
        }
        // Where flash is scarce, the sort of a parse handles only keys that
        // are ranges of the key text: the pairs go in one by one.
        #[cfg(not(target_pointer_width = "64"))]
        {
            let mut map = Self::with_entries(pairs.len());
            map.extend(pairs);
            map
        }
    }

    /// The entries, bytes of key text and [`Order`] of a map in the vector
    /// tier, as the room for the next object of the same array; `None` for the
    /// tree tier.
    #[inline]
    #[cfg(target_pointer_width = "64")]
    pub(crate) fn parse_room(&self) -> Option<(usize, usize, Order)> {
        match &self.repr {
            Repr::Small(small) => Some((small.len(), small.key_text_len(), small.order())),
            Repr::Large(_) => None,
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        match &self.repr {
            Repr::Small(small) => small.len(),
            Repr::Large(large) => large.len(),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Removes every entry.
    pub fn clear(&mut self) {
        self.repr = Repr::Small(Small::new());
    }

    /// The value of `key`.
    #[inline]
    #[must_use]
    pub fn get<Q>(&self, key: &Q) -> Option<&Value>
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        match &self.repr {
            Repr::Small(small) => small.get(key.as_ref().as_bytes()).map(|entry| entry.1),
            Repr::Large(large) => large.get(key),
        }
    }

    /// The value of `key`, mutably.
    #[inline]
    pub fn get_mut<Q>(&mut self, key: &Q) -> Option<&mut Value>
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        match &mut self.repr {
            Repr::Small(small) => {
                let index = small.index_of(key.as_ref().as_bytes())?;
                Some(small.value_mut(index))
            }
            Repr::Large(large) => large.get_mut(key),
        }
    }

    /// The stored key and the value of `key`.
    #[must_use]
    pub fn get_key_value<Q>(&self, key: &Q) -> Option<(&str, &Value)>
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        match &self.repr {
            Repr::Small(small) => small.get(key.as_ref().as_bytes()),
            Repr::Large(large) => large
                .get_key_value(key)
                .map(|(key, value)| (key.as_str(), value)),
        }
    }

    #[inline]
    #[must_use]
    pub fn contains_key<Q>(&self, key: &Q) -> bool
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        self.get(key).is_some()
    }

    /// Inserts `value` under `key`, returning the value it replaces.
    pub fn insert(&mut self, key: String, value: Value) -> Option<Value> {
        match &mut self.repr {
            Repr::Large(large) => large.insert(key, value),
            Repr::Small(small) => match small.search_insert(key.as_bytes()) {
                Ok(index) => Some(mem::replace(small.value_mut(index), value)),
                Err(index) if small.has_room_owned() => {
                    small.insert_owned_at(index, key, value);
                    None
                }
                Err(_) => self.large_mut().insert(key, value),
            },
        }
    }

    /// `insert` for a key given as text, used by `json!`: the small tier
    /// copies the text, so no `String` is built for it.
    #[doc(hidden)]
    pub fn __insert_str(&mut self, key: &str, value: Value) {
        match &mut self.repr {
            Repr::Large(large) => {
                large.insert(key.to_owned(), value);
            }
            Repr::Small(small) => match small.search_insert(key.as_bytes()) {
                Ok(index) => *small.value_mut(index) = value,
                Err(index) => {
                    if small.has_room(key.len()) {
                        small.insert_at(index, key, value);
                    } else {
                        self.large_mut().insert(key.to_owned(), value);
                    }
                }
            },
        }
    }

    /// Inserts a key the small tier does not have at `index`, growing into the
    /// large tier when it is full.
    fn insert_new(&mut self, index: usize, key: String, value: Value) -> &mut Value {
        if !matches!(&self.repr, Repr::Small(small) if small.has_room_owned()) {
            return self.large_mut().entry(key).or_insert(value);
        }
        match &mut self.repr {
            Repr::Small(small) => small.insert_owned_at(index, key, value),
            Repr::Large(large) => large.entry(key).or_insert(value),
        }
    }

    /// [`Map::insert_new`] for a key given as text, which the small tier
    /// copies into its key text.
    fn insert_new_str(&mut self, index: usize, key: &str, value: Value) -> &mut Value {
        if !matches!(&self.repr, Repr::Small(small) if small.has_room(key.len())) {
            return self.large_mut().entry(key.to_owned()).or_insert(value);
        }
        match &mut self.repr {
            Repr::Small(small) => small.insert_at(index, key, value),
            Repr::Large(large) => large.entry(key.to_owned()).or_insert(value),
        }
    }

    /// The value of `key`, inserting `Null` first if it is not there: what
    /// `value[key] = x` needs. A key that is there costs one search and no
    /// allocation; a new key is copied into the small tier as text.
    pub(crate) fn get_or_insert_null(&mut self, key: &str) -> &mut Value {
        let found = match &mut self.repr {
            Repr::Small(small) => Some(small.search_insert(key.as_bytes())),
            Repr::Large(_) => None,
        };
        match found {
            Some(Ok(index)) => self.small_value_mut(index),
            Some(Err(index)) => self.insert_new_str(index, key, Value::Null),
            None => self.large_mut().entry(key.to_owned()).or_default(),
        }
    }

    /// The value of entry `index` of a map in the small tier.
    pub(super) fn small_value_mut(&mut self, index: usize) -> &mut Value {
        match &mut self.repr {
            Repr::Small(small) => small.value_mut(index),
            Repr::Large(_) => unreachable!("an index into the small tier of a large map"),
        }
    }

    /// Removes the entry at `index` of a map in the small tier and returns its
    /// value; a parsed map out of changes in place moves to the tree first.
    pub(super) fn remove_small_value(&mut self, index: usize) -> Value {
        if let Repr::Small(small) = &mut self.repr {
            if small.can_remove() {
                return small.remove_value(index);
            }
        }
        self.remove_small_entry(index).1
    }

    /// [`Map::remove_small_value`], with the key.
    pub(super) fn remove_small_entry(&mut self, index: usize) -> (String, Value) {
        if let Repr::Small(small) = &mut self.repr {
            if small.can_remove() {
                return small.remove_entry(index);
            }
        }
        let key = match &self.repr {
            Repr::Small(small) => small.entry(index).0.to_owned(),
            Repr::Large(_) => unreachable!("an index into the small tier of a large map"),
        };
        let removed = self.large_mut().remove_entry(key.as_str());
        self.shrink_if_small();
        removed.unwrap_or_default()
    }

    /// The large tier, moving the map into it first if needed.
    fn large_mut(&mut self) -> &mut BTreeMap<String, Value> {
        if let Repr::Small(_) = self.repr {
            self.move_to_tree();
        }
        match &mut self.repr {
            Repr::Large(large) => large,
            Repr::Small(_) => unreachable!("the map was just moved to the large tier"),
        }
    }

    /// Moves a map in the vector tier to the tree. Out of line, so the hot
    /// paths of both tiers stay small.
    #[cold]
    #[inline(never)]
    fn move_to_tree(&mut self) {
        if let Repr::Small(small) = &mut self.repr {
            let small = mem::take(small);
            self.repr = Repr::Large(tree(small.into_sorted_tree()));
        }
    }

    /// Moves a large map that has become small back to the small tier.
    #[inline]
    fn shrink_if_small(&mut self) {
        if matches!(&self.repr, Repr::Large(large) if large.len() <= SHRINK_AT) {
            self.move_to_vector();
        }
    }

    #[cold]
    #[inline(never)]
    fn move_to_vector(&mut self) {
        if let Repr::Large(large) = &mut self.repr {
            match small_from_sorted(untree(mem::take(large))) {
                Ok(small) => self.repr = Repr::Small(small),
                Err(back) => *large = tree(back),
            }
        }
    }

    /// Removes `key`, returning its value.
    pub fn remove<Q>(&mut self, key: &Q) -> Option<Value>
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        match &mut self.repr {
            Repr::Large(large) => {
                let removed = large.remove(key)?;
                self.shrink_if_small();
                Some(removed)
            }
            Repr::Small(small) => {
                let index = small.index_of(key.as_ref().as_bytes())?;
                if small.can_remove() {
                    return Some(small.remove_value(index));
                }
                // A parsed map of more than SMALL_MAX entries, out of changes
                // in place: to the tree.
                let removed = self.large_mut().remove(key);
                self.shrink_if_small();
                removed
            }
        }
    }

    /// Removes `key`, returning the stored key and its value.
    pub fn remove_entry<Q>(&mut self, key: &Q) -> Option<(String, Value)>
    where
        String: Borrow<Q>,
        Q: ?Sized + Ord + AsRef<str>,
    {
        match &mut self.repr {
            Repr::Large(large) => {
                let removed = large.remove_entry(key)?;
                self.shrink_if_small();
                Some(removed)
            }
            Repr::Small(small) => {
                let index = small.index_of(key.as_ref().as_bytes())?;
                if small.can_remove() {
                    return Some(small.remove_entry(index));
                }
                let removed = self.large_mut().remove_entry(key);
                self.shrink_if_small();
                removed
            }
        }
    }

    /// The entry of `key`, for in-place insertion or update.
    pub fn entry<S: Into<String>>(&mut self, key: S) -> Entry<'_> {
        let key = key.into();
        // An entry of the tree borrows the tree, not the map, so removing it
        // cannot move the map back to the vector tier: the next entry does.
        self.shrink_if_small();
        let found = match &mut self.repr {
            Repr::Small(small) => Some(small.search_insert(key.as_bytes())),
            Repr::Large(_) => None,
        };
        match found {
            Some(Ok(index)) => Entry::Occupied(OccupiedEntry::small(self, index)),
            Some(Err(index)) => Entry::Vacant(VacantEntry::small(self, key, index)),
            None => match self.large_mut().entry(key) {
                btree_map::Entry::Occupied(entry) => Entry::Occupied(OccupiedEntry::large(entry)),
                btree_map::Entry::Vacant(entry) => Entry::Vacant(VacantEntry::large(entry)),
            },
        }
    }

    /// Moves every entry of `other` into this map, leaving `other` empty.
    pub fn append(&mut self, other: &mut Self) {
        let other = mem::take(other);
        if self.is_empty() {
            *self = other;
            return;
        }
        self.extend(other);
    }

    /// Keeps only the entries for which `keep` returns `true`.
    pub fn retain<F: FnMut(&str, &mut Value) -> bool>(&mut self, mut keep: F) {
        match &mut self.repr {
            Repr::Small(small) => small.retain(keep),
            Repr::Large(large) => {
                large.retain(|key, value| keep(key, value));
                self.shrink_if_small();
            }
        }
    }

    /// Entries in key order.
    #[must_use]
    pub fn iter(&self) -> Iter<'_> {
        Iter::new(&self.repr)
    }

    /// Entries in key order, values mutable.
    pub fn iter_mut(&mut self) -> IterMut<'_> {
        IterMut::new(&mut self.repr)
    }

    /// Keys in order.
    #[must_use]
    pub fn keys(&self) -> Keys<'_> {
        Keys(self.iter())
    }

    /// Values in key order.
    #[must_use]
    pub fn values(&self) -> Values<'_> {
        Values(self.iter())
    }

    /// Values in key order, mutable.
    pub fn values_mut(&mut self) -> ValuesMut<'_> {
        ValuesMut(self.iter_mut())
    }

    /// Values in key order, by value.
    #[must_use]
    pub fn into_values(self) -> IntoValues {
        IntoValues(self.into_iter())
    }

    /// The entry of a map of one entry, as a parse builds it: in the vector
    /// tier (a parse puts a map in the tree only past 4 GiB of key text). One
    /// length check, and no tree iterator is linked in for it.
    #[cfg(not(feature = "arbitrary_precision"))]
    #[inline]
    pub(crate) fn only_parsed_entry(&self) -> Option<(&str, &Value)> {
        match &self.repr {
            Repr::Small(small) if small.len() == 1 => Some(small.entry(0)),
            _ => None,
        }
    }

    /// Whether the map is in the small tier (for tests).
    #[doc(hidden)]
    #[must_use]
    pub fn __is_small(&self) -> bool {
        matches!(self.repr, Repr::Small(_))
    }
}

/// The small tier holding `map`, or `map` back if it does not fit there.
fn small_from_sorted(map: BTreeMap<String, Value>) -> Result<Small, BTreeMap<String, Value>> {
    if map.len() > SMALL_MAX {
        return Err(map);
    }
    Ok(Small::from_sorted(map))
}

impl Default for Map {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for Map {
    fn clone(&self) -> Self {
        Self::from_repr(match &self.repr {
            Repr::Small(small) => Repr::Small(small.clone()),
            Repr::Large(large) => Repr::Large(large.clone()),
        })
    }
}

impl fmt::Debug for Map {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_map().entries(self.iter()).finish()
    }
}

/// Equal when both have the same keys with equal values. Both iterate in key
/// order, so the comparison is one pass.
impl PartialEq for Map {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for Map {}

impl core::hash::Hash for Map {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.len().hash(state);
        for entry in self {
            entry.hash(state);
        }
    }
}

impl<Q> Index<&Q> for Map
where
    String: Borrow<Q>,
    Q: ?Sized + Ord + AsRef<str>,
{
    type Output = Value;

    /// # Panics
    ///
    /// If the key is not in the map.
    fn index(&self, key: &Q) -> &Value {
        self.get(key).expect("no entry found for key")
    }
}

impl<Q> IndexMut<&Q> for Map
where
    String: Borrow<Q>,
    Q: ?Sized + Ord + AsRef<str>,
{
    /// # Panics
    ///
    /// If the key is not in the map.
    fn index_mut(&mut self, key: &Q) -> &mut Value {
        self.get_mut(key).expect("no entry found for key")
    }
}

impl FromIterator<(String, Value)> for Map {
    fn from_iter<T: IntoIterator<Item = (String, Value)>>(iter: T) -> Self {
        Self::from_pairs(iter.into_iter().collect())
    }
}

impl Extend<(String, Value)> for Map {
    fn extend<T: IntoIterator<Item = (String, Value)>>(&mut self, iter: T) {
        for (key, value) in iter {
            self.insert(key, value);
        }
    }
}

impl<const N: usize> From<[(String, Value); N]> for Map {
    fn from(entries: [(String, Value); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl From<BTreeMap<String, Value>> for Map {
    fn from(map: BTreeMap<String, Value>) -> Self {
        Self::from_btree(map)
    }
}

impl From<Map> for BTreeMap<String, Value> {
    fn from(map: Map) -> Self {
        match map.repr {
            Repr::Large(large) => untree(large),
            Repr::Small(small) => small.into_sorted_tree(),
        }
    }
}

impl IntoIterator for Map {
    type Item = (String, Value);
    type IntoIter = IntoIter;

    fn into_iter(self) -> IntoIter {
        IntoIter::new(self.repr)
    }
}

impl<'a> IntoIterator for &'a Map {
    type Item = (&'a str, &'a Value);
    type IntoIter = Iter<'a>;

    fn into_iter(self) -> Iter<'a> {
        self.iter()
    }
}

impl<'a> IntoIterator for &'a mut Map {
    type Item = (&'a str, &'a mut Value);
    type IntoIter = IterMut<'a>;

    fn into_iter(self) -> IterMut<'a> {
        self.iter_mut()
    }
}

impl Serialize for Map {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(Some(self.len()))?;
        match &self.repr {
            Repr::Small(small) => {
                let (keys, entries) = small.parts();
                for slot in entries {
                    map.serialize_entry(small::key_str(keys, slot), &slot.value)?;
                }
            }
            Repr::Large(large) => {
                large
                    .iter()
                    .try_for_each(|(key, value)| map.serialize_entry(key.as_str(), value))?;
            }
        }
        map.end()
    }
}

impl<'de> Deserialize<'de> for Map {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor;

        impl<'de> serde::de::Visitor<'de> for MapVisitor {
            type Value = Map;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a map")
            }

            fn visit_unit<E>(self) -> Result<Map, E> {
                Ok(Map::new())
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut access: A,
            ) -> Result<Map, A::Error> {
                let mut builder = ObjectBuilder::new();
                while let Some(key) = access.next_key_seed(builder.key_seed())? {
                    let value = access.next_value()?;
                    builder.push(key, value);
                }
                Ok(builder.finish())
            }
        }

        deserializer.deserialize_map(MapVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A slot is a prefix word, a key (a range or an owned `Box<str>`, which
    /// share the box's niche: two words) and a value: 56 bytes on 64-bit
    /// targets, 32 on 32-bit. A parsed map pays for a slot per entry.
    #[test]
    fn slot_size() {
        let word = mem::size_of::<usize>();
        assert_eq!(mem::size_of::<small::Key>(), 2 * word);
        let slot = mem::size_of::<small::Slot>();
        assert_eq!(
            slot,
            (word + 2 * word + mem::size_of::<Value>()).next_multiple_of(mem::align_of::<Value>())
        );
        #[cfg(target_pointer_width = "64")]
        assert_eq!(slot, 56);
    }

    /// The heap sort that 32-bit targets use for big objects.
    #[test]
    fn heap_sort_sorts() {
        let mut state = 0x9E37_79B9_7F4A_7C15_u64;
        for len in [0usize, 1, 2, 3, 4, 7, 64, 65, 100, 1000] {
            for shape in 0..4 {
                let mut items: Vec<(usize, usize)> = (0..len)
                    .map(|i| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        match shape {
                            0 => (i, i),
                            1 => (len - i, i),
                            2 => ((state % 8) as usize, i),
                            _ => ((state % 1000) as usize, i),
                        }
                    })
                    .collect();
                let mut expected = items.clone();
                expected.sort_unstable();
                small::heap_sort(&mut items, Ord::cmp);
                assert_eq!(items, expected, "len {len}, shape {shape}");
            }
        }
    }

    /// The sort `sort_dedup` uses on 32-bit targets (a heap sort at every
    /// size, after a check for input already in order), and whether it moved
    /// anything.
    #[test]
    fn pair_sorts_sort_and_tell_moves() {
        let mut state = 0x2545_F491_4F6C_DD1D_u64;
        for len in [0usize, 1, 2, 3, 5, 16, 63, 64, 65, 200, 3000] {
            for shape in 0..4 {
                let items: Vec<(usize, usize)> = (0..len)
                    .map(|i| {
                        state ^= state << 13;
                        state ^= state >> 7;
                        state ^= state << 17;
                        match shape {
                            0 => (i, i),
                            1 => (len - i, i),
                            2 => ((state % 8) as usize, i),
                            _ => ((state % 100_000) as usize, i),
                        }
                    })
                    .collect();
                let mut expected = items.clone();
                expected.sort_unstable();
                let sorted_already = items == expected;

                let mut heap = items.clone();
                let moved = small::sort_small(&mut heap, Ord::cmp);
                assert_eq!(heap, expected, "len {len}, shape {shape}");
                assert_eq!(moved, !sorted_already, "len {len}, shape {shape}");
            }
        }
    }

    #[test]
    fn sort_dedup_keeps_last_value() {
        let mut small = Small::new();
        for (key, value) in [("b", 1), ("a", 2), ("b", 3), ("c", 4), ("a", 5), ("b", 6)] {
            assert!(small.push_unsorted(key, Value::from(value)).is_ok());
        }
        small.sort_dedup();
        assert!(small.is_strictly_sorted());
        let map = Map::from_small(small);
        let pairs: Vec<(&str, i64)> = map.iter().map(|(k, v)| (k, v.as_i64().unwrap())).collect();
        assert_eq!(pairs, [("a", 5), ("b", 6), ("c", 4)]);
    }

    /// A parsed map keeps the order of its keys in its header, where a map
    /// past `SMALL_MAX` entries counts its changes in place: the order must
    /// not read as changes left, or a map grown by `insert` would stay in the
    /// vector tier.
    #[test]
    fn a_kept_order_is_not_changes_in_place() {
        let object = r#"{"f":0,"e":1,"d":2,"c":3,"b":4,"a":5}"#;
        let value: Value = crate::from_str(&format!("[{object},{object}]")).unwrap();
        for element in value.as_array().unwrap() {
            let mut map = element.as_object().unwrap().clone();
            match &map.repr {
                Repr::Small(small) => assert_eq!(small.order().len(), 6),
                Repr::Large(_) => panic!("six entries are in the vector tier"),
            }
            for at in 0..SMALL_MAX {
                map.insert(format!("k{at:03}"), Value::Null);
            }
            assert!(matches!(map.repr, Repr::Large(_)));
            assert_eq!(map.len(), 6 + SMALL_MAX);
            assert_eq!(map.keys().next(), Some("a"));
        }
    }
}
