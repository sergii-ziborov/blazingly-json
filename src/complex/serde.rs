//! Serde support for [`Complex`]: how it is read and written, and the opt-in
//! `with` modules [`finite`], [`object`], [`pair`], [`lenient`] and [`interleaved`].
//!
//! # Writing
//!
//! A `Complex<T>` is written as the two-element array `[re, im]`, with each
//! part written as `T` is (`Complex<Decimal>` as `["1.50","-2"]`). For finite
//! values these are the bytes `num_complex::Complex` writes through serde, and
//! in a compact format (postcard, bincode) exactly its bytes.
//!
//! A NaN or infinite float part is **never written as `null`** (which is what
//! `num_complex` with `serde_json` does, and what reads back as an error or as
//! the wrong value). In a human-readable format it is the Zarr v3 string
//! `"NaN"`, `"Infinity"` or `"-Infinity"`, which reads back; in a compact
//! format it is the float itself. The sign of `-0.0` is kept; a NaN's payload
//! and sign are not. [`finite`] makes a non-finite part an error instead.
//!
//! # Reading
//!
//! Reading is **strict**: one complex number has one spelling per shape.
//!
//! | Input | Default | [`lenient`] |
//! |---|---|---|
//! | `[re, im]` | yes | yes |
//! | `{"re": .., "im": ..}`, either order | yes | yes |
//! | `{"mathjs": "Complex", "re": .., "im": ..}` (mathjs) | yes | yes |
//! | `"NaN"`, `"Infinity"`, `"-Infinity"` as a float part (Zarr v3) | yes | yes |
//! | `"nan"`, `"inf"`, `"-Infinity"`... in any case | no | yes |
//! | a bare number `x` (as `x + 0i`) | no | yes |
//! | `"1+2i"`, `"(1+2j)"`, `"3 - 4.5j"`, `"-i"` (the [text form](super)) | no | yes |
//! | `real`/`Real`, `imag`/`imaginary`/`Imaginary` keys (.NET, Python) | no | yes |
//! | `Magnitude`/`Phase` beside them (.NET `System.Numerics.Complex`) | no | ignored |
//! | `{"__complex__": [re, im]}` (json-tricks) | no | yes |
//! | `{"__complex__": true, "real": .., "imag": ..}` (Python recipe) | no | yes |
//! | `null`, an array of another length, a `null` part | error | error |
//! | a duplicate, unknown or missing key | error | error |
//! | a hex NaN payload (`"0x7ff8..."`) | error | error |
//!
//! Every error names what was expected and carries the line and column, as
//! any other error of this crate. Each part follows its own type's rules: a
//! `Complex<i32>` refuses `1.5` and `1.0` as an `i32` does, and a
//! `Complex<Decimal>` is exact from a number or a plain-notation string and an
//! error from an `f64` (see [`decimal::serde`](crate::decimal::serde)).
//!
//! # Deserializers
//!
//! This crate's deserializers (`from_str`, `from_slice`, `from_reader`, the
//! array streams, `from_value`) read every shape in the table. A `Complex`
//! with `f32` or `f64` parts asks a deserializer for a tuple struct of two
//! under a private name, which is how this crate's text deserializer knows to
//! parse each part of `[re, im]` in place, as a typed float field is: a
//! fifth less time than asking for any value, and less than `serde_json` or
//! `sonic-rs` with `num_complex` take (see `ci/complex-bench`). Through serde's
//! buffer (`#[serde(flatten)]`, untagged and internally tagged enums) and
//! through another crate's deserializer (`serde_json`, TOML, ...) the tuple
//! request reads `[re, im]` only, the shape `num_complex` reads, with the
//! Zarr words still accepted in it; [`object`] and [`lenient`] read the object
//! form there too. Integer and `Decimal` parts read every shape everywhere.
//!
//! # `f32` parts
//!
//! This crate's text deserializers round a `Complex<f32>` part once, straight
//! from the digits to `f32`. Where a value was first buffered as an `f64`
//! (`Value`, `#[serde(flatten)]`, `serde_json`, another format) the `f32` is
//! narrowed from that `f64`, as serde's own `f32` is; a number kept as text
//! (`arbitrary_precision`) is still rounded once.

use core::fmt;
use core::marker::PhantomData;

use ::serde::de::{
    self, DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Unexpected, Visitor,
};
use ::serde::ser::{SerializeSeq, SerializeStruct, SerializeTuple, Serializer};
use ::serde::{Deserialize, Serialize};

pub(crate) use super::part::F32_PART_TOKEN;
use super::part::{Finite, Lenient, ReadMode, Shapes, Strict, WriteMode};
use super::{Complex, ComplexPart};
use crate::number::NUMBER_TOKEN;

/// The most elements an interleaved read reserves before it has seen them.
const MAX_PREALLOCATED: usize = 4096;

// ---------------------------------------------------------------- writing

/// One part with how it is written.
struct Part<T> {
    value: T,
    mode: WriteMode,
}

impl<T: ComplexPart> Serialize for Part<T> {
    #[inline]
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.value.serialize_part(serializer, self.mode)
    }
}

#[inline]
fn serialize_pair<T: ComplexPart, S: Serializer>(
    value: &Complex<T>,
    serializer: S,
    mode: WriteMode,
) -> Result<S::Ok, S::Error> {
    let mut tuple = serializer.serialize_tuple(2)?;
    tuple.serialize_element(&Part {
        value: value.re,
        mode,
    })?;
    tuple.serialize_element(&Part {
        value: value.im,
        mode,
    })?;
    tuple.end()
}

fn serialize_object<T: ComplexPart, S: Serializer>(
    value: &Complex<T>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let mode = WriteMode::default();
    let mut object = serializer.serialize_struct("Complex", 2)?;
    object.serialize_field(
        "re",
        &Part {
            value: value.re,
            mode,
        },
    )?;
    object.serialize_field(
        "im",
        &Part {
            value: value.im,
            mode,
        },
    )?;
    object.end()
}

impl<T: ComplexPart> Serialize for Complex<T> {
    /// `[re, im]`; a non-finite float part as `"NaN"`, `"Infinity"` or
    /// `"-Infinity"` in a human-readable format. See the [module](self)
    /// documentation.
    #[inline]
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_pair(self, serializer, WriteMode::default())
    }
}

// ---------------------------------------------------------------- reading

impl<'de, T: ComplexPart> Deserialize<'de> for Complex<T> {
    /// Strict. See the [module](self) documentation.
    #[inline]
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserialize_with::<T, Strict, D>(deserializer)
    }
}

/// The name a `Complex` with float parts hands to `deserialize_tuple_struct`
/// where it reads every shape (the default and `finite`). This crate's text
/// deserializer reads `[re, im]` with each part parsed in place, as a typed
/// `f64` field is, and every other input as `deserialize_any` does; its
/// `Value` deserializer reads every shape. Any other deserializer sees a tuple
/// struct of two, so it reads `[re, im]` only (the shape `num_complex` reads).
/// `deserialize_any` on this crate's deserializer reads the same values in
/// about a quarter more time: its number path first tells an integer from a
/// float, then parses through a call, where a float part knows its type.
pub(crate) const ANY_TOKEN: &str = "$blazingly_json::private::Complex";

/// The same for `pair`: `[re, im]` only, on every deserializer.
pub(crate) const PAIR_TOKEN: &str = "$blazingly_json::private::ComplexPair";

/// For the deserializers: `Some(true)` for [`ANY_TOKEN`], `Some(false)` for
/// [`PAIR_TOKEN`], `None` for any other tuple struct.
#[inline]
pub(crate) fn hook(name: &str) -> Option<bool> {
    if same(name, ANY_TOKEN) {
        Some(true)
    } else if same(name, PAIR_TOKEN) {
        Some(false)
    } else {
        None
    }
}

/// `name == token`, without reading the bytes when `name` is `token` itself
/// (a private name is handed over from its static, once per value read).
#[inline]
pub(crate) fn same(name: &str, token: &str) -> bool {
    name.len() == token.len() && (core::ptr::eq(name.as_ptr(), token.as_ptr()) || name == token)
}

#[inline]
fn deserialize_with<'de, T: ComplexPart, M: ReadMode, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Complex<T>, D::Error> {
    let visitor = ComplexVisitor::<T, M>(PhantomData);
    if !deserializer.is_human_readable() {
        deserializer.deserialize_tuple(2, visitor)
    } else if T::FLOAT && M::NAMED {
        deserializer.deserialize_tuple_struct(ANY_TOKEN, 2, visitor)
    } else {
        deserializer.deserialize_any(visitor)
    }
}

/// One part, read by its type's rules and the mode.
struct PartSeed<T, M>(PhantomData<(T, M)>);

impl<T, M> PartSeed<T, M> {
    const fn new() -> Self {
        Self(PhantomData)
    }
}

impl<'de, T: ComplexPart, M: ReadMode> DeserializeSeed<'de> for PartSeed<T, M> {
    type Value = T;

    #[inline]
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<T, D::Error> {
        T::deserialize_part::<M, D>(deserializer)
    }
}

/// What every `Complex` read goes through.
struct ComplexVisitor<T, M>(PhantomData<(T, M)>);

impl<T, M> Clone for ComplexVisitor<T, M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T, M> Copy for ComplexVisitor<T, M> {}

const EXPECTED_STRICT: &str = "a complex number as [re, im] or {\"re\": .., \"im\": ..}";
const EXPECTED_LENIENT: &str =
    "a complex number as [re, im], {\"re\": .., \"im\": ..}, a number or a string such as \"1+2i\"";

impl<T: ComplexPart, M: ReadMode> ComplexVisitor<T, M> {
    /// A bare number `x`, as `x + 0i`, where `lenient` accepts one.
    fn real<'de, D: Deserializer<'de>>(
        self,
        deserializer: D,
        unexpected: Unexpected<'_>,
    ) -> Result<Complex<T>, D::Error> {
        if !M::LENIENT {
            return Err(de::Error::invalid_type(unexpected, &self));
        }
        T::deserialize_part::<M, D>(deserializer).map(Complex::from)
    }
}

impl<'de, T: ComplexPart, M: ReadMode> Visitor<'de> for ComplexVisitor<T, M> {
    type Value = Complex<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(if M::LENIENT {
            EXPECTED_LENIENT
        } else {
            EXPECTED_STRICT
        })
    }

    #[inline]
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Complex<T>, A::Error> {
        let Some(re) = seq.next_element_seed(PartSeed::<T, M>::new())? else {
            return Err(de::Error::invalid_length(0, &self));
        };
        let Some(im) = seq.next_element_seed(PartSeed::<T, M>::new())? else {
            return Err(de::Error::invalid_length(1, &self));
        };
        if seq.next_element::<IgnoredAny>()?.is_some() {
            return Err(de::Error::custom(
                "a complex number as an array has exactly 2 elements, [re, im]",
            ));
        }
        Ok(Complex::new(re, im))
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Complex<T>, A::Error> {
        read_object::<T, M, A>(map)
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Complex<T>, E> {
        if M::LENIENT {
            super::text::parse::<T>(value).map_err(|error| E::custom(error.message()))
        } else {
            Err(E::invalid_type(Unexpected::Str(value), &self))
        }
    }

    fn visit_f64<E: de::Error>(self, value: f64) -> Result<Complex<T>, E> {
        self.real(
            de::value::F64Deserializer::<E>::new(value),
            Unexpected::Float(value),
        )
    }

    fn visit_u64<E: de::Error>(self, value: u64) -> Result<Complex<T>, E> {
        self.real(
            de::value::U64Deserializer::<E>::new(value),
            Unexpected::Unsigned(value),
        )
    }

    fn visit_i64<E: de::Error>(self, value: i64) -> Result<Complex<T>, E> {
        self.real(
            de::value::I64Deserializer::<E>::new(value),
            Unexpected::Signed(value),
        )
    }

    fn visit_u128<E: de::Error>(self, value: u128) -> Result<Complex<T>, E> {
        self.real(
            de::value::U128Deserializer::<E>::new(value),
            Unexpected::Other("a 128-bit integer"),
        )
    }

    fn visit_i128<E: de::Error>(self, value: i128) -> Result<Complex<T>, E> {
        self.real(
            de::value::I128Deserializer::<E>::new(value),
            Unexpected::Other("a 128-bit integer"),
        )
    }
}

/// A key of the object form.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Key {
    Re,
    Im,
    Mathjs,
    /// `__complex__` (lenient).
    Dunder,
    /// `.NET`'s derived `Magnitude` and `Phase` (lenient).
    Ignored,
    /// A number kept as text arrives as a one-entry map under this key.
    Number,
}

const KEYS: &[&str] = &["re", "im", "mathjs"];

struct KeySeed<M>(PhantomData<M>);

impl<'de, M: ReadMode> DeserializeSeed<'de> for KeySeed<M> {
    type Value = Key;

    #[inline]
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Key, D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl<M: ReadMode> Visitor<'_> for KeySeed<M> {
    type Value = Key;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("`re` or `im`")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Key, E> {
        Ok(match value {
            "re" => Key::Re,
            "im" => Key::Im,
            "mathjs" => Key::Mathjs,
            _ if core::ptr::eq(value, NUMBER_TOKEN) || value == NUMBER_TOKEN => Key::Number,
            "real" | "Real" if M::LENIENT => Key::Re,
            "imag" | "imaginary" | "Imaginary" if M::LENIENT => Key::Im,
            "__complex__" if M::LENIENT => Key::Dunder,
            "Magnitude" | "Phase" if M::LENIENT => Key::Ignored,
            _ => return Err(E::unknown_field(value, KEYS)),
        })
    }
}

/// The value of `"mathjs"`: `"Complex"`, nothing else.
struct MathjsSeed;

impl<'de> DeserializeSeed<'de> for MathjsSeed {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl Visitor<'_> for MathjsSeed {
    type Value = ();

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("\"Complex\"")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<(), E> {
        if value == "Complex" {
            Ok(())
        } else {
            Err(E::invalid_value(Unexpected::Str(value), &self))
        }
    }
}

/// The value of `"__complex__"`: `[re, im]` (json-tricks) or `true` (the
/// Python recipe, with the parts under `real` and `imag`).
enum Dunder<T> {
    Pair(Complex<T>),
    Flag,
}

struct DunderSeed<T, M>(PhantomData<(T, M)>);

impl<'de, T: ComplexPart, M: ReadMode> DeserializeSeed<'de> for DunderSeed<T, M> {
    type Value = Dunder<T>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Dunder<T>, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de, T: ComplexPart, M: ReadMode> Visitor<'de> for DunderSeed<T, M> {
    type Value = Dunder<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("[re, im] or true")
    }

    fn visit_bool<E: de::Error>(self, value: bool) -> Result<Dunder<T>, E> {
        if value {
            Ok(Dunder::Flag)
        } else {
            Err(E::invalid_value(Unexpected::Bool(false), &self))
        }
    }

    fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Dunder<T>, A::Error> {
        ComplexVisitor::<T, M>(PhantomData)
            .visit_seq(seq)
            .map(Dunder::Pair)
    }
}

fn read_object<'de, T: ComplexPart, M: ReadMode, A: MapAccess<'de>>(
    mut map: A,
) -> Result<Complex<T>, A::Error> {
    let mut re = None;
    let mut im = None;
    let mut mathjs = false;
    let mut dunder = None;
    let mut first = true;
    while let Some(key) = map.next_key_seed(KeySeed::<M>(PhantomData))? {
        match key {
            Key::Re => {
                if re.is_some() {
                    return Err(de::Error::duplicate_field("re"));
                }
                re = Some(map.next_value_seed(PartSeed::<T, M>::new())?);
            }
            Key::Im => {
                if im.is_some() {
                    return Err(de::Error::duplicate_field("im"));
                }
                im = Some(map.next_value_seed(PartSeed::<T, M>::new())?);
            }
            Key::Mathjs => {
                if mathjs {
                    return Err(de::Error::duplicate_field("mathjs"));
                }
                map.next_value_seed(MathjsSeed)?;
                mathjs = true;
            }
            // Only `lenient` yields these keys; the test lets a strict read
            // leave the code out.
            Key::Dunder if M::LENIENT => {
                if dunder.is_some() {
                    return Err(de::Error::duplicate_field("__complex__"));
                }
                dunder = Some(map.next_value_seed(DunderSeed::<T, M>(PhantomData))?);
            }
            Key::Ignored if M::LENIENT => {
                map.next_value::<IgnoredAny>()?;
            }
            Key::Dunder | Key::Ignored => return Err(de::Error::unknown_field("", KEYS)),
            Key::Number if first => {
                // A bare number kept as text (`arbitrary_precision`, or an
                // integer outside 64 bits): `lenient` reads it as `x + 0i`.
                let text = map.next_value::<NumberText>()?;
                crate::number::finish_token_map(map)?;
                if !M::LENIENT {
                    return Err(de::Error::invalid_type(
                        Unexpected::Other("a number"),
                        &EXPECTED_STRICT,
                    ));
                }
                return super::text::parse::<T>(&text.0)
                    .map_err(|error| de::Error::custom(error.message()));
            }
            Key::Number => return Err(de::Error::unknown_field(NUMBER_TOKEN, KEYS)),
        }
        first = false;
    }
    match dunder {
        Some(Dunder::Pair(value)) => {
            if re.is_some() || im.is_some() || mathjs {
                return Err(de::Error::custom(
                    "`__complex__` with an array holds the whole value",
                ));
            }
            return Ok(value);
        }
        Some(Dunder::Flag) | None => {}
    }
    let re = re.ok_or_else(|| de::Error::missing_field("re"))?;
    let im = im.ok_or_else(|| de::Error::missing_field("im"))?;
    Ok(Complex::new(re, im))
}

/// The text of a number token map's value.
struct NumberText(crate::prelude::String);

impl<'de> Deserialize<'de> for NumberText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        crate::prelude::String::deserialize(deserializer).map(NumberText)
    }
}

// ---------------------------------------------------------------- Option

struct OptionVisitor<T, M>(PhantomData<(T, M)>);

impl<'de, T: ComplexPart, M: ReadMode> Visitor<'de> for OptionVisitor<T, M> {
    type Value = Option<Complex<T>>;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a complex number or null")
    }

    fn visit_none<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_unit<E: de::Error>(self) -> Result<Self::Value, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserialize_with::<T, M, D>(deserializer).map(Some)
    }
}

fn deserialize_option<'de, T: ComplexPart, M: ReadMode, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Complex<T>>, D::Error> {
    deserializer.deserialize_option(OptionVisitor::<T, M>(PhantomData))
}

/// A `Complex` written in the given way.
struct Written<'a, T> {
    value: &'a Complex<T>,
    finite: bool,
    object: bool,
}

impl<T: ComplexPart> Serialize for Written<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.object {
            serialize_object(self.value, serializer)
        } else {
            serialize_pair(
                self.value,
                serializer,
                WriteMode {
                    finite: self.finite,
                },
            )
        }
    }
}

fn serialize_option<T: ComplexPart, S: Serializer>(
    value: Option<&Complex<T>>,
    serializer: S,
    finite: bool,
    object: bool,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => serializer.serialize_some(&Written {
            value,
            finite,
            object,
        }),
        None => serializer.serialize_none(),
    }
}

// ---------------------------------------------------------------- with modules

/// `[re, im]` with finite parts only: a NaN or infinite part is an error when
/// writing, and `"NaN"`/`"Infinity"`/`"-Infinity"` (or a non-finite float of a
/// compact format) is an error when reading.
///
/// For `#[serde(with = "blazingly_json::complex::serde::finite")]`, and
/// `...::finite::option` for an `Option<Complex<T>>` field.
///
/// ```
/// use blazingly_json::Complex;
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Sample {
///     #[serde(with = "blazingly_json::complex::serde::finite")]
///     z: Complex<f64>,
/// }
///
/// assert!(blazingly_json::to_string(&Sample { z: Complex::new(f64::NAN, 0.0) }).is_err());
/// assert!(blazingly_json::from_str::<Sample>(r#"{"z":["NaN",0]}"#).is_err());
/// ```
pub mod finite {
    use super::{Complex, ComplexPart, Deserializer, Finite, Serializer, WriteMode};

    /// Writes `[re, im]`, or an error for a non-finite part.
    ///
    /// # Errors
    ///
    /// Returns an error for a NaN or infinite part, or the serializer's error.
    pub fn serialize<T: ComplexPart, S: Serializer>(
        value: &Complex<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        super::serialize_pair(value, serializer, WriteMode { finite: true })
    }

    /// Reads strictly, refusing a non-finite part.
    ///
    /// # Errors
    ///
    /// Returns an error for anything but a complex number with finite parts.
    pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Complex<T>, D::Error> {
        super::deserialize_with::<T, Finite, D>(deserializer)
    }

    /// The same for an `Option<Complex<T>>` field (`null` is `None`).
    pub mod option {
        use super::super::{deserialize_option, serialize_option, Finite};
        use super::{Complex, ComplexPart, Deserializer, Serializer};

        /// Writes `None` as `null` and `Some` as [`finite::serialize`](super::serialize) does.
        ///
        /// # Errors
        ///
        /// Returns an error for a NaN or infinite part, or the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            value: &Option<Complex<T>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serialize_option(value.as_ref(), serializer, true, false)
        }

        /// Reads `null` as `None`, anything else as [`finite::deserialize`](super::deserialize) does.
        ///
        /// # Errors
        ///
        /// Returns an error for anything but `null` or a finite complex number.
        pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Complex<T>>, D::Error> {
            deserialize_option::<T, Finite, D>(deserializer)
        }
    }
}

/// Writes `{"re": .., "im": ..}` (the mathjs and Zarr-less JSON convention)
/// instead of `[re, im]`; reads as the default does (both shapes).
///
/// For `#[serde(with = "blazingly_json::complex::serde::object")]`, and
/// `...::object::option`.
///
/// ```
/// use blazingly_json::Complex;
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Sample {
///     #[serde(with = "blazingly_json::complex::serde::object")]
///     z: Complex<f64>,
/// }
///
/// let json = blazingly_json::to_string(&Sample { z: Complex::new(1.0, -2.0) })?;
/// assert_eq!(json, r#"{"z":{"re":1.0,"im":-2.0}}"#);
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod object {
    use super::{Complex, ComplexPart, Deserializer, Serializer, Shapes};

    /// Writes `{"re": .., "im": ..}`.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<T: ComplexPart, S: Serializer>(
        value: &Complex<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        super::serialize_object(value, serializer)
    }

    /// Reads as [`Complex::deserialize`](serde::Deserialize::deserialize)
    /// does, and the object form through any deserializer.
    ///
    /// # Errors
    ///
    /// Returns an error for anything but a complex number.
    pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Complex<T>, D::Error> {
        super::deserialize_with::<T, Shapes, D>(deserializer)
    }

    /// The same for an `Option<Complex<T>>` field (`null` is `None`).
    pub mod option {
        use super::super::{deserialize_option, serialize_option, Shapes as Strict};
        use super::{Complex, ComplexPart, Deserializer, Serializer};

        /// Writes `None` as `null` and `Some` as an object.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            value: &Option<Complex<T>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serialize_option(value.as_ref(), serializer, false, true)
        }

        /// Reads `null` as `None`, anything else as the default does.
        ///
        /// # Errors
        ///
        /// Returns an error for anything but `null` or a complex number.
        pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Complex<T>>, D::Error> {
            deserialize_option::<T, Strict, D>(deserializer)
        }
    }
}

/// `[re, im]` only, both ways: the default without the object form. A
/// deserializer is asked for a tuple of two, never for "any" value, so on a
/// small target a program does not carry the code that dispatches on every
/// JSON type: in the `complex_pair` size probe (ci/size-probe), 11 KB less
/// flash on `riscv32imc` than the default, most of it the `f64` parser and
/// the soft-float routines a `Complex<f32>` does not otherwise need.
///
/// For `#[serde(with = "blazingly_json::complex::serde::pair")]`, and
/// `...::pair::option`.
///
/// ```
/// use blazingly_json::Complex;
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize)]
/// struct Sample {
///     #[serde(with = "blazingly_json::complex::serde::pair")]
///     z: Complex<f32>,
/// }
///
/// let sample: Sample = blazingly_json::from_str(r#"{"z":[0.5,"-Infinity"]}"#)?;
/// assert_eq!(sample.z, Complex::new(0.5, f32::NEG_INFINITY));
/// assert!(blazingly_json::from_str::<Sample>(r#"{"z":{"re":1,"im":2}}"#).is_err());
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod pair {
    use core::marker::PhantomData;

    use super::{
        Complex, ComplexPart, ComplexVisitor, Deserializer, Serializer, Strict, WriteMode,
    };

    /// Writes `[re, im]`, as [`Complex::serialize`](serde::Serialize::serialize) does.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<T: ComplexPart, S: Serializer>(
        value: &Complex<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        super::serialize_pair(value, serializer, WriteMode::default())
    }

    /// Reads `[re, im]`, each part as the default does.
    ///
    /// # Errors
    ///
    /// Returns an error for anything but an array of two valid parts.
    pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Complex<T>, D::Error> {
        let visitor = ComplexVisitor::<T, Strict>(PhantomData);
        if T::FLOAT && deserializer.is_human_readable() {
            deserializer.deserialize_tuple_struct(super::PAIR_TOKEN, 2, visitor)
        } else {
            deserializer.deserialize_tuple(2, visitor)
        }
    }

    /// The same for an `Option<Complex<T>>` field (`null` is `None`).
    pub mod option {
        use core::fmt;
        use core::marker::PhantomData;

        use super::super::{serialize_option, Visitor};
        use super::{Complex, ComplexPart, Deserializer, Serializer};

        /// Writes `None` as `null` and `Some` as `[re, im]`.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            value: &Option<Complex<T>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serialize_option(value.as_ref(), serializer, false, false)
        }

        /// Reads `null` as `None` and `[re, im]` as `Some`.
        ///
        /// # Errors
        ///
        /// Returns an error for anything but `null` or an array of two
        /// valid parts.
        pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Complex<T>>, D::Error> {
            deserializer.deserialize_option(PairOption::<T>(PhantomData))
        }

        struct PairOption<T>(PhantomData<T>);

        impl<'de, T: ComplexPart> Visitor<'de> for PairOption<T> {
            type Value = Option<Complex<T>>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("[re, im] or null")
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                super::deserialize(deserializer).map(Some)
            }
        }
    }
}
/// Reads every shape other tools write (see the table in the
/// [module](self) documentation); writes as the default does.
///
/// For `#[serde(with = "blazingly_json::complex::serde::lenient")]`, and
/// `...::lenient::option`. Use it at a boundary with data from Python, R,
/// MATLAB, .NET or mathjs; keep the default inside a system, where one
/// spelling per value catches mistakes.
///
/// ```
/// use blazingly_json::Complex;
/// use serde::Deserialize;
///
/// #[derive(Deserialize)]
/// struct Sample {
///     #[serde(with = "blazingly_json::complex::serde::lenient")]
///     z: Complex<f64>,
/// }
///
/// for json in [
///     r#"{"z":"(1-2j)"}"#,
///     r#"{"z":{"Real":1,"Imaginary":-2,"Magnitude":2.236,"Phase":-1.107}}"#,
///     r#"{"z":{"__complex__":[1,-2]}}"#,
///     r#"{"z":{"__complex__":true,"real":1,"imag":-2}}"#,
/// ] {
///     let sample: Sample = blazingly_json::from_str(json)?;
///     assert_eq!(sample.z, Complex::new(1.0, -2.0));
/// }
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod lenient {
    use super::{Complex, ComplexPart, Deserializer, Lenient, Serializer, WriteMode};

    /// Writes as [`Complex::serialize`](serde::Serialize::serialize) does.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<T: ComplexPart, S: Serializer>(
        value: &Complex<T>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        super::serialize_pair(value, serializer, WriteMode::default())
    }

    /// Reads any of the shapes in the [module](super) documentation's table.
    ///
    /// # Errors
    ///
    /// Returns an error for anything that is not a complex number in one of
    /// those shapes.
    pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Complex<T>, D::Error> {
        super::deserialize_with::<T, Lenient, D>(deserializer)
    }

    /// The same for an `Option<Complex<T>>` field (`null` is `None`).
    pub mod option {
        use super::super::{deserialize_option, serialize_option, Lenient};
        use super::{Complex, ComplexPart, Deserializer, Serializer};

        /// Writes `None` as `null` and `Some` as the default does.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            value: &Option<Complex<T>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            serialize_option(value.as_ref(), serializer, false, false)
        }

        /// Reads `null` as `None`, anything else leniently.
        ///
        /// # Errors
        ///
        /// Returns an error for anything but `null` or a complex number.
        pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Complex<T>>, D::Error> {
            deserialize_option::<T, Lenient, D>(deserializer)
        }
    }
}

/// A list of complex numbers as one flat array of parts,
/// `[re0, im0, re1, im1, ...]`: the layout of FFT buffers, IQ samples and
/// `NumPy`'s `view(float64)`, and half the brackets of `[[re, im], ...]`.
///
/// For `#[serde(with = "blazingly_json::complex::serde::interleaved")]` on a
/// `Vec<Complex<T>>` field, `...::interleaved::option` on an
/// `Option<Vec<Complex<T>>>`, and
/// `serialize_with = "...::interleaved::slice::serialize"` on a borrowed
/// `&[Complex<T>]` or a `Box<[Complex<T>]>`. Parts are read and written as
/// the default does (`"NaN"` and the other words included). An odd number of
/// values is an error; before it has seen the values, the read reserves room
/// for at most 4096 elements, so a length announced by a compact format
/// cannot make it allocate more than the input holds.
///
/// ```
/// use blazingly_json::Complex;
/// use serde::{Deserialize, Serialize};
///
/// #[derive(Serialize, Deserialize, PartialEq, Debug)]
/// struct Spectrum {
///     #[serde(with = "blazingly_json::complex::serde::interleaved")]
///     bins: Vec<Complex<f32>>,
/// }
///
/// let s = Spectrum { bins: vec![Complex::new(1.0, 2.0), Complex::new(3.0, -4.0)] };
/// let json = blazingly_json::to_string(&s)?;
/// assert_eq!(json, r#"{"bins":[1.0,2.0,3.0,-4.0]}"#);
/// assert_eq!(blazingly_json::from_str::<Spectrum>(&json)?, s);
/// assert!(blazingly_json::from_str::<Spectrum>(r#"{"bins":[1,2,3]}"#).is_err());
/// # Ok::<(), blazingly_json::Error>(())
/// ```
pub mod interleaved {
    use core::fmt;
    use core::marker::PhantomData;

    use super::{
        de, Complex, ComplexPart, Deserializer, Part, PartSeed, SeqAccess, SerializeSeq,
        Serializer, Strict, Visitor, WriteMode, MAX_PREALLOCATED,
    };
    use crate::prelude::Vec;

    /// Writes the parts of `values` as one flat array.
    ///
    /// # Errors
    ///
    /// Returns the serializer's error.
    pub fn serialize<T: ComplexPart, S: Serializer>(
        values: &[Complex<T>],
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mode = WriteMode::default();
        let mut seq = serializer.serialize_seq(Some(values.len() * 2))?;
        for value in values {
            seq.serialize_element(&Part {
                value: value.re,
                mode,
            })?;
            seq.serialize_element(&Part {
                value: value.im,
                mode,
            })?;
        }
        seq.end()
    }

    /// Reads a flat array of parts, two per complex number.
    ///
    /// # Errors
    ///
    /// Returns an error for an odd number of values or a part that is not
    /// valid for `T`.
    pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Vec<Complex<T>>, D::Error> {
        deserializer.deserialize_seq(InterleavedVisitor::<T>(PhantomData))
    }

    struct InterleavedVisitor<T>(PhantomData<T>);

    impl<'de, T: ComplexPart> Visitor<'de> for InterleavedVisitor<T> {
        type Value = Vec<Complex<T>>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("an array of an even number of complex parts")
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let hint = seq.size_hint().unwrap_or(0) / 2;
            let mut out = Vec::with_capacity(hint.min(MAX_PREALLOCATED));
            while let Some(re) = seq.next_element_seed(PartSeed::<T, Strict>::new())? {
                let Some(im) = seq.next_element_seed(PartSeed::<T, Strict>::new())? else {
                    return Err(de::Error::custom(
                        "an interleaved complex array needs an even number of values",
                    ));
                };
                out.push(Complex::new(re, im));
            }
            Ok(out)
        }
    }

    /// For a borrowed slice or a boxed one: `serialize_with` only.
    pub mod slice {
        use super::{Complex, ComplexPart, Serializer};

        /// Writes the parts of `values` as one flat array.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            values: &[Complex<T>],
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            super::serialize(values, serializer)
        }
    }

    /// The same for an `Option<Vec<Complex<T>>>` field (`null` is `None`).
    pub mod option {
        use core::fmt;
        use core::marker::PhantomData;

        use super::{Complex, ComplexPart, Deserializer, Serializer, Visitor};
        use crate::prelude::Vec;

        /// Writes `None` as `null` and `Some` as a flat array.
        ///
        /// # Errors
        ///
        /// Returns the serializer's error.
        pub fn serialize<T: ComplexPart, S: Serializer>(
            values: &Option<Vec<Complex<T>>>,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            match values {
                Some(values) => serializer.serialize_some(&Flat(values)),
                None => serializer.serialize_none(),
            }
        }

        /// Reads `null` as `None` and a flat array as `Some`.
        ///
        /// # Errors
        ///
        /// Returns an error for anything but `null` or an even-length array
        /// of parts.
        pub fn deserialize<'de, T: ComplexPart, D: Deserializer<'de>>(
            deserializer: D,
        ) -> Result<Option<Vec<Complex<T>>>, D::Error> {
            deserializer.deserialize_option(OptionVisitor::<T>(PhantomData))
        }

        struct Flat<'a, T>(&'a [Complex<T>]);

        impl<T: ComplexPart> serde::Serialize for Flat<'_, T> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                super::serialize(self.0, serializer)
            }
        }

        struct OptionVisitor<T>(PhantomData<T>);

        impl<'de, T: ComplexPart> Visitor<'de> for OptionVisitor<T> {
            type Value = Option<Vec<Complex<T>>>;

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("an array of complex parts or null")
            }

            fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
                Ok(None)
            }

            fn visit_some<D: Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Self::Value, D::Error> {
                super::deserialize(deserializer).map(Some)
            }
        }
    }
}
