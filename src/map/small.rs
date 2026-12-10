//! The small tier: up to [`SMALL_MAX`](super::SMALL_MAX) entries in one `Vec`,
//! sorted by key bytes, with every key's text in one shared `String`.
//!
//! Slot 0 is a header. Its value is a `Value::String` that holds the text of
//! all keys back to back, and its `start` counts the bytes in that text that
//! belong to removed keys. Every other slot is one entry: its key is
//! `keys[start..start + len]` and its value is the entry's value. A key is
//! therefore never its own allocation, and reading it back as `&str` is a
//! slice of a `String` (two char-boundary checks), not a UTF-8 validation.
//!
//! An empty map has no header and no allocation.
use core::mem;

use crate::prelude::*;
use crate::Value;

/// At most this many entries are scanned linearly by a lookup; above it the
/// lookup is a binary search.
const LINEAR_MAX: usize = 8;
/// Initial capacity of the slot `Vec` (the header included) when the first key
/// arrives without a known size.
const FIRST_SLOTS: usize = 8;
/// Initial capacity of the key text when the first key arrives without a known
/// size.
const FIRST_KEY_BYTES: usize = 64;

#[derive(Clone)]
pub(super) struct Slot {
    pub(super) start: u32,
    pub(super) len: u32,
    pub(super) value: Value,
}

#[derive(Clone, Default)]
pub(super) struct Small {
    slots: Vec<Slot>,
}

/// The key of `slot` in `keys`.
#[inline]
pub(super) fn key_str<'k>(keys: &'k str, slot: &Slot) -> &'k str {
    let start = slot.start as usize;
    keys.get(start..start + slot.len as usize)
        .unwrap_or_default()
}

#[inline]
fn key_bytes<'k>(keys: &'k [u8], slot: &Slot) -> &'k [u8] {
    let start = slot.start as usize;
    keys.get(start..start + slot.len as usize)
        .unwrap_or_default()
}

#[inline]
fn header_keys(header: &Slot) -> &str {
    match &header.value {
        Value::String(keys) => keys,
        _ => "",
    }
}

/// Whether `key` can be appended to `keys` with offsets that fit in `u32`.
#[inline]
pub(super) fn fits(text_len: usize, key_len: usize) -> bool {
    text_len
        .checked_add(key_len)
        .is_some_and(|end| u32::try_from(end).is_ok())
}

impl Small {
    pub(super) const fn new() -> Self {
        Self { slots: Vec::new() }
    }

    /// An empty map with room for `entries` entries and `key_bytes` bytes of
    /// key text, allocated now.
    pub(super) fn with_capacity(entries: usize, key_bytes: usize) -> Self {
        if entries == 0 {
            return Self::new();
        }
        let mut slots = Vec::with_capacity(entries + 1);
        slots.push(Slot {
            start: 0,
            len: 0,
            value: Value::String(String::with_capacity(key_bytes)),
        });
        Self { slots }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.slots.len().saturating_sub(1)
    }

    /// The key text and the entries.
    #[inline]
    pub(super) fn parts(&self) -> (&str, &[Slot]) {
        match self.slots.split_first() {
            Some((header, entries)) => (header_keys(header), entries),
            None => ("", &[]),
        }
    }

    /// The key text, and the entries mutably.
    #[inline]
    pub(super) fn parts_mut(&mut self) -> (&str, &mut [Slot]) {
        match self.slots.split_first_mut() {
            Some((header, entries)) => (header_keys(header), entries),
            None => ("", &mut []),
        }
    }

    /// The key text, mutably, creating the header if there is none.
    fn keys_mut(&mut self) -> &mut String {
        if self.slots.is_empty() {
            self.slots.reserve_exact(FIRST_SLOTS);
            self.slots.push(Slot {
                start: 0,
                len: 0,
                value: Value::String(String::with_capacity(FIRST_KEY_BYTES)),
            });
        }
        let header = &mut self.slots[0];
        if !matches!(header.value, Value::String(_)) {
            header.value = Value::String(String::new());
        }
        match &mut header.value {
            Value::String(keys) => keys,
            _ => unreachable!("the header holds the key text"),
        }
    }

    /// Bytes of key text in use, removed keys included.
    #[inline]
    pub(super) fn key_text_len(&self) -> usize {
        self.parts().0.len()
    }

    /// Index of the entry whose key is `key`.
    #[inline]
    pub(super) fn index_of(&self, key: &[u8]) -> Option<usize> {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        if entries.len() <= LINEAR_MAX {
            entries
                .iter()
                .position(|slot| slot.len as usize == key.len() && key_bytes(keys, slot) == key)
        } else {
            entries
                .binary_search_by(|slot| key_bytes(keys, slot).cmp(key))
                .ok()
        }
    }

    /// `Ok(index)` of the entry whose key is `key`, or `Err(index)` where it
    /// would be inserted.
    #[inline]
    pub(super) fn search(&self, key: &[u8]) -> Result<usize, usize> {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        entries.binary_search_by(|slot| key_bytes(keys, slot).cmp(key))
    }

    #[inline]
    pub(super) fn entry(&self, index: usize) -> (&str, &Value) {
        let (keys, entries) = self.parts();
        let slot = &entries[index];
        (key_str(keys, slot), &slot.value)
    }

    #[inline]
    pub(super) fn value_mut(&mut self, index: usize) -> &mut Value {
        &mut self.parts_mut().1[index].value
    }

    /// Whether a new key of `key_len` bytes can be added without leaving the
    /// small tier.
    #[inline]
    pub(super) fn has_room(&self, key_len: usize) -> bool {
        self.len() < super::SMALL_MAX && fits(self.key_text_len(), key_len)
    }

    /// Inserts a new entry at `index` (from [`Small::search`]). The caller has
    /// checked [`Small::has_room`].
    pub(super) fn insert_at(&mut self, index: usize, key: &str, value: Value) -> &mut Value {
        let keys = self.keys_mut();
        let start = keys.len();
        keys.push_str(key);
        let slot = Slot {
            start: u32::try_from(start).unwrap_or(u32::MAX),
            len: u32::try_from(key.len()).unwrap_or(0),
            value,
        };
        self.slots.insert(index + 1, slot);
        &mut self.slots[index + 1].value
    }

    /// Appends an entry without keeping the order; [`Small::sort_dedup`] must
    /// run before the map is used. Gives the value back, and adds nothing,
    /// when the key text would outgrow `u32` offsets.
    pub(super) fn push_unsorted(&mut self, key: &str, value: Value) -> Result<(), Value> {
        let keys = self.keys_mut();
        if !fits(keys.len(), key.len()) {
            return Err(value);
        }
        let start = keys.len();
        keys.push_str(key);
        self.push_span(start, key.len(), value);
        Ok(())
    }

    /// Appends an entry whose key is already at `keys[start..start + len]`.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn push_span(&mut self, start: usize, len: usize, value: Value) {
        // Offsets were checked by `fits` when the key text was appended.
        self.slots.push(Slot {
            start: start as u32,
            len: len as u32,
            value,
        });
    }

    /// The key text, for a key seed to append to; created if missing.
    pub(super) fn key_text(&mut self) -> &mut String {
        self.keys_mut()
    }

    /// Removes the entry at `index`, returning its key text range's owner
    /// slot; call [`Small::compact_if_sparse`] after reading its key.
    pub(super) fn remove_at(&mut self, index: usize) -> Slot {
        let slot = self.slots.remove(index + 1);
        let header = &mut self.slots[0];
        header.start = header.start.saturating_add(slot.len);
        slot
    }

    /// The key of a slot returned by [`Small::remove_at`].
    pub(super) fn removed_key(&self, slot: &Slot) -> String {
        key_str(self.parts().0, slot).to_owned()
    }

    /// Rewrites the key text without the bytes of removed keys once those are
    /// more than half of it; empties it when the map is empty.
    pub(super) fn compact_if_sparse(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let garbage = header.start as usize;
        let Value::String(keys) = &mut header.value else {
            return;
        };
        if entries.is_empty() {
            keys.clear();
            header.start = 0;
            return;
        }
        if garbage * 2 <= keys.len() || keys.len() < 64 {
            return;
        }
        let old = mem::take(keys);
        let mut text = String::with_capacity(old.len() - garbage);
        for slot in entries.iter_mut() {
            let key = key_str(&old, slot);
            slot.start = u32::try_from(text.len()).unwrap_or(u32::MAX);
            text.push_str(key);
        }
        *keys = text;
        header.start = 0;
    }

    /// Sorts the entries by key and drops repeated keys: of a repeated key the
    /// value pushed last is kept. Insertion sort, without allocation; the
    /// small tier never has more than `SMALL_MAX` entries.
    pub(super) fn sort_dedup(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let keys = header_keys(header).as_bytes();
        let mut len = entries.len();
        let mut removed = 0u32;
        let mut index = 1;
        while index < len {
            let key = key_bytes(keys, &entries[index]);
            if key_bytes(keys, &entries[index - 1]) < key {
                index += 1;
                continue;
            }
            match entries[..index].binary_search_by(|slot| key_bytes(keys, slot).cmp(key)) {
                Ok(found) => {
                    // A repeated key: the later value replaces the earlier one,
                    // and the later slot leaves the live range.
                    let (before, after) = entries.split_at_mut(index);
                    mem::swap(&mut before[found].value, &mut after[0].value);
                    removed = removed.saturating_add(after[0].len);
                    entries[index..len].rotate_left(1);
                    len -= 1;
                }
                Err(position) => {
                    entries[position..=index].rotate_right(1);
                    index += 1;
                }
            }
        }
        if len < entries.len() {
            header.start = header.start.saturating_add(removed);
            self.slots.truncate(len + 1);
        }
    }

    /// Whether the entries are sorted with no repeated key.
    #[cfg(test)]
    pub(super) fn is_strictly_sorted(&self) -> bool {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        entries
            .windows(2)
            .all(|pair| key_bytes(keys, &pair[0]) < key_bytes(keys, &pair[1]))
    }

    /// Keeps the entries for which `keep` returns `true`.
    pub(super) fn retain<F: FnMut(&str, &mut Value) -> bool>(&mut self, mut keep: F) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let keys = header_keys(header);
        let mut kept = 0;
        let mut removed = 0u32;
        for index in 0..entries.len() {
            let slot = &mut entries[index];
            if keep(key_str(keys, slot), &mut slot.value) {
                entries.swap(kept, index);
                kept += 1;
            } else {
                removed = removed.saturating_add(slot.len);
            }
        }
        header.start = header.start.saturating_add(removed);
        self.slots.truncate(kept + 1);
        self.compact_if_sparse();
    }

    /// The entries as owned `(key, value)` pairs, in key order.
    pub(super) fn into_pairs(self) -> impl Iterator<Item = (String, Value)> {
        let mut slots = self.slots.into_iter();
        let keys = match slots.next() {
            Some(Slot {
                value: Value::String(keys),
                ..
            }) => keys,
            _ => String::new(),
        };
        slots.map(move |slot| (key_str(&keys, &slot).to_owned(), slot.value))
    }

    /// Splits into the key text and the entry slots.
    pub(super) fn into_parts(self) -> (String, alloc::vec::IntoIter<Slot>) {
        let mut slots = self.slots.into_iter();
        let keys = match slots.next() {
            Some(Slot {
                value: Value::String(keys),
                ..
            }) => keys,
            _ => String::new(),
        };
        (keys, slots)
    }
}
