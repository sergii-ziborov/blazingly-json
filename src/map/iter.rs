//! Iterators over a [`Map`](super::Map), all in key order.
use alloc::collections::btree_map;
use core::iter::FusedIterator;
use core::slice;

use super::small::{key_of, key_str, span_str, Key, Slot};
use super::Repr;
use crate::prelude::*;
use crate::Value;

/// Iterator over `(&str, &Value)` entries, from [`Map::iter`](super::Map::iter).
#[derive(Clone)]
pub struct Iter<'a>(IterRepr<'a>);

#[derive(Clone)]
enum IterRepr<'a> {
    Small(&'a str, slice::Iter<'a, Slot>),
    Large(btree_map::Iter<'a, String, Value>),
}

impl<'a> Iter<'a> {
    pub(super) fn new(repr: &'a Repr) -> Self {
        Self(match repr {
            Repr::Small(small) => {
                let (keys, entries) = small.parts();
                IterRepr::Small(keys, entries.iter())
            }
            Repr::Large(large) => IterRepr::Large(large.iter()),
        })
    }
}

impl<'a> Iterator for Iter<'a> {
    type Item = (&'a str, &'a Value);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterRepr::Small(keys, entries) => {
                let keys: &'a str = keys;
                entries
                    .next()
                    .map(|slot| (key_str(keys, slot), &slot.value))
            }
            IterRepr::Large(entries) => entries.next().map(|(key, value)| (key.as_str(), value)),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IterRepr::Small(_, entries) => entries.size_hint(),
            IterRepr::Large(entries) => entries.size_hint(),
        }
    }
}

impl DoubleEndedIterator for Iter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterRepr::Small(keys, entries) => {
                let keys: &str = keys;
                entries
                    .next_back()
                    .map(|slot| (key_str(keys, slot), &slot.value))
            }
            IterRepr::Large(entries) => entries
                .next_back()
                .map(|(key, value)| (key.as_str(), value)),
        }
    }
}

impl ExactSizeIterator for Iter<'_> {}
impl FusedIterator for Iter<'_> {}

/// Iterator over `(&str, &mut Value)` entries, from
/// [`Map::iter_mut`](super::Map::iter_mut).
pub struct IterMut<'a>(IterMutRepr<'a>);

enum IterMutRepr<'a> {
    Small(&'a str, slice::IterMut<'a, Slot>),
    Large(btree_map::IterMut<'a, String, Value>),
}

impl<'a> IterMut<'a> {
    pub(super) fn new(repr: &'a mut Repr) -> Self {
        Self(match repr {
            Repr::Small(small) => {
                let (keys, entries) = small.parts_mut();
                IterMutRepr::Small(keys, entries.iter_mut())
            }
            Repr::Large(large) => IterMutRepr::Large(large.iter_mut()),
        })
    }
}

impl<'a> Iterator for IterMut<'a> {
    type Item = (&'a str, &'a mut Value);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterMutRepr::Small(keys, entries) => {
                let keys: &'a str = keys;
                entries
                    .next()
                    .map(|slot| (key_of(keys, &slot.key), &mut slot.value))
            }
            IterMutRepr::Large(entries) => entries.next().map(|(key, value)| (key.as_str(), value)),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IterMutRepr::Small(_, entries) => entries.size_hint(),
            IterMutRepr::Large(entries) => entries.size_hint(),
        }
    }
}

impl DoubleEndedIterator for IterMut<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IterMutRepr::Small(keys, entries) => {
                let keys: &str = keys;
                entries
                    .next_back()
                    .map(|slot| (key_of(keys, &slot.key), &mut slot.value))
            }
            IterMutRepr::Large(entries) => entries
                .next_back()
                .map(|(key, value)| (key.as_str(), value)),
        }
    }
}

impl ExactSizeIterator for IterMut<'_> {}
impl FusedIterator for IterMut<'_> {}

/// Owning iterator over `(String, Value)` entries, from
/// [`Map::into_iter`](super::Map).
pub struct IntoIter(IntoIterRepr);

enum IntoIterRepr {
    Small(String, alloc::vec::IntoIter<Slot>),
    Large(btree_map::IntoIter<String, Value>),
}

/// A key handed out by [`IntoIter::next_transient`]: borrowed from the
/// iterator when the map was small, owned when it was large.
pub(crate) enum TransientKey<'a> {
    Borrowed(&'a str),
    Owned(String),
}

impl IntoIter {
    pub(super) fn new(repr: Repr) -> Self {
        Self(match repr {
            Repr::Small(small) => {
                let (keys, entries) = small.into_parts();
                IntoIterRepr::Small(keys, entries)
            }
            Repr::Large(large) => IntoIterRepr::Large(super::untree(large).into_iter()),
        })
    }

    /// The next entry, without allocating its key when the map was small.
    pub(crate) fn next_transient(&mut self) -> Option<(TransientKey<'_>, Value)> {
        match &mut self.0 {
            IntoIterRepr::Small(keys, entries) => {
                let slot = entries.next()?;
                Some(match slot.key {
                    Key::Owned(key) => (TransientKey::Owned(key.into_string()), slot.value),
                    Key::Span { start, len } => (
                        TransientKey::Borrowed(span_str(keys, start, len)),
                        slot.value,
                    ),
                })
            }
            IntoIterRepr::Large(entries) => {
                let (key, value) = entries.next()?;
                Some((TransientKey::Owned(key), value))
            }
        }
    }
}

impl Iterator for IntoIter {
    type Item = (String, Value);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IntoIterRepr::Small(keys, entries) => entries.next().map(|slot| slot.into_pair(keys)),
            IntoIterRepr::Large(entries) => entries.next(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        match &self.0 {
            IntoIterRepr::Small(_, entries) => entries.size_hint(),
            IntoIterRepr::Large(entries) => entries.size_hint(),
        }
    }
}

impl DoubleEndedIterator for IntoIter {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        match &mut self.0 {
            IntoIterRepr::Small(keys, entries) => {
                entries.next_back().map(|slot| slot.into_pair(keys))
            }
            IntoIterRepr::Large(entries) => entries.next_back(),
        }
    }
}

impl ExactSizeIterator for IntoIter {}
impl FusedIterator for IntoIter {}

macro_rules! projection {
    ($(#[$doc:meta])* $name:ident<$($lt:lifetime)?>($inner:ty) -> $item:ty, |$entry:ident| $map:expr) => {
        $(#[$doc])*
        pub struct $name<$($lt)?>(pub(super) $inner);

        impl<$($lt)?> Iterator for $name<$($lt)?> {
            type Item = $item;

            #[inline]
            fn next(&mut self) -> Option<Self::Item> {
                self.0.next().map(|$entry| $map)
            }

            #[inline]
            fn size_hint(&self) -> (usize, Option<usize>) {
                self.0.size_hint()
            }
        }

        impl<$($lt)?> DoubleEndedIterator for $name<$($lt)?> {
            #[inline]
            fn next_back(&mut self) -> Option<Self::Item> {
                self.0.next_back().map(|$entry| $map)
            }
        }

        impl<$($lt)?> ExactSizeIterator for $name<$($lt)?> {}
        impl<$($lt)?> FusedIterator for $name<$($lt)?> {}
    };
}

projection!(
    /// Iterator over keys in order, from [`Map::keys`](super::Map::keys).
    Keys<'a>(Iter<'a>) -> &'a str, |entry| entry.0
);
projection!(
    /// Iterator over values in key order, from [`Map::values`](super::Map::values).
    Values<'a>(Iter<'a>) -> &'a Value, |entry| entry.1
);
projection!(
    /// Iterator over mutable values in key order, from
    /// [`Map::values_mut`](super::Map::values_mut).
    ValuesMut<'a>(IterMut<'a>) -> &'a mut Value, |entry| entry.1
);
/// Owning iterator over values in key order, from
/// [`Map::into_values`](super::Map::into_values).
pub struct IntoValues(pub(super) IntoIter);

impl Iterator for IntoValues {
    type Item = Value;

    #[inline]
    fn next(&mut self) -> Option<Value> {
        self.0.next_transient().map(|(_, value)| value)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.0.size_hint()
    }
}

impl DoubleEndedIterator for IntoValues {
    #[inline]
    fn next_back(&mut self) -> Option<Value> {
        match &mut self.0 .0 {
            IntoIterRepr::Small(_, entries) => entries.next_back().map(|slot| slot.value),
            IntoIterRepr::Large(entries) => entries.next_back().map(|(_, value)| value),
        }
    }
}

impl ExactSizeIterator for IntoValues {}
impl FusedIterator for IntoValues {}

impl Clone for Keys<'_> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl Clone for Values<'_> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
