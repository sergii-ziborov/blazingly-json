//! The vector tier: the entries in one `Vec`, sorted by key bytes, with every
//! key's text in one shared `String`. Inserts keep it to
//! [`SMALL_MAX`](super::SMALL_MAX) entries; a parse may make it any size.
//!
//! Slot 0 is a header whose value is a `Value::String` holding the text of all
//! keys back to back. Every other slot is one entry: its key is
//! `keys[start..start + len]`, `prefix` caches the key's first bytes as one
//! big-endian machine word (8 bytes on 64-bit targets, 4 on 32-bit), and
//! `value` is the entry's value. A key is therefore never
//! its own allocation, and reading it back as `&str` is a slice of a `String`
//! (two char-boundary checks), not a UTF-8 validation. Keys that differ in
//! their first bytes compare as one integer comparison of the cached prefixes;
//! keys that share them (`customer_id`, `customer_name`) are found by
//! binary search inside the run of equal prefixes, comparing the bytes after
//! the prefix.
//!
//! The header's `start` counts the bytes of key text left behind by removed
//! entries; the text is rewritten once they outweigh the live keys. The
//! header's `prefix` is the number of changes in place that a parsed map of
//! more than [`SMALL_MAX`](super::SMALL_MAX) entries may still make before it
//! moves to the tree (see [`BIG_CHANGES`]).
//!
//! An empty map has no header and no allocation.
use alloc::collections::BTreeMap;
use core::cmp::Ordering;
use core::mem;

use crate::prelude::*;
use crate::Value;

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

/// The key text is compacted once removed keys have left at least this many
/// bytes, and twice the bytes of the live keys, behind: a map that keeps
/// churning holds at most three times its key text plus this, and pays for
/// one compaction per many removals.
const COMPACT_MIN: usize = 256;

/// A parsed object of more than `SMALL_MAX` entries stays in the vector tier,
/// and this many inserts and removals of its keys are done in place
/// (`Vec::insert`/`remove`, a move of the slots after the key) before the map
/// moves to the tree. One such move costs about as much as a tenth of the
/// move to the tree; a map that keeps changing pays for the tree once.
const BIG_CHANGES: usize = 8;

/// A key text of at least this many bytes is shrunk to fit after a parse
/// when a quarter of it is spare (a parse grows it by doubling).
const TRIM_TEXT_MIN: usize = 1024;

#[derive(Clone)]
pub(super) struct Slot {
    prefix: usize,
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

/// Bytes in a key prefix: one machine word, so that comparing two prefixes
/// is one instruction on every target.
const WORD: usize = mem::size_of::<usize>();

/// The first [`WORD`] bytes of a key as a big-endian word, zero-padded. Two
/// keys whose prefixes differ compare as their prefixes do; equal prefixes
/// need the full comparison. A key of at most [`WORD`] bytes is equal to
/// another of the same length exactly when the prefixes are equal.
#[inline]
fn prefix(key: &[u8]) -> usize {
    if let Some(head) = key.first_chunk::<WORD>() {
        return usize::from_be_bytes(*head);
    }
    let mut word = [0u8; WORD];
    for (to, from) in word.iter_mut().zip(key) {
        *to = *from;
    }
    usize::from_be_bytes(word)
}

/// The prefix of the key of `slot` after its first `common` bytes.
#[inline]
fn skip_prefix(keys: &[u8], slot: &Slot, common: usize) -> usize {
    prefix_at(
        keys,
        slot.start as usize + common,
        (slot.len as usize).saturating_sub(common),
    )
}

/// [`prefix`] of `keys[start..start + len]`, read as one word when the text
/// has [`WORD`] bytes from `start`.
#[inline]
fn prefix_at(keys: &[u8], start: usize, len: usize) -> usize {
    match keys.get(start..).and_then(<[u8]>::first_chunk::<WORD>) {
        Some(head) if len >= WORD => usize::from_be_bytes(*head),
        // The bytes after the key belong to other keys: mask them off.
        Some(head) => usize::from_be_bytes(*head) & !(usize::MAX >> (8 * len)),
        None => prefix(keys.get(start..start + len).unwrap_or_default()),
    }
}

/// The number of leading bytes `a` and `b` share.
fn common_len(a: &[u8], b: &[u8]) -> usize {
    let mut shared = 0;
    for (x, y) in a.chunks_exact(WORD).zip(b.chunks_exact(WORD)) {
        let (Some(x), Some(y)) = (x.first_chunk::<WORD>(), y.first_chunk::<WORD>()) else {
            break;
        };
        let diff = usize::from_be_bytes(*x) ^ usize::from_be_bytes(*y);
        if diff != 0 {
            return shared + diff.leading_zeros() as usize / 8;
        }
        shared += WORD;
    }
    let rest = a.get(shared..).unwrap_or_default().iter();
    shared
        + rest
            .zip(b.get(shared..).unwrap_or_default())
            .take_while(|(x, y)| x == y)
            .count()
}

/// Orders the key of `slot` against `key`, given that their prefixes are
/// equal and that both keys start with the map's `common` head (`common`
/// bytes shared by every key), which the prefixes skip.
///
/// Of two keys with equal prefixes, one whose bytes after the head number at
/// most [`WORD`] is a prefix of the other (the zero padding matched real zero
/// bytes), so their lengths order them; two longer keys agree in the
/// [`WORD`] bytes after the head, so only the bytes after those are compared.
#[inline]
fn tie(keys: &[u8], slot: &Slot, key: &[u8], common: usize) -> Ordering {
    let tail = (slot.len as usize).saturating_sub(common);
    let key_tail = key.len().saturating_sub(common);
    if tail <= WORD || key_tail <= WORD {
        tail.cmp(&key_tail)
    } else {
        let skip = common + WORD;
        let tail = key_bytes(keys, slot).get(skip..).unwrap_or_default();
        tail.cmp(key.get(skip..).unwrap_or_default())
    }
}

/// Orders the key of `slot` against `key`, whose prefix is `key_prefix`.
#[inline]
fn compare(keys: &[u8], slot: &Slot, key: &[u8], key_prefix: usize, common: usize) -> Ordering {
    slot.prefix
        .cmp(&key_prefix)
        .then_with(|| tie(keys, slot, key, common))
}

/// Orders the keys of two slots; see [`compare`].
#[inline]
fn order(keys: &[u8], a: &Slot, b: &Slot, common: usize) -> Ordering {
    compare(keys, a, key_bytes(keys, b), b.prefix, common)
}

/// `Ok(index)` of `key` in the sorted `entries`, or `Err(index)` where it
/// would be inserted. `key` starts with the `common` head of the entries, and
/// `key_prefix` is its prefix after it.
///
/// Up to [`ORDERED_SCAN_MAX`] entries: walk the prefixes to the first one not
/// smaller. If it differs, the key is not there. If it is equal, the key is in
/// the run of equal prefixes, which a binary search then narrows, so keys that
/// share bytes beyond the head cost about `log n` comparisons of their tails.
#[inline]
fn find(
    keys: &[u8],
    entries: &[Slot],
    key: &[u8],
    key_prefix: usize,
    common: usize,
) -> Result<usize, usize> {
    if entries.len() > ORDERED_SCAN_MAX {
        return entries.binary_search_by(|slot| compare(keys, slot, key, key_prefix, common));
    }
    for (index, slot) in entries.iter().enumerate() {
        if slot.prefix < key_prefix {
            continue;
        }
        if slot.prefix > key_prefix {
            return Err(index);
        }
        return match tie(keys, slot, key, common) {
            Ordering::Equal => Ok(index),
            Ordering::Greater => Err(index),
            Ordering::Less => {
                let rest = entries.get(index + 1..).unwrap_or_default();
                match rest.binary_search_by(|slot| compare(keys, slot, key, key_prefix, common)) {
                    Ok(found) => Ok(index + 1 + found),
                    Err(at) => Err(index + 1 + at),
                }
            }
        };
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
#[cfg(target_pointer_width = "64")]
#[inline]
pub(super) fn fits(text_len: usize, key_len: usize) -> bool {
    text_len
        .checked_add(key_len)
        .is_some_and(|end| u32::try_from(end).is_ok())
}

/// Whether `key` can be appended to `keys` with offsets that fit in `u32`:
/// always, on a target whose addresses are 32 bits or less. The key text and
/// the key are each at most `isize::MAX` bytes, so the sum fits in `usize`,
/// and `usize` fits in `u32`. The tree fallback of a parse
/// ([`ObjectBuilder`](super::ObjectBuilder)) then compiles to nothing.
#[cfg(not(target_pointer_width = "64"))]
#[inline]
pub(super) const fn fits(_text_len: usize, _key_len: usize) -> bool {
    true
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
        self.search(key).ok()
    }

    /// The number of leading bytes every key has in common, which the slots'
    /// prefixes skip: the header's `len`.
    #[inline]
    fn common(&self) -> usize {
        self.slots.first().map_or(0, |header| header.len as usize)
    }

    /// Whether `key` starts with the first `common` bytes of the first key.
    fn has_head(&self, key: &[u8], common: usize) -> bool {
        let (keys, entries) = self.parts();
        entries.first().is_some_and(|first| {
            key_bytes(keys.as_bytes(), first).get(..common) == key.get(..common)
        })
    }

    /// `Ok(index)` of the entry whose key is `key`, or `Err(index)` where it
    /// would be inserted.
    #[inline]
    pub(super) fn search(&self, key: &[u8]) -> Result<usize, usize> {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        let common = self.common();
        if common == 0 {
            return find(keys, entries, key, prefix(key), 0);
        }
        let Some(first) = entries.first() else {
            return Err(0);
        };
        let head = key_bytes(keys, first).get(..common).unwrap_or_default();
        match key.get(..common) {
            Some(start) if start == head => find(
                keys,
                entries,
                key,
                prefix(key.get(common..).unwrap_or_default()),
                common,
            ),
            // Not the head every key has: before all of them or after.
            _ if key < head => Err(0),
            _ => Err(entries.len()),
        }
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

    /// How many more changes in place a parsed map of more than `SMALL_MAX`
    /// entries may make; see [`BIG_CHANGES`]. Kept in the header's unused
    /// `prefix`.
    #[inline]
    fn changes_left(&self) -> usize {
        self.slots.first().map_or(0, |header| header.prefix)
    }

    /// Records a change in place of a map that is past `SMALL_MAX` entries.
    #[inline]
    fn spend_change(&mut self) {
        if let Some(header) = self.slots.first_mut() {
            header.prefix = header.prefix.saturating_sub(1);
        }
    }

    /// Whether a new key of `key_len` bytes can be added without leaving the
    /// small tier: the map is below `SMALL_MAX`, or it is a parsed map that
    /// still has changes in place to spend.
    #[inline]
    pub(super) fn has_room(&self, key_len: usize) -> bool {
        (self.len() < super::SMALL_MAX || self.changes_left() > 0)
            && fits(self.key_text_len(), key_len)
    }

    /// Whether an entry can be removed without leaving the small tier; see
    /// [`Small::has_room`].
    #[inline]
    pub(super) fn can_remove(&self) -> bool {
        self.len() <= super::SMALL_MAX || self.changes_left() > 0
    }

    /// Inserts a new entry at `index` (from [`Small::search`]). The caller has
    /// checked [`Small::has_room`].
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn insert_at(&mut self, index: usize, key: &str, value: Value) -> &mut Value {
        let past_max = self.len() >= super::SMALL_MAX;
        // A key between two entries has their common head; one at an end may
        // not, or may share more. The head is worked out again after an insert
        // at an end that does not start with it, and as the map doubles (it
        // cannot grow longer without an insert at an end; this catches it
        // without a comparison per insert).
        let at_end = index == 0 || index == self.len();
        let common = self.common();
        let refresh = at_end
            && ((self.len() + 1).is_power_of_two()
                || (common > 0 && !self.has_head(key.as_bytes(), common)));
        let (keys, _) = self.text_mut(INSERT_FIRST);
        let start = keys.len();
        keys.push_str(key);
        let slot = Slot {
            prefix: prefix(key.as_bytes().get(common..).unwrap_or_default()),
            // `has_room` checked that the offsets fit.
            start: start as u32,
            len: key.len() as u32,
            value,
        };
        self.reserve_one();
        self.slots.insert(index + 1, slot);
        if past_max {
            self.spend_change();
        }
        if refresh {
            self.refresh_common();
        }
        &mut self.slots[index + 1].value
    }

    /// The entries of `pairs`, in their order, each key copied into one key
    /// text of `key_bytes` bytes (their total length, which fits `u32`
    /// offsets). [`Small::sort_dedup`] must run before the map is used.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn from_pairs(pairs: Vec<(String, Value)>, key_bytes: usize) -> Self {
        if pairs.is_empty() {
            return Self::new();
        }
        let mut text = String::with_capacity(key_bytes);
        let mut slots = Vec::with_capacity(pairs.len() + 1);
        slots.push(header(0));
        for (key, value) in pairs {
            slots.push(Slot {
                prefix: prefix(key.as_bytes()),
                start: text.len() as u32,
                len: key.len() as u32,
                value,
            });
            text.push_str(&key);
        }
        if let Some(first) = slots.first_mut() {
            first.value = Value::String(text);
        }
        Self { slots }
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
    /// (a key seed put it there). A parse has no size limit: the slots grow
    /// by doubling, and [`Small::trim`] gives back the spare room.
    ///
    /// A key equal to the one pushed just before it (the key text just
    /// appended is then dropped again) replaces its value at once: an object
    /// that repeats one key holds one entry, not one per repeat.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn push_span(&mut self, start: usize, len: usize, value: Value) {
        let word = prefix_at(self.parts().0.as_bytes(), start, len);
        if let Some(value) = self.replace_last(start, len, word, value) {
            // Offsets were checked by `fits` when the key text was appended.
            self.slots.push(Slot {
                prefix: word,
                start: start as u32,
                len: len as u32,
                value,
            });
        }
    }

    /// If the key at `keys[start..start + len]`, the last text appended, is the
    /// key of the last entry, drops that text, puts `value` in the entry
    /// and returns `None`; otherwise gives `value` back.
    #[inline]
    fn replace_last(
        &mut self,
        start: usize,
        len: usize,
        word: usize,
        value: Value,
    ) -> Option<Value> {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return Some(value);
        };
        let Value::String(keys) = &mut header.value else {
            return Some(value);
        };
        match entries.last_mut() {
            Some(last)
                if last.prefix == word
                    && last.len as usize == len
                    && start + len == keys.len()
                    && (len <= WORD
                        || keys
                            .as_bytes()
                            .get(start..)
                            .is_some_and(|new| key_bytes(keys.as_bytes(), last) == new)) =>
            {
                keys.truncate(start);
                last.value = value;
                None
            }
            _ => Some(value),
        }
    }

    /// Makes room for one more entry, growing by doubling but never past
    /// what the small tier holds (a parsed map past it grows by one: it
    /// changes in place only a few times).
    #[inline]
    fn reserve_one(&mut self) {
        let capacity = self.slots.capacity();
        if self.slots.len() == capacity {
            let room = capacity
                .min((super::SMALL_MAX + 1).saturating_sub(capacity))
                .max(1);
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
        let past_max = self.len() > super::SMALL_MAX;
        let slot = self.slots.remove(index + 1);
        if past_max {
            self.spend_change();
        }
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
                header.len = 0;
            } else if garbage >= COMPACT_MIN && garbage > 2 * text.saturating_sub(garbage) {
                self.compact(true);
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

    /// Rewrites the key text with only the keys of the entries, into a new
    /// buffer: of the old capacity if `keep_capacity` (so the appends that
    /// follow do not reallocate), else of exactly their length. One pass, no
    /// sort and no UTF-8 check.
    // Offsets fit in u32: the new text is no longer than the old one.
    #[allow(clippy::cast_possible_truncation)]
    fn compact(&mut self, keep_capacity: bool) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let Value::String(keys) = &mut header.value else {
            return;
        };
        let capacity = if keep_capacity {
            keys.capacity()
        } else {
            entries.iter().map(|slot| slot.len as usize).sum()
        };
        let mut text = String::with_capacity(capacity);
        for slot in entries.iter_mut() {
            let key = key_str(keys, slot);
            slot.start = text.len() as u32;
            text.push_str(key);
        }
        *keys = text;
        header.start = 0;
    }

    /// Sorts the entries by key and drops repeated keys: of a repeated key the
    /// value pushed last is kept. The entries are ordered through an array of
    /// `(prefix, index)` pairs, so the sort compares words held in the array
    /// itself and reads a slot only for two equal prefixes, and moves words,
    /// not slots; then each slot moves once. Up to
    /// [`SMALL_MAX`](super::SMALL_MAX) entries the array is on the stack and
    /// the sort is a binary insertion sort; a larger object (only a parse
    /// builds one) allocates the array and sorts it with `sort_unstable_by`,
    /// `O(n log n)` and quick on input that is already in order. Key text left
    /// by repeated keys is compacted away.
    pub(super) fn sort_dedup(&mut self) {
        self.presort_common();
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let common = header.len as usize;
        let keys = header_keys(header).as_bytes();
        let count = entries.len();
        // Of two equal keys the one pushed first sorts first.
        let by = |a: &(usize, usize), b: &(usize, usize)| {
            a.0.cmp(&b.0)
                .then_with(|| tie(keys, &entries[a.1], key_bytes(keys, &entries[b.1]), common))
                .then_with(|| a.1.cmp(&b.1))
        };
        let mut stack = [(0usize, 0usize); super::SMALL_MAX];
        let mut heap = Vec::new();
        let mut moves = false;
        let pairs: &mut [(usize, usize)] = if let Some(pairs) = stack.get_mut(..count) {
            for (index, (pair, slot)) in pairs.iter_mut().zip(entries.iter()).enumerate() {
                *pair = (slot.prefix, index);
            }
            // Insert each pair after the ones not greater: one comparison when
            // it is already in place, else a binary search for its place.
            for next in 1..count {
                let item = pairs[next];
                if by(&pairs[next - 1], &item) == Ordering::Less {
                    continue;
                }
                let at =
                    pairs[..next - 1].partition_point(|other| by(other, &item) == Ordering::Less);
                pairs.copy_within(at..next, at + 1);
                pairs[at] = item;
                moves = true;
            }
            pairs
        } else {
            heap.extend(
                entries
                    .iter()
                    .enumerate()
                    .map(|(index, slot)| (slot.prefix, index)),
            );
            if !heap
                .windows(2)
                .all(|pair| by(&pair[0], &pair[1]) == Ordering::Less)
            {
                heap.sort_unstable_by(by);
                moves = true;
            }
            &mut heap
        };
        if moves {
            // Gather in place: entry `at` takes entry `pairs[at].1`, one cycle
            // of the permutation at a time; a done position is marked MAX.
            for first in 0..count {
                let mut at = first;
                while pairs[at].1 != usize::MAX {
                    let from = pairs[at].1;
                    pairs[at].1 = usize::MAX;
                    if from == first {
                        break;
                    }
                    entries.swap(at, from);
                    at = from;
                }
            }
        }
        // Of a run of equal keys keep the last value, in the first slot; the
        // other slots go to the back.
        let mut kept = 0;
        for index in 0..count {
            if kept > 0
                && order(keys, &entries[kept - 1], &entries[index], common) == Ordering::Equal
            {
                let (before, after) = entries.split_at_mut(index);
                mem::swap(&mut before[kept - 1].value, &mut after[0].value);
            } else {
                if kept != index {
                    entries.swap(kept, index);
                }
                kept += 1;
            }
        }
        if kept < count {
            self.slots.truncate(kept + 1);
            // The text of the dropped keys is garbage nothing else would
            // collect: a parse of an object that repeats a key must not keep
            // it all.
            self.compact(false);
        }
    }

    /// Before the entries are sorted: if the first, middle and last of them
    /// have the same prefix (keys such as `customer_id`, `customer_name`),
    /// finds the head all keys share and makes the prefixes skip it, so the
    /// sort compares words that differ instead of the bytes after them.
    #[allow(clippy::cast_possible_truncation)]
    fn presort_common(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let count = entries.len();
        let (Some(first), Some(middle), Some(last)) =
            (entries.first(), entries.get(count / 2), entries.last())
        else {
            return;
        };
        if count < 3 || first.prefix != middle.prefix || first.prefix != last.prefix {
            return;
        }
        let Value::String(text) = &header.value else {
            return;
        };
        let keys = text.as_bytes();
        let head = key_bytes(keys, first);
        let mut common = head.len();
        for slot in entries.iter() {
            common = common_len(
                head.get(..common).unwrap_or_default(),
                key_bytes(keys, slot),
            );
            if common == 0 {
                return;
            }
        }
        header.len = common as u32;
        for slot in entries.iter_mut() {
            slot.prefix = skip_prefix(keys, slot, common);
        }
    }

    /// Works out the head every key shares, from the first and last entry
    /// (sorted, so the bytes they share are shared by all), and rewrites the
    /// prefixes if it changed. A head found earlier stays valid when entries
    /// are removed, only shorter than it could be.
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn refresh_common(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let Value::String(text) = &header.value else {
            return;
        };
        let keys = text.as_bytes();
        let common = match (entries.first(), entries.last()) {
            (Some(first), Some(last)) if entries.len() > 1 => {
                common_len(key_bytes(keys, first), key_bytes(keys, last))
            }
            _ => 0,
        };
        if common as u32 != header.len {
            header.len = common as u32;
            for slot in entries.iter_mut() {
                slot.prefix = skip_prefix(keys, slot, common);
            }
        }
    }

    /// Finishes a parse or a collect: sorts, drops repeated keys, gives back
    /// the room a parse grew past the entries, and lets a map of more than
    /// `SMALL_MAX` entries change in place a few times ([`BIG_CHANGES`]).
    pub(super) fn finish_parse(&mut self) {
        self.sort_dedup();
        self.refresh_common();
        self.trim();
        if self.len() > super::SMALL_MAX {
            if let Some(header) = self.slots.first_mut() {
                header.prefix = BIG_CHANGES;
            }
        }
    }

    /// Gives back slot room a parse grew past the entries, when it is worth a
    /// reallocation (a quarter of the slots, and at least four). A parse
    /// doubles the slots, so a finished object would otherwise hold up to
    /// half again its size. The same for a big key text.
    pub(super) fn trim(&mut self) {
        let spare = self.slots.capacity() - self.slots.len();
        if spare >= 4 && spare * 4 >= self.slots.capacity() {
            self.slots.shrink_to_fit();
        }
        if let Some(Value::String(keys)) = self.slots.first_mut().map(|header| &mut header.value) {
            let spare = keys.capacity() - keys.len();
            if keys.capacity() >= TRIM_TEXT_MIN && spare * 4 >= keys.capacity() {
                keys.shrink_to_fit();
            }
        }
    }
    /// Whether the entries are sorted with no repeated key.
    #[cfg(test)]
    pub(super) fn is_strictly_sorted(&self) -> bool {
        let (keys, entries) = self.parts();
        let keys = keys.as_bytes();
        let common = self.common();
        entries
            .windows(2)
            .all(|pair| key_bytes(keys, &pair[0]) < key_bytes(keys, &pair[1]))
            && entries.iter().all(|slot| {
                key_bytes(keys, slot).starts_with(
                    key_bytes(keys, &entries[0])
                        .get(..common)
                        .unwrap_or_default(),
                ) && slot.prefix == skip_prefix(keys, slot, common)
            })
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
            self.compact(true);
            if kept == 0 {
                self.slots[0].len = 0;
            }
        }
    }

    /// The entries of a sorted map with no repeated key in a tree, built in
    /// one pass (`BTreeMap`'s bulk build: sorted input, no search per key).
    pub(super) fn into_sorted_tree(self) -> BTreeMap<String, Value> {
        self.into_pairs().collect()
    }

    /// The entries in a tree, inserted in slot order (so of a repeated key,
    /// unsorted after a parse, the last value is kept).
    #[cfg_attr(not(target_pointer_width = "64"), allow(dead_code))]
    pub(super) fn into_tree(self) -> BTreeMap<String, Value> {
        let mut tree = BTreeMap::new();
        for (key, value) in self.into_pairs() {
            tree.insert(key, value);
        }
        tree
    }

    /// The entries as owned `(key, value)` pairs, in slot order.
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
