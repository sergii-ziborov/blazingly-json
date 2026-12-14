use crate::raw_value::{BorrowedRawSeed, RawKey, RAW_VALUE_TOKEN};
use crate::{from_str, RawValue, Result};
use core::fmt;
use core::marker::PhantomData;
use serde::de::{Deserializer, MapAccess, Unexpected, Visitor};
use serde::ser::SerializeStruct;
use serde::{Deserialize, Serialize};

pub(crate) const RAW_JSON_TOKEN: &str = "$blazingly_json::RawJson";

/// A validated JSON value borrowed directly from the input buffer.
///
/// Capture is not free: the fragment is scanned and validated. A later
/// [`Self::deserialize`] parses that fragment again. `RawJson` is the small
/// borrowed handle; [`crate::RawValue`] is the verbatim-serializable form that
/// also has an owned (`Box<RawValue>`) variant. Prefer `RawJson` on a hot
/// routing path, then convert with [`Self::as_raw_value`] when the value must
/// be written back or stored.
///
/// Zero-copy still retains the original request. If only a few bytes are
/// needed after the large input can be dropped, copy them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RawJson<'a> {
    json: &'a str,
}

impl<'a> RawJson<'a> {
    pub(crate) const fn new(json: &'a str) -> Self {
        Self { json }
    }

    /// Returns the original JSON representation of this value.
    #[must_use]
    pub const fn get(self) -> &'a str {
        self.json
    }

    /// Views this fragment as a [`RawValue`] without copying.
    ///
    /// Capture already validated the JSON. Serializing the `RawValue` writes
    /// the same bytes verbatim. Holding a small borrowed fragment still keeps
    /// the original request buffer alive; copy into an owned `RawValue` when
    /// the large input can be dropped.
    #[must_use]
    pub fn as_raw_value(self) -> &'a RawValue {
        RawValue::from_borrowed(self.json)
    }

    /// Deserializes the captured value only when the caller needs it.
    ///
    /// # Errors
    ///
    /// Returns an error when the JSON does not match `T`.
    pub fn deserialize<T>(self) -> Result<T>
    where
        T: Deserialize<'a>,
    {
        from_str(self.json)
    }
}

/// Takes a `RawJson` only through the private marker map that this crate's
/// deserializer answers `RAW_JSON_TOKEN` with (the handshake `RawValue` uses,
/// and `serde_json` for its `RawValue`). It accepts no bare string: a
/// deserializer that forwards `deserialize_newtype_struct` to
/// `deserialize_any` and yields a borrowed string (serde's
/// `BorrowedStrDeserializer`, for one) would otherwise build a `RawJson` from
/// text that was never validated, which `as_raw_value` and `Serialize` then
/// write out verbatim.
struct RawJsonVisitor<'a>(PhantomData<&'a str>);

impl<'de: 'a, 'a> Visitor<'de> for RawJsonVisitor<'a> {
    type Value = RawJson<'a>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a borrowed raw JSON value")
    }

    fn visit_map<A: MapAccess<'de>>(
        self,
        mut map: A,
    ) -> core::result::Result<Self::Value, A::Error> {
        if map.next_key::<RawKey>()?.is_none() {
            return Err(serde::de::Error::invalid_type(Unexpected::Map, &self));
        }
        map.next_value_seed(BorrowedRawSeed)
            .map(|raw| RawJson::new(raw.get()))
    }
}

impl Serialize for RawJson<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> core::result::Result<S::Ok, S::Error> {
        let mut raw = serializer.serialize_struct(RAW_VALUE_TOKEN, 1)?;
        raw.serialize_field(RAW_VALUE_TOKEN, self.json)?;
        raw.end()
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for RawJson<'a> {
    fn deserialize<D>(deserializer: D) -> core::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_newtype_struct(RAW_JSON_TOKEN, RawJsonVisitor(PhantomData))
    }
}
