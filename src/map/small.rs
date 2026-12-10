//! The small tier: up to [`SMALL_MAX`](super::SMALL_MAX) entries in one `Vec`,
//! sorted by key bytes, with every key's text in one shared `String`.
//!
//! Slot 0 is a header whose value is a `Value::String` holding the text of all
//! keys back to back. Every other slot is one entry: its key is
//! `keys[start..start + len]`, `prefix` caches the key's first 8 bytes as a
//! big-endian word, and `value` is the entry's value. A key is therefore never
//! its own allocation, and reading it back as `&str` is a slice of a `String`
//! (two char-boundary checks), not a UTF-8 validation. Most comparisons are
//! one integer comparison of the cached prefixes.
//!
//! The header's `start` counts the bytes of key text left behind by removed
//! entries; the text is rewritten once they outweigh the live keys.
//!
//! An empty map has no header and no allocation.
use core::cmp::Ordering;
use core::mem;

use crate::prelude::*;
use crate::Value;

/// Up to this many entries a lookup tests each entry for equality on its
/// length and prefix, a pass the branch predictor learns.
const EQUALITY_SCAN_MAX: usize = 8;
/// Up to this many entries a lookup or insert walks the sorted entries from
/// the front, stopping at the first key not smaller; above it, a binary
/// search. The walk reads the slots in address order, which the hardware
/// prefetches; a binary search over slots spread across cache lines waits on
/// each one.
const ORDERED_SCAN_MAX: usize = 64;
/// Room made when a parse adds the first key (slots with the header, key
/// bytes); most objects fit, and memory stays below a `BTreeMap` leaf.
const PARSE_FIRST: (usize, usize) = (8, 64);
/// Room made when `insert` adds the first key: a `BTreeMap` leaf's worth.
const INSERT_FIRST: (usize, usize) = (12, 128);

/// Removed keys leave at least this many bytes of key text behind before the
/// text is compacted.
const COMPACT_MIN: usize = 128;

#[derive(Clone)]
pub(super) struct Slot {
    prefix: u64,
    start: u32,
    len: u32,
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

/// The first 8 bytes of a key as a big-endian word, zero-padded. Two keys
/// whose prefixes differ compare as their prefixes do; equal prefixes need
/// the full comparison. A key of at most 8 bytes is equal to another of the
/// same length exactly when the prefixes are equal.
#[inline]
fn prefix(key: &[u8]) -> u64 {
    if let Some(head) = key.first_chunk::<8>() {
        return u64::from_be_bytes(*head);
    }
    let mut word = [0u8; 8];
    word[..key.len()].copy_from_slice(key);
    u64::from_be_bytes(word)
}

/// [`prefix`] of `keys[start..start + len]`, read as one word when the text
/// has 8 bytes from `start`.
#[inline]
fn prefix_at(keys: &[u8], start: usize, len: usize) -> u64 {
    match keys.get(start..).and_then(<[u8]>::first_chunk::<8>) {
        Some(head) if len >= 8 => u64::from_be_bytes(*head),
        // The bytes after the key belong to other keys: mask them off.
        Some(head) => u64::from_be_bytes(*head) & !(u64::MAX >> (8 * len)),
        None => prefix(keys.get(start..start + len).unwrap_or_default()),
    }
}

/// Orders the key of `slot` against `key`, whose prefix is `key_prefix`.
///
/// Of two keys with equal prefixes, one of at most 8 bytes is a prefix of
/// the other (the zero padding matched real zero bytes), so their lengths
/// order them; only two longer keys need their bytes compared.
#[inline]
fn compare(keys: &[u8], slot: &Slot, key: &[u8], key_prefix: u64) -> Ordering {
    slot.prefix.cmp(&key_prefix).then_with(|| {
        if slot.len as usize <= 8 || key.len() <= 8 {
            (slot.len as usize).cmp(&key.len())
        } else {
            key_bytes(keys, slot).cmp(key)
        }
    })
}

/// Orders the keys of two slots; see [`compare`].
#[inline]
fn order(keys: &[u8], a: &Slot, b: &Slot) -> Ordering {
    a.prefix.cmp(&b.prefix).then_with(|| {
        if a.len <= 8 || b.len <= 8 {
            a.len.cmp(&b.len)
        } else {
            key_bytes(keys, a).cmp(key_bytes(keys, b))
        }
    })
}

/// `Ok(index)` of `key` in the sorted `entries`, or `Err(index)` where it
/// would be inserted.
#[inline]
fn find(keys: &[u8], entries: &[Slot], key: &[u8], key_prefix: u64) -> Result<usize, usize> {
    if entries.len() > ORDERED_SCAN_MAX {
        return entries.binary_search_by(|slot| compare(keys, slot, key, key_prefix));
    }
    for (index, slot) in entries.iter().enumerate() {
        if slot.prefix < key_prefix {
            continue;
        }
        if slot.prefix > key_prefix {
            return Err(index);
        }
        match compare(keys, slot, key, key_prefix) {
            Ordering::Less => {}
            Ordering::Equal => return Ok(index),
            Ordering::Greater => return Err(index),
        }
    }
    Err(entries.len())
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

fn header(key_bytes: usize) -> Slot {
    Slot {
        prefix: 0,
        start: 0,
        len: 0,
        value: Value::String(String::with_capacity(key_bytes)),
    }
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
        slots.push(header(key_bytes));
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

    /// The key text mutably, and the entries; creates the header, with
    /// `first` as the room to make, if there is none.
    fn text_mut(&mut self, first: (usize, usize)) -> (&mut String, &mut [Slot]) {
        if self.slots.is_empty() {
            self.slots.reserve_exact(first.0);
            self.slots.push(header(first.1));
        }
        let (header, entries) = self
            .slots
            .split_first_mut()
            .unwrap_or_else(|| unreachable!("the header was just created"));
        if !matches!(header.value, Value::String(_)) {
            header.value = Value::String(String::new());
        }
        match &mut header.value {
            Value::String(keys) => (keys, entries),
            _ => unreachable!("the header holds the key text"),
        }
    }

    /// Bytes of key text.
    #[inline]
    pub(super) fn key_text_len(&self) -> usize {
        self.parts().0.len()
    }

    /// Index of the entry whose key is `key`.
    #[inline]
    pub(super) fn index_of(&self, key: &[u8]) -> Option<usize> {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        let key_prefix = prefix(key);
        if entries.len() <= EQUALITY_SCAN_MAX {
            // Prefix and length first: a key of at most 8 bytes needs nothing
            // more, a longer one compares its bytes only on a prefix match.
            entries.iter().position(|slot| {
                slot.prefix == key_prefix
                    && slot.len as usize == key.len()
                    && (key.len() <= 8 || key_bytes(keys, slot) == key)
            })
        } else {
            find(keys, entries, key, key_prefix).ok()
        }
    }

    /// `Ok(index)` of the entry whose key is `key`, or `Err(index)` where it
    /// would be inserted.
    #[inline]
    pub(super) fn search(&self, key: &[u8]) -> Result<usize, usize> {
        let (keys, entries) = self.parts();
        find(keys.as_bytes(), entries, key, prefix(key))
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
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn insert_at(&mut self, index: usize, key: &str, value: Value) -> &mut Value {
        let (keys, _) = self.text_mut(INSERT_FIRST);
        let start = keys.len();
        keys.push_str(key);
        let slot = Slot {
            prefix: prefix(key.as_bytes()),
            // `has_room` checked that the offsets fit.
            start: start as u32,
            len: key.len() as u32,
            value,
        };
        self.reserve_one();
        self.slots.insert(index + 1, slot);
        &mut self.slots[index + 1].value
    }

    /// Appends an entry without keeping the order; [`Small::sort_dedup`] must
    /// run before the map is used. Gives the value back, and adds nothing,
    /// when the key text would outgrow `u32` offsets.
    pub(super) fn push_unsorted(&mut self, key: &str, value: Value) -> Result<(), Value> {
        let (keys, _) = self.text_mut(PARSE_FIRST);
        if !fits(keys.len(), key.len()) {
            return Err(value);
        }
        let start = keys.len();
        keys.push_str(key);
        self.push_span(start, key.len(), value);
        Ok(())
    }

    /// Appends an entry whose key is already at `keys[start..start + len]`
    /// (a key seed put it there).
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn push_span(&mut self, start: usize, len: usize, value: Value) {
        let word = prefix_at(self.parts().0.as_bytes(), start, len);
        // Offsets were checked by `fits` when the key text was appended.
        self.reserve_one();
        self.slots.push(Slot {
            prefix: word,
            start: start as u32,
            len: len as u32,
            value,
        });
    }

    /// Makes room for one more entry, growing by doubling but never past
    /// what the small tier can hold.
    #[inline]
    fn reserve_one(&mut self) {
        let capacity = self.slots.capacity();
        if self.slots.len() == capacity {
            let room = capacity.min(super::SMALL_MAX + 1 - capacity).max(1);
            self.slots.reserve_exact(room);
        }
    }

    /// The key text, for a key seed to append to; created if missing.
    pub(super) fn key_text(&mut self) -> &mut String {
        self.text_mut(PARSE_FIRST).0
    }

    /// Removes the entry at `index`. Its key text stays behind as garbage,
    /// counted in the header, until the garbage outweighs the live keys.
    fn unlink(&mut self, index: usize) -> Slot {
        let slot = self.slots.remove(index + 1);
        let empty = self.slots.len() == 1;
        if let Some(header) = self.slots.first_mut() {
            header.start = header.start.saturating_add(slot.len);
            let garbage = header.start as usize;
            let text = header_keys(header).len();
            if empty {
                // The map is empty: keep the buffers, drop the text.
                if let Value::String(keys) = &mut header.value {
                    keys.clear();
                }
                header.start = 0;
            } else if garbage >= COMPACT_MIN && 2 * garbage > text {
                self.compact();
            }
        }
        slot
    }

    /// Removes the entry at `index` and returns its value.
    pub(super) fn remove_value(&mut self, index: usize) -> Value {
        self.unlink(index).value
    }

    /// Removes the entry at `index` and returns its key and value.
    pub(super) fn remove_entry(&mut self, index: usize) -> (String, Value) {
        let key = self.entry(index).0.to_owned();
        (key, self.unlink(index).value)
    }

    /// Rewrites the key text with only the keys of the entries, in place:
    /// the live keys slide down over the garbage in address order, and the
    /// buffer keeps its capacity, so the appends that follow do not
    /// reallocate.
    fn compact(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let Value::String(keys) = &mut header.value else {
            return;
        };
        let mut by_start = [0u8; super::SMALL_MAX + 1];
        let Some(by_start) = by_start.get_mut(..entries.len()) else {
            return;
        };
        for (index, place) in by_start.iter_mut().enumerate() {
            // At most SMALL_MAX entries, which fits in a byte.
            *place = index as u8;
        }
        by_start.sort_unstable_by_key(|&index| entries[index as usize].start);
        let mut bytes = mem::take(keys).into_bytes();
        let mut end = 0u32;
        for &index in by_start.iter() {
            let slot = &mut entries[index as usize];
            let (start, len) = (slot.start as usize, slot.len as usize);
            bytes.copy_within(start..start + len, end as usize);
            slot.start = end;
            end += slot.len;
        }
        bytes.truncate(end as usize);
        // Whole keys moved to key boundaries: the text is still UTF-8.
        *keys = String::from_utf8(bytes).unwrap_or_default();
        header.start = 0;
    }
    /// Sorts the entries by key and drops repeated keys: of a repeated key the
    /// value pushed last is kept. The entries are ordered through a stack
    /// array of their indices, so the sort moves bytes, not slots; then each
    /// slot moves once. No allocation.
    pub(super) fn sort_dedup(&mut self) {
        const _: () = assert!(super::SMALL_MAX < 256);
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let keys = header_keys(header).as_bytes();
        if entries
            .windows(2)
            .all(|pair| order(keys, &pair[0], &pair[1]) == Ordering::Less)
        {
            return;
        }
        let count = entries.len();
        let mut buffer = [0u8; super::SMALL_MAX + 1];
        let Some(sorted) = buffer.get_mut(..count) else {
            // Not reached: the small tier holds at most SMALL_MAX entries.
            entries.sort_by(|a, b| order(keys, a, b));
            return;
        };
        for (index, place) in sorted.iter_mut().enumerate() {
            // `count` fits in a byte: checked above.
            *place = index as u8;
        }
        // Stable insertion sort: of equal keys, source order is kept.
        for next in 1..count {
            let item = sorted[next];
            let mut at = next;
            while at > 0
                && order(
                    keys,
                    &entries[sorted[at - 1] as usize],
                    &entries[item as usize],
                ) == Ordering::Greater
            {
                sorted[at] = sorted[at - 1];
                at -= 1;
            }
            sorted[at] = item;
        }
        // Of each run of equal keys keep the last, which came last in the
        // source; the others go to the back.
        let mut kept = [0u8; super::SMALL_MAX + 1];
        let mut dropped = [0u8; super::SMALL_MAX + 1];
        let (mut kept_len, mut dropped_len) = (0, 0);
        for (position, &item) in sorted.iter().enumerate() {
            let repeated = sorted.get(position + 1).is_some_and(|&next| {
                order(keys, &entries[item as usize], &entries[next as usize]) == Ordering::Equal
            });
            if repeated {
                dropped[dropped_len] = item;
                dropped_len += 1;
            } else {
                kept[kept_len] = item;
                kept_len += 1;
            }
        }
        kept[kept_len..count].copy_from_slice(&dropped[..dropped_len]);
        let source = &kept[..count];
        // Gather in place: entry `at` takes entry `source[at]`, one cycle of
        // the permutation at a time.
        let mut done = [false; super::SMALL_MAX + 1];
        for first in 0..count {
            if done[first] {
                continue;
            }
            let mut at = first;
            loop {
                done[at] = true;
                let from = source[at] as usize;
                if from == first {
                    break;
                }
                entries.swap(at, from);
                at = from;
            }
        }
        if dropped_len > 0 {
            let garbage: u32 = entries[kept_len..].iter().map(|slot| slot.len).sum();
            header.start = header.start.saturating_add(garbage);
            self.slots.truncate(kept_len + 1);
        }
    }
    /// Gives back slot room a parse grew past the entries, when it is worth a
    /// reallocation (a quarter of the slots, and at least four). A parse
    /// doubles the slots, so a finished object would otherwise hold up to
    /// half again its size.
    pub(super) fn trim(&mut self) {
        let spare = self.slots.capacity() - self.slots.len();
        if spare >= 4 && spare * 4 >= self.slots.capacity() {
            self.slots.shrink_to_fit();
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
            && entries
                .iter()
                .all(|slot| slot.prefix == prefix(key_bytes(keys, slot)))
    }

    /// Keeps the entries for which `keep` returns `true`.
    pub(super) fn retain<F: FnMut(&str, &mut Value) -> bool>(&mut self, mut keep: F) {
        let (keys, entries) = self.parts_mut();
        let mut kept = 0;
        for index in 0..entries.len() {
            let slot = &mut entries[index];
            if keep(key_str(keys, slot), &mut slot.value) {
                entries.swap(kept, index);
                kept += 1;
            }
        }
        if kept < self.len() {
            self.slots.truncate(kept + 1);
            self.compact();
        }
    }

    /// The entries as owned `(key, value)` pairs, in key order.
    pub(super) fn into_pairs(self) -> impl Iterator<Item = (String, Value)> {
        let (keys, slots) = self.into_parts();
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
