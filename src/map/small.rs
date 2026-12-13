//! The vector tier: the entries in one `Vec`, sorted by key bytes. Inserts
//! keep it to [`SMALL_MAX`](super::SMALL_MAX) entries; a parse may make it any
//! size.
//!
//! Slot 0 is a header whose value is a `Value::String` holding the text of the
//! keys that were copied in (a parse appends every key it reads, so a parsed
//! object costs two allocations, however many keys it has). Every other slot is
//! one entry: its [`Key`] is either a range of that text or an owned `String`
//! (a key given to `insert` or `collect` moves in as it is, with no copy and
//! no free), `prefix` caches a few bytes of the key as one big-endian machine
//! word (on 64-bit targets; see [`PREFIXES`] for 32-bit ones), and `value` is the entry's
//! value. Reading a key back as `&str` is a slice of a `String` (two
//! char-boundary checks) or the owned `String` itself, never a UTF-8
//! validation.
//!
//! The prefix is of the key after the head that every key of the map has in
//! common (`customer_` for `customer_id`, `customer_name`), so keys that share
//! their first bytes still differ in their prefixes. Keys that differ there
//! compare as one integer comparison; the few that do not are found by binary
//! search inside the run of equal prefixes, comparing the bytes after them.
//!
//! The header's key is `Span { start, len }` with a meaning of its own: `start`
//! counts the bytes of key text left behind by removed entries (the text is
//! rewritten once they outweigh the live keys) and `len` is the length of the
//! common head. The header's `prefix` is the number of changes in place that a
//! parsed map of more than [`SMALL_MAX`](super::SMALL_MAX) entries may still
//! make before it moves to the tree (see [`BIG_CHANGES`]).
//!
//! An empty map has no header and no allocation.
use alloc::collections::BTreeMap;
use core::cmp::Ordering;
use core::mem;

use crate::prelude::*;
use crate::Value;

/// Up to this many entries a lookup or insert walks the prefix words from
/// the front, stopping at the first not smaller; above it, [`lower_bound`],
/// a binary search with no branch on the comparison. A walk of more entries
/// mispredicts its exit: at 64 entries the branchless search is 1.8x faster.
const ORDERED_SCAN_MAX: usize = 16;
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

/// A parse doubles the slots up to this many, then grows them by half.
const GROW_BIG: usize = 1024;

/// A key text of at least this many bytes is shrunk to fit after a parse
/// when a quarter of it is spare (a parse grows it by doubling).
const TRIM_TEXT_MIN: usize = 1024;

/// The key of an entry.
#[derive(Clone)]
pub(super) enum Key {
    /// `keys[start..start + len]` of the header's text.
    Span { start: u32, len: u32 },
    /// A key that was given as a `String` and is kept as it is (as a
    /// `Box<str>`, which is two words, not three: a slot is 56 bytes on 64-bit
    /// targets, not 64, and a parsed map of small objects holds that much less).
    Owned(Box<str>),
}

#[derive(Clone)]
pub(super) struct Slot {
    prefix: usize,
    pub(super) key: Key,
    pub(super) value: Value,
}

#[derive(Clone, Default)]
pub(super) struct Small {
    slots: Vec<Slot>,
}

impl Slot {
    /// The header: `text` holds the keys that are ranges.
    fn header(text: String) -> Self {
        Self {
            prefix: 0,
            key: Key::Span { start: 0, len: 0 },
            value: Value::String(text),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match &self.key {
            Key::Span { len, .. } => *len as usize,
            Key::Owned(key) => key.len(),
        }
    }

    /// The header's bytes of garbage key text.
    #[inline]
    fn garbage(&self) -> u32 {
        match &self.key {
            Key::Span { start, .. } => *start,
            Key::Owned(_) => 0,
        }
    }

    /// The header's length of the head every key shares: always 0 on a
    /// target that keeps no head ([`HEAD`]), so the code that skips one
    /// compiles away there.
    #[inline]
    fn common(&self) -> u32 {
        match &self.key {
            Key::Span { len, .. } if HEAD => *len,
            _ => 0,
        }
    }

    /// The entry as an owned key and its value; `keys` is the header's text.
    pub(super) fn into_pair(self, keys: &str) -> (String, Value) {
        let key = match self.key {
            Key::Owned(key) => key.into_string(),
            Key::Span { start, len } => span_str(keys, start, len).to_owned(),
        };
        (key, self.value)
    }
}

#[inline]
pub(super) fn span_str(keys: &str, start: u32, len: u32) -> &str {
    let start = start as usize;
    keys.get(start..start + len as usize).unwrap_or_default()
}

/// The text of `key`, a range of `keys` or an owned string.
#[inline]
pub(super) fn key_of<'k>(keys: &'k str, key: &'k Key) -> &'k str {
    match key {
        Key::Span { start, len } => span_str(keys, *start, *len),
        Key::Owned(key) => key,
    }
}

/// The key of `slot` in `keys`.
#[inline]
pub(super) fn key_str<'k>(keys: &'k str, slot: &'k Slot) -> &'k str {
    key_of(keys, &slot.key)
}

#[inline]
fn key_bytes<'k>(keys: &'k [u8], slot: &'k Slot) -> &'k [u8] {
    match &slot.key {
        Key::Span { start, len } => {
            let start = *start as usize;
            keys.get(start..start + *len as usize).unwrap_or_default()
        }
        Key::Owned(key) => key.as_bytes(),
    }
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
    if !PREFIXES {
        return 0;
    }
    if let Some(head) = key.first_chunk::<WORD>() {
        return usize::from_be_bytes(*head);
    }
    // Fewer than WORD bytes: copy 4, 2 and 1 of them as the length allows
    // (constant sizes, so no call to `memcpy` for a length that varies).
    let mut word = [0u8; WORD];
    let mut at = 0;
    if WORD > 4 {
        if let Some(four) = key.first_chunk::<4>() {
            word[..4].copy_from_slice(four);
            at = 4;
        }
    }
    if let Some(two) = key.get(at..).and_then(<[u8]>::first_chunk::<2>) {
        word[at..at + 2].copy_from_slice(two);
        at += 2;
    }
    if let Some(&one) = key.get(at) {
        word[at] = one;
    }
    usize::from_be_bytes(word)
}

/// The prefix of the key of `slot` after its first `common` bytes.
#[inline]
fn skip_prefix(keys: &[u8], slot: &Slot, common: usize) -> usize {
    prefix(key_bytes(keys, slot).get(common..).unwrap_or_default())
}

/// [`prefix`] of `keys[start..start + len]`, read as one word when the text
/// has [`WORD`] bytes from `start`.
#[inline]
fn prefix_at(keys: &[u8], start: usize, len: usize) -> usize {
    if !PREFIXES {
        return 0;
    }
    match keys.get(start..).and_then(<[u8]>::first_chunk::<WORD>) {
        Some(head) if len >= WORD => usize::from_be_bytes(*head),
        // The bytes after the key belong to other keys: mask them off.
        Some(head) => usize::from_be_bytes(*head) & !(usize::MAX >> (8 * len)),
        None => prefix(keys.get(start..start + len).unwrap_or_default()),
    }
}

/// Whether the map keeps a head, the bytes every key shares, and takes the
/// prefixes after it (see the module docs). Targets with 32-bit pointers,
/// where flash is scarce, keep none: the code that finds, checks and
/// refreshes a head is about 1 KB there. Their keys that share a prefix word
/// are told apart by the binary search over the bytes after it.
const HEAD: bool = PREFIXES;

/// Whether keys are ordered by their prefix words first. Targets with 32-bit
/// pointers compare the key bytes instead (every prefix is 0 there): the
/// code that makes and compares prefixes is a few hundred bytes of flash,
/// and with no cache to miss, reading the key bytes costs them little.
const PREFIXES: bool = cfg!(target_pointer_width = "64");

/// Whether `pairs` is strictly increasing by `by`.
#[cfg(any(test, not(target_pointer_width = "64")))]
#[inline]
fn in_order<T>(pairs: &[T], by: &impl Fn(&T, &T) -> Ordering) -> bool {
    pairs
        .windows(2)
        .all(|pair| by(&pair[0], &pair[1]) == Ordering::Less)
}

/// Sorts `pairs` by `by`, a total order: the standard library sort, which is
/// quick on input that is already in order or reversed.
#[cfg(target_pointer_width = "64")]
fn sort_pairs(
    pairs: &mut [(usize, usize)],
    by: impl Fn(&(usize, usize), &(usize, usize)) -> Ordering,
) {
    pairs.sort_unstable_by(by);
}

/// The sort of [`Small::sort_dedup`] for targets where flash is scarce: one
/// routine for every size, a heap sort after a check that the input is not
/// already in order. Tells whether any item moved.
#[cfg(any(test, not(target_pointer_width = "64")))]
pub(super) fn sort_small<T>(pairs: &mut [T], by: impl Fn(&T, &T) -> Ordering) -> bool {
    if in_order(pairs, &by) {
        return false;
    }
    heap_sort(pairs, by);
    true
}

/// Heap sort: `O(n log n)` in the worst case, no recursion, little code.
#[cfg(any(test, not(target_pointer_width = "64")))]
pub(super) fn heap_sort<T>(items: &mut [T], by: impl Fn(&T, &T) -> Ordering) {
    let sift_down = |items: &mut [T], mut root: usize, end: usize| loop {
        let mut child = 2 * root + 1;
        if child >= end {
            break;
        }
        if child + 1 < end && by(&items[child], &items[child + 1]) == Ordering::Less {
            child += 1;
        }
        if by(&items[root], &items[child]) != Ordering::Less {
            break;
        }
        items.swap(root, child);
        root = child;
    };
    let len = items.len();
    for root in (0..len / 2).rev() {
        sift_down(items, root, len);
    }
    for end in (1..len).rev() {
        items.swap(0, end);
        sift_down(items, 0, end);
    }
}

/// The sort of [`Small::sort_dedup`] where flash is scarce: [`sort_small`] on the
/// slots themselves, with no array of pairs and no allocation. Of two equal
/// keys the one pushed first sorts first: every key these targets sort is a
/// range of the key text (a parse's; `collect` inserts there), appended in
/// the order the keys were pushed, so the start of the range says which.
#[cfg(not(target_pointer_width = "64"))]
fn sort_entries(keys: &[u8], entries: &mut [Slot], common: usize) {
    let pushed = |slot: &Slot| match slot.key {
        Key::Span { start, .. } => start,
        Key::Owned(_) => u32::MAX,
    };
    sort_small(entries, |a, b| {
        order(keys, a, b, common).then_with(|| pushed(a).cmp(&pushed(b)))
    });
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
    let tail = slot.len().saturating_sub(common);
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
    if !PREFIXES {
        return key_bytes(keys, slot).cmp(key);
    }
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
    if !PREFIXES {
        return entries.binary_search_by(|slot| compare(keys, slot, key, key_prefix, common));
    }
    let index = if entries.len() <= ORDERED_SCAN_MAX {
        entries
            .iter()
            .position(|slot| slot.prefix >= key_prefix)
            .unwrap_or(entries.len())
    } else {
        lower_bound(entries, key_prefix)
    };
    match entries.get(index) {
        Some(slot) if slot.prefix == key_prefix => match tie(keys, slot, key, common) {
            Ordering::Equal => Ok(index),
            Ordering::Greater => Err(index),
            Ordering::Less => {
                let rest = entries.get(index + 1..).unwrap_or_default();
                match rest.binary_search_by(|slot| compare(keys, slot, key, key_prefix, common)) {
                    Ok(found) => Ok(index + 1 + found),
                    Err(at) => Err(index + 1 + at),
                }
            }
        },
        _ => Err(index),
    }
}

/// The index of the first of `entries` whose prefix is not below
/// `key_prefix`: a binary search that compares words held in the slots, with
/// no branch on the comparison (the next half is picked by a conditional
/// move), so a lookup waits on `log n` loads and mispredicts no jump.
#[inline]
fn lower_bound(entries: &[Slot], key_prefix: usize) -> usize {
    let mut base = 0;
    let mut size = entries.len();
    while size > 1 {
        let half = size / 2;
        let below = entries
            .get(base + half)
            .is_some_and(|slot| slot.prefix < key_prefix);
        base = if below { base + half } else { base };
        size -= half;
    }
    base + usize::from(
        entries
            .get(base)
            .is_some_and(|slot| slot.prefix < key_prefix),
    )
}

/// Whether `key` starts with the first `common` (at least 1) bytes of `first`,
/// a key of the map. Up to [`WORD`] bytes this is one comparison of prefix
/// words, and up to two words (`x-amz-meta-`) two comparisons of words that
/// overlap, with no call to compare slices.
#[inline]
fn shares_head(first: &[u8], key: &[u8], common: usize) -> bool {
    if key.len() < common {
        return false;
    }
    if common <= WORD {
        (prefix(first) ^ prefix(key)) >> (8 * (WORD - common)) == 0
    } else if common <= 2 * WORD {
        let at = common - WORD;
        match (
            first.first_chunk::<WORD>(),
            key.first_chunk::<WORD>(),
            first.get(at..).and_then(<[u8]>::first_chunk::<WORD>),
            key.get(at..).and_then(<[u8]>::first_chunk::<WORD>),
        ) {
            (Some(a), Some(b), Some(c), Some(d)) => a == b && c == d,
            _ => false,
        }
    } else {
        first.get(..common) == key.get(..common)
    }
}

/// `Ok(index)` of `key` among `entries` (whose keys all start with `common`
/// bytes in common, in `keys`), or `Err(index)` where it would be inserted;
/// and whether `key` starts with that head (if not, it goes before all the
/// entries or after them).
#[inline]
fn probe(keys: &[u8], entries: &[Slot], common: usize, key: &[u8]) -> (Result<usize, usize>, bool) {
    if common == 0 {
        return (find(keys, entries, key, prefix(key), 0), true);
    }
    let Some(first) = entries.first() else {
        return (Err(0), true);
    };
    let head = key_bytes(keys, first);
    if shares_head(head, key, common) {
        let word = prefix(key.get(common..).unwrap_or_default());
        (find(keys, entries, key, word, common), true)
    } else if key < head.get(..common).unwrap_or_default() {
        (Err(0), false)
    } else {
        (Err(entries.len()), false)
    }
}

/// [`probe`] without the head.
#[inline]
fn search_in(keys: &[u8], entries: &[Slot], common: usize, key: &[u8]) -> Result<usize, usize> {
    probe(keys, entries, common, key).0
}
#[inline]
fn header_keys(header: &Slot) -> &str {
    match &header.value {
        Value::String(keys) => keys,
        _ => "",
    }
}

/// The order an object's entries were sorted into, kept for the next object
/// of the same array, which most often has the same keys in the same order.
/// One word: for up to [`Order::MAX`] entries (14, on 64-bit targets only)
/// the source index of each sorted entry in four bits, the number
/// of entries in the four bits below the top one, and the top bit set (0 for
/// no order kept).
///
/// A parsed map keeps its order in its header's `prefix`, which is otherwise
/// the count of changes in place of a map past `SMALL_MAX` entries (never one
/// with an order: see [`Small::changes_left`]); the next object of the array
/// finds it there. The order is only ever a guess: it is used when the keys
/// it puts in place turn out distinct and sorted, which also makes it a
/// permutation of the entries, whatever the word holds.
#[derive(Clone, Copy, Default)]
pub(crate) struct Order(usize);

// The reuse of an order is for 64-bit targets only (see [`Order::KEEPS`]).
#[cfg_attr(not(target_pointer_width = "64"), allow(dead_code))]
impl Order {
    const BITS: usize = usize::BITS as usize;
    const KEPT: usize = 1 << (Self::BITS - 1);
    const MAX: usize = (Self::BITS - 5) / 4;
    /// Only 64-bit targets keep an order: 32-bit ones keep the flash the reuse
    /// would take (about 450 bytes) rather than its speed.
    const KEEPS: bool = cfg!(target_pointer_width = "64");

    /// The number of entries whose order is kept (0 for none).
    pub(super) fn len(self) -> usize {
        if self.0 & Self::KEPT == 0 {
            return 0;
        }
        (self.0 >> (Self::BITS - 5)) & 0xf
    }

    /// The order a header's `prefix` holds, if it holds one.
    fn of_header(header: &Slot) -> Self {
        if header.prefix & Self::KEPT == 0 {
            Self::default()
        } else {
            Self(header.prefix)
        }
    }

    /// Puts the pairs of `entries` into `pairs` in this order and returns
    /// whether each key is then smaller than the next by `less` (so the keys
    /// are distinct and sorted: the order is right for these entries too).
    fn apply(
        self,
        pairs: &mut [(usize, usize)],
        entries: &[Slot],
        less: impl Fn(&(usize, usize), &(usize, usize)) -> bool,
    ) -> bool {
        let count = entries.len();
        if !Self::KEEPS || count < 2 || self.len() != count {
            return false;
        }
        let Some(pairs) = pairs.get_mut(..count) else {
            return false;
        };
        for (at, pair) in pairs.iter_mut().enumerate() {
            let index = (self.0 >> (4 * at)) & 0xf;
            let Some(slot) = entries.get(index) else {
                return false;
            };
            *pair = (slot.prefix, index);
        }
        pairs.windows(2).all(|pair| less(&pair[0], &pair[1]))
    }

    /// The order of `pairs`, sorted, if there are few enough.
    fn of(pairs: &[(usize, usize)]) -> Self {
        let mut order = Self::default();
        if Self::KEEPS && (2..=Self::MAX).contains(&pairs.len()) {
            for (at, pair) in pairs.iter().enumerate() {
                order.0 |= (pair.1 & 0xf) << (4 * at);
            }
            order.0 |= Self::KEPT | (pairs.len() << (Self::BITS - 5));
        }
        order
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
    Slot::header(String::with_capacity(key_bytes))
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

    /// Makes the header if there is none, with room for `first.0` slots and
    /// `first.1` bytes of key text.
    #[inline]
    fn ensure_header(&mut self, first: (usize, usize)) {
        if self.slots.capacity() == 0 {
            self.slots = Vec::with_capacity(first.0);
        }
        if self.slots.is_empty() {
            self.slots.push(header(first.1));
        }
    }

    /// The key text mutably, and the entries; creates the header, with
    /// `first` as the room to make, if there is none.
    fn text_mut(&mut self, first: (usize, usize)) -> (&mut String, &mut [Slot]) {
        self.ensure_header(first);
        match self.slots.split_first_mut() {
            Some((
                Slot {
                    value: Value::String(keys),
                    ..
                },
                entries,
            )) => (keys, entries),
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
        self.slots
            .first()
            .map_or(0, |header| header.common() as usize)
    }

    /// The key text, the entries and the length of their common head, from one
    /// look at the header.
    #[inline]
    fn view(&self) -> (&str, &[Slot], usize) {
        match self.slots.split_first() {
            Some((header, entries)) => (header_keys(header), entries, header.common() as usize),
            None => ("", &[], 0),
        }
    }

    /// The key and the value of the entry whose key is `key`.
    #[inline]
    pub(super) fn get(&self, key: &[u8]) -> Option<(&str, &Value)> {
        let (keys, entries, common) = self.view();
        let slot = entries.get(search_in(keys.as_bytes(), entries, common, key).ok()?)?;
        Some((key_str(keys, slot), &slot.value))
    }

    /// `Ok(index)` of the entry whose key is `key`, or `Err(index)` where it
    /// would be inserted.
    #[inline]
    pub(super) fn search(&self, key: &[u8]) -> Result<usize, usize> {
        let (keys, entries, common) = self.view();
        search_in(keys.as_bytes(), entries, common, key)
    }

    /// [`Small::search`] for a key about to be inserted: if the key does not
    /// start with the head every key has, the head is shortened to what it
    /// shares with it first.
    #[inline]
    pub(super) fn search_insert(&mut self, key: &[u8]) -> Result<usize, usize> {
        let (keys, entries, common) = self.view();
        let (found, shares) = probe(keys.as_bytes(), entries, common, key);
        if shares {
            return found;
        }
        self.shorten_head(key);
        self.search(key)
    }

    /// Shortens the head of the keys to what they share with `key`, and the
    /// prefixes to match.
    #[cold]
    #[allow(clippy::cast_possible_truncation)]
    fn shorten_head(&mut self, key: &[u8]) {
        let Some((header, entries)) = self.slots.split_first_mut().filter(|_| HEAD) else {
            return;
        };
        let Value::String(text) = &header.value else {
            return;
        };
        let keys = text.as_bytes();
        let Some(first) = entries.first() else {
            return;
        };
        let common = common_len(key_bytes(keys, first), key).min(header.common() as usize);
        header.key = Key::Span {
            start: header.garbage(),
            len: common as u32,
        };
        for slot in entries.iter_mut() {
            slot.prefix = skip_prefix(keys, slot, common);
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
    /// `prefix`, unless that holds an [`Order`] (a map of a few entries).
    #[inline]
    fn changes_left(&self) -> usize {
        self.slots.first().map_or(0, |header| {
            if !Order::KEEPS || header.prefix & Order::KEPT == 0 {
                header.prefix
            } else {
                0
            }
        })
    }

    /// Records a change in place of a map that is past `SMALL_MAX` entries.
    #[inline]
    fn spend_change(&mut self) {
        if let Some(header) = self.slots.first_mut() {
            if !Order::KEEPS || header.prefix & Order::KEPT == 0 {
                header.prefix = header.prefix.saturating_sub(1);
            }
        }
    }

    /// The order this map's entries were sorted into when it was parsed, or
    /// the one it was given to try first (see [`Order`]).
    #[inline]
    pub(super) fn order(&self) -> Order {
        self.slots
            .first()
            .map_or_else(Order::default, Order::of_header)
    }

    /// Gives the map an order to try first when it is sorted, unless its
    /// header counts changes in place.
    #[inline]
    pub(super) fn set_order(&mut self, order: Order) {
        if let Some(header) = self.slots.first_mut() {
            if header.prefix == 0 || header.prefix & Order::KEPT != 0 {
                header.prefix = order.0;
            }
        }
    }

    /// Whether another entry can be added without leaving the small tier: the
    /// map is below `SMALL_MAX`, or it is a parsed map that still has changes
    /// in place to spend.
    #[inline]
    pub(super) fn has_room_owned(&self) -> bool {
        self.len() < super::SMALL_MAX || self.changes_left() > 0
    }

    /// [`Small::has_room_owned`], and a new key of `key_len` bytes can be
    /// appended to the key text.
    #[inline]
    pub(super) fn has_room(&self, key_len: usize) -> bool {
        self.has_room_owned() && fits(self.key_text_len(), key_len)
    }

    /// Whether an entry can be removed without leaving the small tier; see
    /// [`Small::has_room`].
    #[inline]
    pub(super) fn can_remove(&self) -> bool {
        self.len() <= super::SMALL_MAX || self.changes_left() > 0
    }

    /// Whether the head of the keys is worked out again after a key went in at
    /// `index` (from [`Small::search_insert`]; the key starts with the head). A
    /// key between two entries has their common head; one at an end may share
    /// more, and the head cannot grow longer without an insert at an end. It
    /// is looked at as the map doubles, which catches that without a
    /// comparison per insert.
    #[inline]
    fn needs_refresh(&self, index: usize) -> bool {
        let len = self.len();
        (index == 0 || index == len) && len + 1 >= 4 && (len + 1).is_power_of_two()
    }
    /// Puts `slot` at `index` and keeps the map's bookkeeping.
    #[inline]
    fn place(&mut self, index: usize, slot: Slot, refresh: bool) -> &mut Value {
        let past_max = self.len() >= super::SMALL_MAX;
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

    /// Inserts a new entry at `index` (from [`Small::search`]), copying `key`
    /// into the key text. The caller has checked [`Small::has_room`].
    #[allow(clippy::cast_possible_truncation)]
    pub(super) fn insert_at(&mut self, index: usize, key: &str, value: Value) -> &mut Value {
        let common = self.common();
        let refresh = self.needs_refresh(index);
        let (keys, _) = self.text_mut(INSERT_FIRST);
        let start = keys.len();
        keys.push_str(key);
        let slot = Slot {
            prefix: prefix(key.as_bytes().get(common..).unwrap_or_default()),
            // `has_room` checked that the offsets fit.
            key: Key::Span {
                start: start as u32,
                len: key.len() as u32,
            },
            value,
        };
        self.place(index, slot, refresh)
    }

    /// Inserts a new entry at `index` (from [`Small::search`]), keeping `key`
    /// as it is. The caller has checked [`Small::has_room_owned`].
    pub(super) fn insert_owned_at(
        &mut self,
        index: usize,
        key: String,
        value: Value,
    ) -> &mut Value {
        let common = self.common();
        let refresh = self.needs_refresh(index);
        self.ensure_header((INSERT_FIRST.0, 0));
        let slot = Slot {
            prefix: prefix(key.as_bytes().get(common..).unwrap_or_default()),
            key: Key::Owned(key.into_boxed_str()),
            value,
        };
        self.place(index, slot, refresh)
    }

    /// The entries of `pairs`, in their order, each key kept as it is.
    /// [`Small::sort_dedup`] must run before the map is used.
    pub(super) fn from_pairs(pairs: Vec<(String, Value)>) -> Self {
        if pairs.is_empty() {
            return Self::new();
        }
        let mut slots = Vec::with_capacity(pairs.len() + 1);
        slots.push(header(0));
        for (key, value) in pairs {
            slots.push(Slot {
                prefix: prefix(key.as_bytes()),
                key: Key::Owned(key.into_boxed_str()),
                value,
            });
        }
        Self { slots }
    }

    /// The entries of a sorted map with no repeated key, keys kept as they
    /// are.
    pub(super) fn from_sorted(map: BTreeMap<String, Value>) -> Self {
        let mut small = Self::from_pairs(map.into_iter().collect());
        small.refresh_common();
        small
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
            if self.slots.len() == self.slots.capacity() {
                self.grow_parsed();
            }
            // Offsets were checked by `fits` when the key text was appended.
            self.slots.push(Slot {
                prefix: word,
                key: Key::Span {
                    start: start as u32,
                    len: len as u32,
                },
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
                    && last.len() == len
                    && start + len == keys.len()
                    && ((PREFIXES && len <= WORD)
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

    /// Makes room for one more entry of a parse: the slots double up to
    /// [`GROW_BIG`] of them, then grow by half, so that the peak while parsing
    /// a big object stays near its final size.
    #[cold]
    #[inline(never)]
    fn grow_parsed(&mut self) {
        let len = self.slots.len();
        // Where flash is scarce, by doubling at every size.
        if len >= GROW_BIG && cfg!(target_pointer_width = "64") {
            self.slots.reserve_exact(len / 2);
        } else {
            self.slots.reserve(1);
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

    /// Whether the key text from `start` on is `key` (the last key a seed
    /// appended is).
    #[cold]
    #[inline(never)]
    pub(super) fn last_key_is(&self, start: usize, key: &str) -> bool {
        match self.slots.first() {
            Some(Slot {
                value: Value::String(keys),
                ..
            }) => keys.as_bytes().get(start..) == Some(key.as_bytes()),
            _ => false,
        }
    }

    /// The key text, for a key seed to append to; created if missing.
    pub(super) fn key_text(&mut self) -> &mut String {
        self.text_mut(PARSE_FIRST).0
    }

    /// [`Small::key_text`], with room for `entries` entries and `key_bytes`
    /// bytes of key text if the header is made now, and the [`Order`] to try
    /// first.
    #[cfg(target_pointer_width = "64")]
    pub(super) fn key_text_room(
        &mut self,
        (entries, key_bytes, order): (usize, usize, Order),
    ) -> &mut String {
        let first = (entries + 1, key_bytes.max(PARSE_FIRST.1));
        self.ensure_header(first);
        self.set_order(order);
        self.text_mut(first).0
    }

    /// Removes the entry at `index`. Its key text, if it is a range, stays
    /// behind as garbage, counted in the header, until the garbage outweighs
    /// the live keys. The slot's key, if it is a range, is no longer valid.
    fn unlink(&mut self, index: usize) -> Slot {
        let past_max = self.len() > super::SMALL_MAX;
        let slot = self.slots.remove(index + 1);
        if past_max {
            self.spend_change();
        }
        let empty = self.slots.len() == 1;
        if let Some(header) = self.slots.first_mut() {
            let mut garbage = header.garbage();
            if let Key::Span { len, .. } = slot.key {
                garbage = garbage.saturating_add(len);
            }
            let text = header_keys(header).len();
            if empty {
                // The map is empty: keep the buffers, drop the text.
                if let Value::String(keys) = &mut header.value {
                    keys.clear();
                }
                header.key = Key::Span { start: 0, len: 0 };
            } else {
                header.key = Key::Span {
                    start: garbage,
                    len: header.common(),
                };
                let garbage = garbage as usize;
                if garbage >= COMPACT_MIN && garbage > 2 * text.saturating_sub(garbage) {
                    self.compact(true);
                }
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
        // A key that is a range of the text is copied out first: removing
        // the entry may rewrite the text.
        let copied = match &self.parts().1[index].key {
            Key::Span { .. } => Some(self.entry(index).0.to_owned()),
            Key::Owned(_) => None,
        };
        let slot = self.unlink(index);
        let key = match (copied, slot.key) {
            (Some(key), _) => key,
            (None, Key::Owned(key)) => key.into_string(),
            (None, Key::Span { .. }) => String::new(),
        };
        (key, slot.value)
    }

    /// Rewrites the key text with only the keys of the entries that are
    /// ranges, into a new buffer: of the old capacity if `keep_capacity` (so
    /// the appends that follow do not reallocate), else of exactly their
    /// length. One pass, no sort and no UTF-8 check.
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
            entries
                .iter()
                .map(|slot| match slot.key {
                    Key::Span { len, .. } => len as usize,
                    Key::Owned(_) => 0,
                })
                .sum()
        };
        let mut text = String::with_capacity(capacity);
        for slot in entries.iter_mut() {
            if let Key::Span { start, len } = &mut slot.key {
                let key = span_str(keys, *start, *len);
                *start = text.len() as u32;
                text.push_str(key);
            }
        }
        *keys = text;
        header.key = Key::Span {
            start: 0,
            len: header.common(),
        };
    }

    /// Sorts the entries by key and drops repeated keys: of a repeated key the
    /// value pushed last is kept. On 64-bit targets the entries are ordered
    /// through an array of `(prefix, index)` pairs, so the sort compares words
    /// held in the array itself and reads a slot only for two equal prefixes,
    /// and moves words, not slots; then each slot moves once. Up to
    /// [`SMALL_MAX`](super::SMALL_MAX) entries the array is on the stack and
    /// the sort is a binary insertion sort; a larger object (only a parse
    /// builds one) allocates the array and sorts it with `sort_unstable_by`,
    /// `O(n log n)` and quick on input that is already in order. (Kept inline
    /// here: as a function of its own it made `collect` of 20 and 64 pairs 3%
    /// slower.) Where flash is scarce, a heap sort of the slots (see
    /// `sort_entries`). Key text left by repeated keys is compacted away.
    ///
    /// On 64-bit targets the [`Order`] the header holds (the order of the
    /// object before this one in the same array) is tried first: one
    /// comparison per entry, no search and no move of a pair. The order found
    /// is left in the header for the next object.
    #[allow(clippy::too_many_lines)] // Keep sorting and duplicate removal in one hot path.
    pub(super) fn sort_dedup(&mut self) {
        self.presort_common();
        let Some((header, entries)) = self.slots.split_first_mut() else {
            return;
        };
        let common = header.common() as usize;
        let keys = header_keys(header).as_bytes();
        let count = entries.len();
        #[cfg(target_pointer_width = "64")]
        let mut found = {
            // Of two equal keys the one pushed first sorts first.
            let by = |a: &(usize, usize), b: &(usize, usize)| {
                a.0.cmp(&b.0)
                    .then_with(|| tie(keys, &entries[a.1], key_bytes(keys, &entries[b.1]), common))
                    .then_with(|| a.1.cmp(&b.1))
            };
            let mut stack = [(0usize, 0usize); super::SMALL_MAX];
            let mut heap = Vec::new();
            let mut moves = false;
            let reused = Order::of_header(header).apply(&mut stack, entries, |a, b| {
                a.0 < b.0
                    || (a.0 == b.0
                        && tie(keys, &entries[a.1], key_bytes(keys, &entries[b.1]), common)
                            == Ordering::Less)
            });
            let pairs: &mut [(usize, usize)] = if reused {
                moves = true;
                &mut stack[..count]
            } else if let Some(pairs) = stack.get_mut(..count) {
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
                    let at = pairs[..next - 1]
                        .partition_point(|other| by(other, &item) == Ordering::Less);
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
                    sort_pairs(&mut heap, by);
                    moves = true;
                }
                &mut heap
            };
            let found = Order::of(pairs);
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
            found
        };
        #[cfg(not(target_pointer_width = "64"))]
        sort_entries(keys, entries, common);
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
            #[cfg(target_pointer_width = "64")]
            {
                // Repeated keys: the next object is sorted afresh.
                found = Order::default();
            }
            self.slots.truncate(kept + 1);
            // The text of the dropped keys is garbage nothing else would
            // collect: a parse of an object that repeats a key must not keep
            // it all.
            self.compact(false);
        }
        #[cfg(target_pointer_width = "64")]
        self.set_order(found);
    }

    /// Before the entries are sorted: if the first, middle and last of them
    /// have the same prefix (keys such as `customer_id`, `customer_name`),
    /// finds the head all keys share and makes the prefixes skip it, so the
    /// sort compares words that differ instead of the bytes after them.
    #[allow(clippy::cast_possible_truncation)]
    fn presort_common(&mut self) {
        let Some((header, entries)) = self.slots.split_first_mut().filter(|_| HEAD) else {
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
        header.key = Key::Span {
            start: header.garbage(),
            len: common as u32,
        };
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
        let Some((header, entries)) = self.slots.split_first_mut().filter(|_| HEAD) else {
            return;
        };
        let Value::String(text) = &header.value else {
            return;
        };
        let keys = text.as_bytes();
        let common = match (entries.first(), entries.last()) {
            // The prefixes start after the head: if their first bytes differ,
            // the head is what it was, and the text is not read.
            (Some(first), Some(last))
                if entries.len() > 1 && (first.prefix ^ last.prefix) >> (usize::BITS - 8) != 0 =>
            {
                return;
            }
            // A head helps only keys that are longer than a prefix word, so
            // that equal prefixes are likely; shorter keys differ in theirs.
            (Some(first), Some(last))
                if entries.len() > 1 && first.len() > WORD && last.len() > WORD =>
            {
                common_len(key_bytes(keys, first), key_bytes(keys, last))
            }
            _ => 0,
        };
        if common as u32 != header.common() {
            header.key = Key::Span {
                start: header.garbage(),
                len: common as u32,
            };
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
        let capacity = self.slots.capacity();
        let spare = capacity - self.slots.len();
        // A big vector is worth a reallocation for a sixteenth of it.
        if spare >= 4 && (spare * 4 >= capacity || (capacity >= GROW_BIG && spare * 16 >= capacity))
        {
            self.slots.shrink_to_fit();
        }
        if let Some(Value::String(keys)) = self.slots.first_mut().map(|header| &mut header.value) {
            let spare = keys.capacity() - keys.len();
            // Not where flash is scarce: objects there hold little key text.
            if keys.capacity() >= TRIM_TEXT_MIN
                && spare * 4 >= keys.capacity()
                && cfg!(target_pointer_width = "64")
            {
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
            if keep(key_of(keys, &slot.key), &mut slot.value) {
                entries.swap(kept, index);
                kept += 1;
            }
        }
        if kept < self.len() {
            self.slots.truncate(kept + 1);
            self.compact(true);
            if kept == 0 {
                if let Some(header) = self.slots.first_mut() {
                    header.key = Key::Span { start: 0, len: 0 };
                }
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
        slots.map(move |slot| slot.into_pair(&keys))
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
