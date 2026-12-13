use crate::raw_value::RAW_VALUE_TOKEN;
use crate::swar::find_string_special;
use crate::{Error, Map, Number, Result, Value};
use core::fmt;
use serde::ser::{
    self, Impossible, SerializeMap, SerializeSeq, SerializeStruct, SerializeStructVariant,
    SerializeTuple, SerializeTupleStruct, SerializeTupleVariant,
};
use serde::Serialize;

use crate::io::{SliceWriter, Write};
use crate::prelude::*;

/// The escape for every byte a JSON string cannot carry literally, indexed by
/// the byte. Written out as `&str` so the serializer only ever emits `str`
/// pieces, which is what lets `to_string` fill a `String` without the UTF-8
/// re-validation a `Vec<u8>` would need.
const CONTROL_ESCAPES: [&str; 0x20] = [
    "\\u0000", "\\u0001", "\\u0002", "\\u0003", "\\u0004", "\\u0005", "\\u0006", "\\u0007", "\\b",
    "\\t", "\\n", "\\u000b", "\\f", "\\r", "\\u000e", "\\u000f", "\\u0010", "\\u0011", "\\u0012",
    "\\u0013", "\\u0014", "\\u0015", "\\u0016", "\\u0017", "\\u0018", "\\u0019", "\\u001a",
    "\\u001b", "\\u001c", "\\u001d", "\\u001e", "\\u001f",
];

#[inline]
fn escape_for(byte: u8) -> &'static str {
    match byte {
        b'"' => "\\\"",
        b'\\' => "\\\\",
        _ => CONTROL_ESCAPES[usize::from(byte & 0x1f)],
    }
}

/// Keeps [`Output`] and [`Formatter`] closed: this crate's own writers and
/// formatters are the only implementations, so a fast path that trusts
/// `Formatter::COMPACT` cannot be fooled by outside code, and later changes
/// to either trait are not breaking.
pub(crate) mod sealed {
    pub trait Sealed {}
}

/// Destination of the serializer's output: every [`io::Write`](crate::io::Write).
///
/// The serializer only emits whole `str` pieces (punctuation, escapes, number
/// text and slices of the input strings cut at ASCII bytes), so a `String`
/// sink can take them as they are.
///
/// This trait is sealed: it is implemented for every `io::Write` (and for this
/// crate's in-memory sinks) and cannot be implemented elsewhere. It only
/// appears in the bounds of [`Serializer`]; implement `io::Write` for your
/// sink instead.
pub trait Output: sealed::Sealed {
    /// Appends `text` to the output.
    ///
    /// # Errors
    ///
    /// Returns the writer's error.
    #[doc(hidden)]
    fn write_str(&mut self, text: &str) -> crate::io::Result<()>;

    /// Appends `text` between double quotes. `text` needs no escaping.
    ///
    /// # Errors
    ///
    /// Returns the writer's error.
    #[doc(hidden)]
    #[inline]
    fn write_quoted(&mut self, text: &str) -> crate::io::Result<()> {
        self.write_str("\"")?;
        self.write_str(text)?;
        self.write_str("\"")
    }
}

impl<W: Write + ?Sized> sealed::Sealed for W {}

impl<W: Write + ?Sized> Output for W {
    #[inline]
    fn write_str(&mut self, text: &str) -> crate::io::Result<()> {
        self.write_all(text.as_bytes())
    }
}

/// How a [`Serializer`] lays out its output: [`CompactFormatter`] (no
/// whitespace) or [`PrettyFormatter`] (one element per line, indented).
///
/// This trait is sealed and has no methods to call. Its two implementations
/// keep the serializer's fast paths (which rely on the compact layout being
/// exactly `,"key":value`) correct; a layout of your own would have to be
/// added to this crate.
pub trait Formatter: sealed::Sealed {
    /// True when `indent` writes nothing and `write_colon` writes `:`.
    #[doc(hidden)]
    const COMPACT: bool = false;

    #[doc(hidden)]
    fn indent<W: Output>(&mut self, writer: &mut W, depth: usize) -> crate::io::Result<()>;
    #[doc(hidden)]
    fn write_colon<W: Output>(&mut self, writer: &mut W) -> crate::io::Result<()>;
}

/// Writes JSON with no whitespace at all: `{"a":[1,2]}`. This is the layout of
/// [`to_vec`], [`to_string`] and [`to_writer`], and the default of
/// [`Serializer`].
#[derive(Clone, Copy, Debug, Default)]
pub struct CompactFormatter;

impl sealed::Sealed for CompactFormatter {}

impl Formatter for CompactFormatter {
    const COMPACT: bool = true;

    #[inline]
    fn indent<W: Output>(&mut self, _writer: &mut W, _depth: usize) -> crate::io::Result<()> {
        Ok(())
    }

    #[inline]
    fn write_colon<W: Output>(&mut self, writer: &mut W) -> crate::io::Result<()> {
        writer.write_str(":")
    }
}

/// Writes JSON one element per line, nested one level deeper per indent, and
/// `": "` after a key. Output is byte-identical to `serde_json`'s
/// `PrettyFormatter`: two spaces by default, empty arrays and objects as `[]`
/// and `{}`, no trailing newline.
///
/// ```
/// use blazingly_json::ser::{PrettyFormatter, Serializer};
/// use serde::Serialize;
///
/// let mut out = Vec::new();
/// let formatter = PrettyFormatter::with_indent(b"\t");
/// let mut serializer = Serializer::with_formatter(&mut out, formatter);
/// blazingly_json::json!({"a": [1, 2]}).serialize(&mut serializer).unwrap();
/// assert_eq!(out, b"{\n\t\"a\": [\n\t\t1,\n\t\t2\n\t]\n}");
/// ```
#[derive(Clone, Copy, Debug)]
pub struct PrettyFormatter<'a> {
    indent: &'a str,
    /// `b' '` or `b'\t'` when `indent` is a run of that one byte, else 0: such
    /// an indent is written as one slice of a table, newline included.
    fill: u8,
}

/// A newline and 64 spaces, or tabs: the longest line start written in one go.
const NEWLINE_SPACES: &str = concat!(
    "\n", "        ", "        ", "        ", "        ", "        ", "        ", "        ",
    "        "
);
const NEWLINE_TABS: &str = concat!(
    "\n",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t",
    "\t\t\t\t\t\t\t\t"
);

/// The byte `indent` repeats, when it is only spaces or only tabs.
const fn fill_of(indent: &str) -> u8 {
    let bytes = indent.as_bytes();
    if bytes.is_empty() {
        return 0;
    }
    let first = bytes[0];
    if first != b' ' && first != b'\t' {
        return 0;
    }
    let mut index = 1;
    while index < bytes.len() {
        if bytes[index] != first {
            return 0;
        }
        index += 1;
    }
    first
}

impl PrettyFormatter<'_> {
    /// Two spaces per level, like `serde_json::to_string_pretty`.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            indent: "  ",
            fill: b' ',
        }
    }
}

impl<'a> PrettyFormatter<'a> {
    /// A layout that indents each level with `indent`, for example `b"\t"` or
    /// `b"    "`. Same signature as `serde_json`'s.
    ///
    /// `indent` should be JSON whitespace; nothing checks that, as in
    /// `serde_json`, and other text makes the output invalid JSON.
    ///
    /// # Panics
    ///
    /// Panics when `indent` is not valid UTF-8: the serializer's sinks (a
    /// `String` among them) take only text. [`Self::with_indent_str`] cannot
    /// fail. In a `const` item the panic is a compile-time error.
    #[must_use]
    pub const fn with_indent(indent: &'a [u8]) -> Self {
        match core::str::from_utf8(indent) {
            Ok(indent) => Self::with_indent_str(indent),
            Err(_) => panic!("PrettyFormatter indent is not valid UTF-8"),
        }
    }

    /// Like [`Self::with_indent`], from text: it cannot fail.
    #[must_use]
    pub const fn with_indent_str(indent: &'a str) -> Self {
        Self {
            indent,
            fill: fill_of(indent),
        }
    }
}

impl Default for PrettyFormatter<'_> {
    fn default() -> Self {
        Self::new()
    }
}

impl sealed::Sealed for PrettyFormatter<'_> {}

/// The default pretty layout as a zero-sized type: what `to_vec_pretty` and
/// the other free functions use, so that their code is as it was before the
/// indent could be chosen (a layout held in a field is read on every line).
#[derive(Clone, Copy)]
struct TwoSpaces;

impl sealed::Sealed for TwoSpaces {}

impl Formatter for TwoSpaces {
    #[inline]
    fn indent<W: Output>(&mut self, writer: &mut W, depth: usize) -> crate::io::Result<()> {
        writer.write_str("\n")?;
        for _ in 0..depth {
            writer.write_str("  ")?;
        }
        Ok(())
    }

    #[inline]
    fn write_colon<W: Output>(&mut self, writer: &mut W) -> crate::io::Result<()> {
        writer.write_str(": ")
    }
}

impl Formatter for PrettyFormatter<'_> {
    #[inline]
    fn indent<W: Output>(&mut self, writer: &mut W, depth: usize) -> crate::io::Result<()> {
        // The default indent keeps the constant 2-byte writes the compiler
        // turns into plain stores; a variable-length copy is slower for the
        // shallow nesting that is typical.
        if self.fill == b' ' && self.indent.len() == 2 {
            writer.write_str("\n")?;
            for _ in 0..depth {
                writer.write_str("  ")?;
            }
            return Ok(());
        }
        let table = match self.fill {
            b' ' => NEWLINE_SPACES,
            b'\t' => NEWLINE_TABS,
            _ => {
                writer.write_str("\n")?;
                for _ in 0..depth {
                    writer.write_str(self.indent)?;
                }
                return Ok(());
            }
        };
        // The newline and the whole indent in one write; deeper than the
        // table, the rest in further writes.
        let mut left = depth.saturating_mul(self.indent.len());
        let first = left.min(table.len() - 1);
        writer.write_str(&table[..=first])?;
        left -= first;
        while left > 0 {
            let part = left.min(table.len() - 1);
            writer.write_str(&table[1..=part])?;
            left -= part;
        }
        Ok(())
    }

    #[inline]
    fn write_colon<W: Output>(&mut self, writer: &mut W) -> crate::io::Result<()> {
        writer.write_str(": ")
    }
}

/// In-memory sink of `to_vec`. It does not go through `io::Write`, whose
/// `Result` plumbing is pure overhead for a vector.
struct VecWriter {
    bytes: Vec<u8>,
}

impl VecWriter {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }
}

/// In-memory sink of `to_string`: every piece is already a `str`, so the
/// result needs no UTF-8 check.
struct StringWriter {
    text: String,
}

impl StringWriter {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            text: String::with_capacity(capacity),
        }
    }
}

// `VecWriter` and `StringWriter` do not implement `io::Write`, so these impls
// do not overlap the blanket one.
impl sealed::Sealed for VecWriter {}

impl Output for VecWriter {
    #[inline]
    fn write_str(&mut self, text: &str) -> crate::io::Result<()> {
        self.bytes.extend_from_slice(text.as_bytes());
        Ok(())
    }

    #[inline]
    fn write_quoted(&mut self, text: &str) -> crate::io::Result<()> {
        self.bytes.reserve(text.len() + 2);
        self.bytes.push(b'"');
        self.bytes.extend_from_slice(text.as_bytes());
        self.bytes.push(b'"');
        Ok(())
    }
}

impl sealed::Sealed for StringWriter {}

impl Output for StringWriter {
    #[inline]
    fn write_str(&mut self, text: &str) -> crate::io::Result<()> {
        self.text.push_str(text);
        Ok(())
    }

    #[inline]
    fn write_quoted(&mut self, text: &str) -> crate::io::Result<()> {
        self.text.reserve(text.len() + 2);
        self.text.push('"');
        self.text.push_str(text);
        self.text.push('"');
        Ok(())
    }
}

/// Streaming JSON serializer.
///
/// It writes into any [`io::Write`](crate::io::Write) with a layout chosen by
/// its [`Formatter`]: [`Serializer::new`] is compact, [`Serializer::pretty`]
/// is indented, and [`Serializer::with_formatter`] takes a
/// [`PrettyFormatter`] with a custom indent. Serialize through a mutable
/// reference, as with `serde_json`:
///
/// ```
/// use blazingly_json::ser::Serializer;
/// use serde::Serialize;
///
/// let mut serializer = Serializer::pretty(Vec::new());
/// [1, 2].serialize(&mut serializer).unwrap();
/// assert_eq!(serializer.into_inner(), b"[\n  1,\n  2\n]");
/// ```
pub struct Serializer<W, F = CompactFormatter> {
    writer: W,
    formatter: F,
    depth: usize,
}

impl<W> Serializer<W, CompactFormatter> {
    /// A compact serializer: no whitespace between tokens.
    #[must_use]
    pub const fn new(writer: W) -> Self {
        Self {
            writer,
            formatter: CompactFormatter,
            depth: 0,
        }
    }
}

impl<W> Serializer<W, PrettyFormatter<'static>> {
    /// A pretty serializer with two spaces per level, like
    /// [`to_writer_pretty`]. Use [`Serializer::with_formatter`] for another
    /// indent.
    #[must_use]
    pub const fn pretty(writer: W) -> Self {
        Self::with_formatter(writer, PrettyFormatter::new())
    }
}

impl<W, F: Formatter> Serializer<W, F> {
    /// A serializer with the given layout.
    ///
    /// ```
    /// use blazingly_json::ser::{PrettyFormatter, Serializer};
    /// use serde::Serialize;
    ///
    /// let formatter = PrettyFormatter::with_indent(b"    ");
    /// let mut serializer = Serializer::with_formatter(Vec::new(), formatter);
    /// [[1]].serialize(&mut serializer).unwrap();
    /// assert_eq!(serializer.into_inner(), b"[\n    [\n        1\n    ]\n]");
    /// ```
    #[must_use]
    pub const fn with_formatter(writer: W, formatter: F) -> Self {
        Self {
            writer,
            formatter,
            depth: 0,
        }
    }

    /// The writer, for reading what it holds.
    #[must_use]
    pub const fn get_ref(&self) -> &W {
        &self.writer
    }

    /// The writer, mutably. Writing to it between values is possible but the
    /// result is only JSON when what is written keeps the document valid.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Gives back the writer.
    pub fn into_inner(self) -> W {
        self.writer
    }
}

impl<W: Output, F: Formatter> Serializer<W, F> {
    #[inline]
    fn write(&mut self, text: &str) -> Result<()> {
        self.writer.write_str(text).map_err(Error::from)
    }

    #[inline]
    fn indent(&mut self) -> Result<()> {
        self.formatter
            .indent(&mut self.writer, self.depth)
            .map_err(Error::from)
    }

    #[inline]
    fn write_colon(&mut self) -> Result<()> {
        self.formatter
            .write_colon(&mut self.writer)
            .map_err(Error::from)
    }

    #[inline]
    fn write_string(&mut self, value: &str) -> Result<()> {
        // Jump to the next byte that needs escaping eight at a time rather than
        // asking a 256-entry table about every byte. Most strings answer "none"
        // and are then written with their quotes in one reservation.
        match find_string_special(value.as_bytes()) {
            None => self.writer.write_quoted(value).map_err(Error::from),
            Some(first) => self.write_escaped_string(value, first),
        }
    }

    /// `value` has a byte to escape at `first`. Every such byte is ASCII, so
    /// each cut below is on a char boundary.
    fn write_escaped_string(&mut self, value: &str, first: usize) -> Result<()> {
        self.write("\"")?;
        if first > 0 {
            self.write(&value[..first])?;
        }
        self.write(escape_for(value.as_bytes()[first]))?;
        let mut rest = &value[first + 1..];
        while let Some(index) = find_string_special(rest.as_bytes()) {
            if index > 0 {
                self.write(&rest[..index])?;
            }
            self.write(escape_for(rest.as_bytes()[index]))?;
            rest = &rest[index + 1..];
        }
        if !rest.is_empty() {
            self.write(rest)?;
        }
        self.write("\"")
    }

    #[inline]
    fn write_i64(&mut self, value: i64) -> Result<()> {
        self.write(itoa::Buffer::new().format(value))
    }

    #[inline]
    fn write_u64(&mut self, value: u64) -> Result<()> {
        self.write(itoa::Buffer::new().format(value))
    }

    #[inline]
    fn write_f32(&mut self, value: f32) -> Result<()> {
        if value.is_finite() {
            self.write(zmij::Buffer::new().format_finite(value))
        } else {
            self.write("null")
        }
    }

    #[inline]
    fn write_f64(&mut self, value: f64) -> Result<()> {
        if value.is_finite() {
            self.write(zmij::Buffer::new().format_finite(value))
        } else {
            self.write("null")
        }
    }

    #[inline]
    fn begin(&mut self, delimiter: &'static str) -> Result<()> {
        self.write(delimiter)?;
        self.depth += 1;
        Ok(())
    }
}

#[inline]
fn initial_capacity<T: ?Sized>(value: &T, minimum: usize) -> usize {
    if core::mem::size_of::<&T>() > core::mem::size_of::<usize>() {
        let size = core::mem::size_of_val(value).saturating_add(2);
        if size <= 4_096 {
            size.max(minimum)
        } else {
            minimum
        }
    } else {
        minimum
    }
}

/// Serializes a value into a compact byte vector.
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON.
#[inline]
pub fn to_vec<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut serializer = Serializer::new(VecWriter::with_capacity(initial_capacity(value, 128)));
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().bytes)
}

/// Serializes a value into a compact UTF-8 string.
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON.
#[inline]
pub fn to_string<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    let mut serializer = Serializer::new(StringWriter::with_capacity(initial_capacity(value, 128)));
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().text)
}

/// Serializes a value into a pretty-printed byte vector: two spaces per level,
/// byte-identical to `serde_json::to_vec_pretty`.
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON.
pub fn to_vec_pretty<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>> {
    let mut serializer = Serializer::with_formatter(
        VecWriter::with_capacity(initial_capacity(value, 256)),
        TwoSpaces,
    );
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().bytes)
}

/// Serializes a value into a pretty-printed UTF-8 string.
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON.
pub fn to_string_pretty<T: Serialize + ?Sized>(value: &T) -> Result<String> {
    let mut serializer = Serializer::with_formatter(
        StringWriter::with_capacity(initial_capacity(value, 256)),
        TwoSpaces,
    );
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().text)
}

/// Serializes a value into an output writer.
///
/// # Errors
///
/// Returns a serialization error or an error from the output writer.
#[inline]
pub fn to_writer<W: Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    value.serialize(&mut Serializer::new(writer))
}

/// Serializes a value into an output writer, pretty-printed: the layout of
/// [`to_string_pretty`], streamed. The output is byte-identical to
/// `serde_json::to_writer_pretty`.
///
/// ```
/// let mut out = Vec::new();
/// blazingly_json::to_writer_pretty(&mut out, &blazingly_json::json!({"a": [1]})).unwrap();
/// assert_eq!(out, b"{\n  \"a\": [\n    1\n  ]\n}");
/// ```
///
/// # Errors
///
/// Returns a serialization error or an error from the output writer.
pub fn to_writer_pretty<W: Write, T: Serialize + ?Sized>(writer: W, value: &T) -> Result<()> {
    value.serialize(&mut Serializer::with_formatter(writer, TwoSpaces))
}

/// Serializes a value as compact JSON into `buf` and returns the number of
/// bytes written: `&buf[..n]` is the document.
///
/// It never allocates for the output and works without `std`, which makes it
/// the way to serialize on a device with a fixed buffer. The bytes are the same
/// as [`to_vec`]'s. Serializing may still allocate for a value that goes
/// through `Serializer::collect_str` (types that serialize through `Display`,
/// such as `std::net::IpAddr`), and an error is boxed.
///
/// A buffer that is too small is an [`io`](crate::io) error whose
/// [`Error::io_error_kind`] is [`ErrorKind::WriteZero`](crate::io::ErrorKind);
/// the buffer then holds a prefix of the document and the length is not
/// reported. Size it with [`to_vec`] on a test input, or write to an
/// [`io::SliceWriter`](crate::io::SliceWriter) to see how far it got.
///
/// ```
/// let mut buf = [0_u8; 32];
/// let len = blazingly_json::to_slice(&[1, 2, 3], &mut buf).unwrap();
/// assert_eq!(&buf[..len], b"[1,2,3]");
///
/// let mut small = [0_u8; 4];
/// let error = blazingly_json::to_slice(&[1, 2, 3], &mut small).unwrap_err();
/// assert!(error.is_io());
/// ```
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON or
/// when `buf` is too small.
pub fn to_slice<T: Serialize + ?Sized>(value: &T, buf: &mut [u8]) -> Result<usize> {
    let mut serializer = Serializer::new(SliceWriter::new(buf));
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().len())
}

/// Like [`to_slice`], pretty-printed as [`to_string_pretty`] does.
///
/// ```
/// let mut buf = [0_u8; 32];
/// let len = blazingly_json::to_slice_pretty(&[1], &mut buf).unwrap();
/// assert_eq!(&buf[..len], b"[\n  1\n]");
/// ```
///
/// # Errors
///
/// Returns an error when `value` cannot be represented as supported JSON or
/// when `buf` is too small.
pub fn to_slice_pretty<T: Serialize + ?Sized>(value: &T, buf: &mut [u8]) -> Result<usize> {
    let mut serializer = Serializer::with_formatter(SliceWriter::new(buf), TwoSpaces);
    value.serialize(&mut serializer)?;
    Ok(serializer.into_inner().len())
}
/// Clears `buf` and writes compact JSON into it.
///
/// On error the buffer is cleared again so a reused allocation never keeps a
/// partial document. This is the "replace" contract; use [`append_to_vec`] to
/// keep existing bytes.
///
/// # Errors
///
/// Returns a serialization error or an error from writing into `buf`.
#[inline]
pub fn to_vec_reuse<T: Serialize + ?Sized>(buf: &mut Vec<u8>, value: &T) -> Result<()> {
    buf.clear();
    let result = to_writer(&mut *buf, value);
    if result.is_err() {
        buf.clear();
    }
    result
}

/// Appends compact JSON to `buf`.
///
/// On error the buffer is truncated back to its previous length so a failed
/// write does not leave a partial suffix.
///
/// # Errors
///
/// Returns a serialization error or an error from writing into `buf`.
#[inline]
pub fn append_to_vec<T: Serialize + ?Sized>(buf: &mut Vec<u8>, value: &T) -> Result<()> {
    let start = buf.len();
    let result = to_writer(&mut *buf, value);
    if result.is_err() {
        buf.truncate(start);
    }
    result
}

/// Caps the retained allocation of a reusable output buffer.
///
/// A single huge response should not keep every later write on a multi-megabyte
/// vector. `shrink_to` never drops bytes that are already in `buf`.
#[inline]
pub fn limit_capacity(buf: &mut Vec<u8>, max_retained: usize) {
    if buf.capacity() > max_retained {
        buf.shrink_to(max_retained);
    }
}

impl<'a, W: Output, F: Formatter> ser::Serializer for &'a mut Serializer<W, F> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Compound<'a, W, F>;
    type SerializeTuple = Compound<'a, W, F>;
    type SerializeTupleStruct = Compound<'a, W, F>;
    type SerializeTupleVariant = Compound<'a, W, F>;
    type SerializeMap = Compound<'a, W, F>;
    type SerializeStruct = Compound<'a, W, F>;
    type SerializeStructVariant = Compound<'a, W, F>;

    #[inline]
    fn serialize_bool(self, value: bool) -> Result<()> {
        self.write(if value { "true" } else { "false" })
    }

    #[inline]
    fn serialize_i8(self, value: i8) -> Result<()> {
        self.write_i64(i64::from(value))
    }

    #[inline]
    fn serialize_i16(self, value: i16) -> Result<()> {
        self.write_i64(i64::from(value))
    }

    #[inline]
    fn serialize_i32(self, value: i32) -> Result<()> {
        self.write_i64(i64::from(value))
    }

    #[inline]
    fn serialize_i64(self, value: i64) -> Result<()> {
        self.write_i64(value)
    }

    fn serialize_i128(self, value: i128) -> Result<()> {
        self.write(itoa::Buffer::new().format(value))
    }

    #[inline]
    fn serialize_u8(self, value: u8) -> Result<()> {
        self.write_u64(u64::from(value))
    }

    #[inline]
    fn serialize_u16(self, value: u16) -> Result<()> {
        self.write_u64(u64::from(value))
    }

    #[inline]
    fn serialize_u32(self, value: u32) -> Result<()> {
        self.write_u64(u64::from(value))
    }

    #[inline]
    fn serialize_u64(self, value: u64) -> Result<()> {
        self.write_u64(value)
    }

    fn serialize_u128(self, value: u128) -> Result<()> {
        self.write(itoa::Buffer::new().format(value))
    }

    #[inline]
    fn serialize_f32(self, value: f32) -> Result<()> {
        self.write_f32(value)
    }

    #[inline]
    fn serialize_f64(self, value: f64) -> Result<()> {
        self.write_f64(value)
    }

    fn serialize_char(self, value: char) -> Result<()> {
        self.write_string(value.encode_utf8(&mut [0; 4]))
    }

    #[inline]
    fn serialize_str(self, value: &str) -> Result<()> {
        self.write_string(value)
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<()> {
        let mut sequence = self.serialize_seq(Some(value.len()))?;
        for byte in value {
            SerializeSeq::serialize_element(&mut sequence, byte)?;
        }
        SerializeSeq::end(sequence)
    }

    #[inline]
    fn serialize_none(self) -> Result<()> {
        self.serialize_unit()
    }

    #[inline]
    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    #[inline]
    fn serialize_unit(self) -> Result<()> {
        self.write("null")
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.write_string(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<()> {
        // `decimal::serde::number`: the text of a `Decimal` as a bare number.
        // The default `Decimal` goes through the fall-through as a string.
        if name == crate::decimal::DECIMAL_NUMBER_TOKEN {
            return value.serialize(RawValueStrEmitter {
                serializer: self,
                number: true,
            });
        }
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<()> {
        self.begin("{")?;
        self.indent()?;
        self.write_string(variant)?;
        self.write_colon()?;
        value.serialize(&mut *self)?;
        self.depth -= 1;
        self.indent()?;
        self.write("}")
    }

    #[inline]
    fn serialize_seq(self, length: Option<usize>) -> Result<Self::SerializeSeq> {
        self.begin("[")?;
        Ok(Compound::new(self, Kind::Array, length, false))
    }

    fn serialize_tuple(self, length: usize) -> Result<Self::SerializeTuple> {
        self.serialize_seq(Some(length))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        length: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        self.serialize_seq(Some(length))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        length: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        self.begin("{")?;
        self.indent()?;
        self.write_string(variant)?;
        self.write_colon()?;
        self.begin("[")?;
        Ok(Compound::new(self, Kind::Array, Some(length), true))
    }

    #[inline]
    fn serialize_map(self, length: Option<usize>) -> Result<Self::SerializeMap> {
        self.begin("{")?;
        Ok(Compound::new(self, Kind::Object, length, false))
    }

    #[inline]
    fn serialize_struct(self, name: &'static str, length: usize) -> Result<Self::SerializeStruct> {
        if name == RAW_VALUE_TOKEN {
            return Ok(Compound::raw(self, false));
        }
        if name == crate::number::NUMBER_TOKEN {
            return Ok(Compound::raw(self, true));
        }
        self.serialize_map(Some(length))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        length: usize,
    ) -> Result<Self::SerializeStructVariant> {
        self.begin("{")?;
        self.indent()?;
        self.write_string(variant)?;
        self.write_colon()?;
        self.begin("{")?;
        Ok(Compound::new(self, Kind::Object, Some(length), true))
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<()> {
        self.write_string(&value.to_string())
    }

    fn is_human_readable(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Array,
    Object,
    RawValue,
}

#[derive(Clone, Copy, PartialEq)]
enum CompoundState {
    Empty,
    Complete,
    KeyPending,
}

#[derive(Clone, Copy)]
enum Wrapper {
    None,
    Object,
}

/// The state of an array, object or struct a [Serializer] is in the middle of
/// writing. It is the type behind serde's `SerializeSeq`, `SerializeMap` and
/// `SerializeStruct` for this serializer and has no methods of its own.
pub struct Compound<'a, W, F> {
    serializer: &'a mut Serializer<W, F>,
    kind: Kind,
    state: CompoundState,
    wrapper: Wrapper,
    /// A `Kind::RawValue` compound that carries a number's text
    /// rather than a raw JSON value.
    number: bool,
    _length: Option<usize>,
}

impl<'a, W: Output, F: Formatter> Compound<'a, W, F> {
    fn new(
        serializer: &'a mut Serializer<W, F>,
        kind: Kind,
        length: Option<usize>,
        outer_object: bool,
    ) -> Self {
        Self {
            serializer,
            kind,
            state: CompoundState::Empty,
            wrapper: if outer_object {
                Wrapper::Object
            } else {
                Wrapper::None
            },
            number: false,
            _length: length,
        }
    }

    #[inline]
    fn raw(serializer: &'a mut Serializer<W, F>, number: bool) -> Self {
        Self {
            serializer,
            kind: Kind::RawValue,
            state: CompoundState::Empty,
            wrapper: Wrapper::None,
            number,
            _length: Some(1),
        }
    }

    #[inline]
    fn separator(&mut self) -> Result<()> {
        if self.kind == Kind::RawValue {
            return Err(invalid_raw_value());
        }
        if self.state != CompoundState::Empty {
            self.serializer.write(",")?;
        }
        self.serializer.indent()?;
        self.state = CompoundState::Complete;
        Ok(())
    }

    #[inline]
    fn key(&mut self, key: &str) -> Result<()> {
        // A struct field name is a compile-time constant that almost never
        // needs escaping, and it is emitted once per field of every value
        // serialized. In compact output `,"name":` is then three writes
        // instead of five plus an indent call.
        if F::COMPACT && find_string_special(key.as_bytes()).is_none() {
            if self.kind == Kind::RawValue {
                return Err(invalid_raw_value());
            }
            self.serializer
                .write(if self.state == CompoundState::Empty {
                    "\""
                } else {
                    ",\""
                })?;
            self.serializer.write(key)?;
            self.serializer.write("\":")?;
        } else {
            self.separator()?;
            self.serializer.write_string(key)?;
            self.serializer.write_colon()?;
        }
        self.state = CompoundState::KeyPending;
        Ok(())
    }

    #[inline]
    fn finish(self) -> Result<()> {
        if self.kind == Kind::RawValue {
            return if self.state == CompoundState::Complete {
                Ok(())
            } else {
                Err(invalid_raw_value())
            };
        }
        if self.state == CompoundState::KeyPending {
            return Err(Error::message("map key has no value"));
        }
        self.serializer.depth -= 1;
        if self.state != CompoundState::Empty {
            self.serializer.indent()?;
        }
        self.serializer.write(match self.kind {
            Kind::Array => "]",
            Kind::Object => "}",
            Kind::RawValue => unreachable!("raw value handled before delimiter"),
        })?;
        if matches!(self.wrapper, Wrapper::Object) {
            self.serializer.depth -= 1;
            self.serializer.indent()?;
            self.serializer.write("}")?;
        }
        Ok(())
    }
}

impl<W: Output, F: Formatter> SerializeSeq for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    #[inline]
    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.separator()?;
        value.serialize(&mut *self.serializer)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeTuple for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeTupleStruct for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeTupleVariant for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        SerializeSeq::serialize_element(self, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeMap for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    #[inline]
    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        self.separator()?;
        key.serialize(WriteKeySerializer {
            serializer: &mut *self.serializer,
        })?;
        self.serializer.write_colon()?;
        self.state = CompoundState::KeyPending;
        Ok(())
    }

    #[inline]
    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        if self.state != CompoundState::KeyPending {
            return Err(Error::message("map value has no key"));
        }
        self.state = CompoundState::Complete;
        value.serialize(&mut *self.serializer)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeStruct for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    #[inline]
    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        if self.kind == Kind::RawValue {
            let token = if self.number {
                crate::number::NUMBER_TOKEN
            } else {
                RAW_VALUE_TOKEN
            };
            if key != token || self.state != CompoundState::Empty {
                return Err(invalid_raw_value());
            }
            value.serialize(RawValueStrEmitter {
                serializer: &mut *self.serializer,
                number: self.number,
            })?;
            self.state = CompoundState::Complete;
            return Ok(());
        }
        self.key(key)?;
        self.state = CompoundState::Complete;
        value.serialize(&mut *self.serializer)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

impl<W: Output, F: Formatter> SerializeStructVariant for Compound<'_, W, F> {
    type Ok = ();
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        SerializeStruct::serialize_field(self, key, value)
    }

    fn end(self) -> Result<()> {
        self.finish()
    }
}

#[inline]
fn invalid_raw_value() -> Error {
    Error::message("invalid RawValue serialization")
}

/// Writes a raw value's text, or a number's text (checked to be one JSON
/// number token), verbatim.
struct RawValueStrEmitter<'a, W, F> {
    serializer: &'a mut Serializer<W, F>,
    number: bool,
}

macro_rules! reject_raw_value_scalars {
    ($($method:ident($type:ty)),+ $(,)?) => {
        $(
            fn $method(self, _value: $type) -> Result<()> {
                Err(invalid_raw_value())
            }
        )+
    };
}

impl<W: Output, F: Formatter> ser::Serializer for RawValueStrEmitter<'_, W, F> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Impossible<(), Error>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    reject_raw_value_scalars!(
        serialize_bool(bool),
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128),
        serialize_f32(f32),
        serialize_f64(f64),
        serialize_char(char)
    );

    #[inline]
    fn serialize_str(self, value: &str) -> Result<()> {
        if self.number && !crate::number::is_number_token(value.as_bytes()) {
            return Err(crate::number::invalid_number());
        }
        self.serializer.write(value)
    }

    fn serialize_bytes(self, _value: &[u8]) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_none(self) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_some<T: Serialize + ?Sized>(self, _value: &T) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_unit(self) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
    ) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _value: &T,
    ) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<()> {
        Err(invalid_raw_value())
    }

    fn serialize_seq(self, _length: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(invalid_raw_value())
    }

    fn serialize_tuple(self, _length: usize) -> Result<Self::SerializeTuple> {
        Err(invalid_raw_value())
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(invalid_raw_value())
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(invalid_raw_value())
    }

    fn serialize_map(self, _length: Option<usize>) -> Result<Self::SerializeMap> {
        Err(invalid_raw_value())
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStruct> {
        Err(invalid_raw_value())
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(invalid_raw_value())
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, _value: &T) -> Result<()> {
        Err(invalid_raw_value())
    }
}

struct WriteKeySerializer<'a, W, F> {
    serializer: &'a mut Serializer<W, F>,
}

macro_rules! write_key_integer {
    ($($method:ident($type:ty)),+ $(,)?) => {
        $(
            #[inline]
            fn $method(self, value: $type) -> Result<()> {
                let mut buffer = itoa::Buffer::new();
                self.serializer.write_string(buffer.format(value))
            }
        )+
    };
}

impl<W: Output, F: Formatter> ser::Serializer for WriteKeySerializer<'_, W, F> {
    type Ok = ();
    type Error = Error;
    type SerializeSeq = Impossible<(), Error>;
    type SerializeTuple = Impossible<(), Error>;
    type SerializeTupleStruct = Impossible<(), Error>;
    type SerializeTupleVariant = Impossible<(), Error>;
    type SerializeMap = Impossible<(), Error>;
    type SerializeStruct = Impossible<(), Error>;
    type SerializeStructVariant = Impossible<(), Error>;

    #[inline]
    fn serialize_bool(self, value: bool) -> Result<()> {
        self.serializer
            .write_string(if value { "true" } else { "false" })
    }

    write_key_integer!(
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128)
    );

    fn serialize_f32(self, _value: f32) -> Result<()> {
        Err(Error::message("floating-point map keys are not supported"))
    }

    fn serialize_f64(self, _value: f64) -> Result<()> {
        Err(Error::message("floating-point map keys are not supported"))
    }

    #[inline]
    fn serialize_char(self, value: char) -> Result<()> {
        self.serializer.write_string(value.encode_utf8(&mut [0; 4]))
    }

    #[inline]
    fn serialize_str(self, value: &str) -> Result<()> {
        self.serializer.write_string(value)
    }

    fn serialize_bytes(self, _value: &[u8]) -> Result<()> {
        Err(Error::message("byte array map keys are not supported"))
    }

    fn serialize_none(self) -> Result<()> {
        Err(Error::message("null map keys are not supported"))
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<()> {
        Err(Error::message("null map keys are not supported"))
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<()> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<()> {
        self.serializer.write_string(variant)
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<()> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<()> {
        Err(Error::message("complex map keys are not supported"))
    }

    fn serialize_seq(self, _length: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(Error::message("sequence map keys are not supported"))
    }

    fn serialize_tuple(self, _length: usize) -> Result<Self::SerializeTuple> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_map(self, _length: Option<usize>) -> Result<Self::SerializeMap> {
        Err(Error::message("map keys cannot be maps"))
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStruct> {
        Err(Error::message("struct map keys are not supported"))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(Error::message("struct map keys are not supported"))
    }
}

struct KeySerializer;

macro_rules! key_integer {
    ($($method:ident($type:ty)),+ $(,)?) => {
        $(
            #[inline]
            fn $method(self, value: $type) -> Result<Self::Ok> {
                Ok(value.to_string())
            }
        )+
    };
}

impl ser::Serializer for KeySerializer {
    type Ok = String;
    type Error = Error;
    type SerializeSeq = Impossible<String, Error>;
    type SerializeTuple = Impossible<String, Error>;
    type SerializeTupleStruct = Impossible<String, Error>;
    type SerializeTupleVariant = Impossible<String, Error>;
    type SerializeMap = Impossible<String, Error>;
    type SerializeStruct = Impossible<String, Error>;
    type SerializeStructVariant = Impossible<String, Error>;

    #[inline]
    fn serialize_bool(self, value: bool) -> Result<String> {
        Ok(value.to_string())
    }

    key_integer!(
        serialize_i8(i8),
        serialize_i16(i16),
        serialize_i32(i32),
        serialize_i64(i64),
        serialize_i128(i128),
        serialize_u8(u8),
        serialize_u16(u16),
        serialize_u32(u32),
        serialize_u64(u64),
        serialize_u128(u128)
    );

    fn serialize_f32(self, _value: f32) -> Result<String> {
        Err(Error::message("floating-point map keys are not supported"))
    }

    fn serialize_f64(self, _value: f64) -> Result<String> {
        Err(Error::message("floating-point map keys are not supported"))
    }

    #[inline]
    fn serialize_char(self, value: char) -> Result<String> {
        Ok(value.to_string())
    }

    #[inline]
    fn serialize_str(self, value: &str) -> Result<String> {
        Ok(value.to_owned())
    }

    fn serialize_bytes(self, _value: &[u8]) -> Result<String> {
        Err(Error::message("byte array map keys are not supported"))
    }

    fn serialize_none(self) -> Result<String> {
        Err(Error::message("null map keys are not supported"))
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<String> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<String> {
        Err(Error::message("null map keys are not supported"))
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<String> {
        self.serialize_unit()
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<String> {
        Ok(variant.to_owned())
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        value: &T,
    ) -> Result<String> {
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _value: &T,
    ) -> Result<String> {
        Err(Error::message("complex map keys are not supported"))
    }

    fn serialize_seq(self, _length: Option<usize>) -> Result<Self::SerializeSeq> {
        Err(Error::message("sequence map keys are not supported"))
    }

    fn serialize_tuple(self, _length: usize) -> Result<Self::SerializeTuple> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_tuple_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleStruct> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeTupleVariant> {
        Err(Error::message("tuple map keys are not supported"))
    }

    fn serialize_map(self, _length: Option<usize>) -> Result<Self::SerializeMap> {
        Err(Error::message("map keys cannot be maps"))
    }

    fn serialize_struct(
        self,
        _name: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStruct> {
        Err(Error::message("struct map keys are not supported"))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        _variant: &'static str,
        _length: usize,
    ) -> Result<Self::SerializeStructVariant> {
        Err(Error::message("struct map keys are not supported"))
    }
}

/// Serializes directly into an owned [`Value`] without an intermediate string.
///
/// # Errors
///
/// Returns an error when `value` cannot be represented by the supported DOM.
pub fn to_value<T: Serialize>(value: T) -> Result<Value> {
    value.serialize(ValueSerializer)
}

/// A serde serializer whose output is a [`Value`], as
/// `serde_json::value::Serializer`; [`to_value`] is `value.serialize(Serializer)`.
///
/// Named `blazingly_json::value::Serializer`. It builds the tree directly,
/// with no JSON text in between, and keeps what [`to_value`] keeps: an integer
/// of any size exactly, a `Decimal` as its string (as its number text with
/// `arbitrary_precision`), and a `RawValue` as the value its text holds. A
/// non-finite float becomes `null`, and a map key must serialize as a string,
/// a `char`, an integer or a boolean.
///
/// # Examples
///
/// ```
/// use blazingly_json::json;
/// use blazingly_json::value::{Serializer, Value};
/// use serde::Serialize;
///
/// #[derive(Serialize)]
/// struct Point {
///     x: i32,
///     y: i32,
/// }
///
/// let value: Value = Point { x: 1, y: 2 }.serialize(Serializer)?;
/// assert_eq!(value, json!({"x": 1, "y": 2}));
/// # Ok::<(), blazingly_json::Error>(())
/// ```
#[derive(Clone, Copy, Debug, Default)]
pub struct ValueSerializer;

impl ser::Serializer for ValueSerializer {
    type Ok = Value;
    type Error = Error;
    type SerializeSeq = ValueCompound;
    type SerializeTuple = ValueCompound;
    type SerializeTupleStruct = ValueCompound;
    type SerializeTupleVariant = ValueCompound;
    type SerializeMap = ValueCompound;
    type SerializeStruct = ValueCompound;
    type SerializeStructVariant = ValueCompound;

    fn serialize_bool(self, value: bool) -> Result<Value> {
        Ok(Value::Bool(value))
    }

    fn serialize_i8(self, value: i8) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_i16(self, value: i16) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_i32(self, value: i32) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_i64(self, value: i64) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_i128(self, value: i128) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_u8(self, value: u8) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_u16(self, value: u16) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_u32(self, value: u32) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_u64(self, value: u64) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_u128(self, value: u128) -> Result<Value> {
        Ok(Value::from(value))
    }

    fn serialize_f32(self, value: f32) -> Result<Value> {
        self.serialize_f64(f64::from(value))
    }

    fn serialize_f64(self, value: f64) -> Result<Value> {
        Ok(Number::from_f64(value).map_or(Value::Null, Value::Number))
    }

    fn serialize_char(self, value: char) -> Result<Value> {
        Ok(Value::String(value.to_string()))
    }

    fn serialize_str(self, value: &str) -> Result<Value> {
        Ok(Value::String(value.to_owned()))
    }

    fn serialize_bytes(self, value: &[u8]) -> Result<Value> {
        Ok(Value::Array(
            value.iter().copied().map(Value::from).collect(),
        ))
    }

    fn serialize_none(self) -> Result<Value> {
        Ok(Value::Null)
    }

    fn serialize_some<T: Serialize + ?Sized>(self, value: &T) -> Result<Value> {
        value.serialize(self)
    }

    fn serialize_unit(self) -> Result<Value> {
        Ok(Value::Null)
    }

    fn serialize_unit_struct(self, _name: &'static str) -> Result<Value> {
        Ok(Value::Null)
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<Value> {
        Ok(Value::String(variant.to_owned()))
    }

    fn serialize_newtype_struct<T: Serialize + ?Sized>(
        self,
        name: &'static str,
        value: &T,
    ) -> Result<Value> {
        if name == crate::decimal::DECIMAL_TOKEN || name == crate::decimal::DECIMAL_NUMBER_TOKEN {
            return value.serialize(self).map(decimal_value);
        }
        value.serialize(self)
    }

    fn serialize_newtype_variant<T: Serialize + ?Sized>(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        value: &T,
    ) -> Result<Value> {
        let mut map = Map::new();
        map.insert(variant.to_owned(), value.serialize(Self)?);
        Ok(Value::Object(map))
    }

    fn serialize_seq(self, length: Option<usize>) -> Result<ValueCompound> {
        Ok(ValueCompound::array(length, None))
    }

    fn serialize_tuple(self, length: usize) -> Result<ValueCompound> {
        self.serialize_seq(Some(length))
    }

    fn serialize_tuple_struct(self, _name: &'static str, length: usize) -> Result<ValueCompound> {
        self.serialize_seq(Some(length))
    }

    fn serialize_tuple_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        length: usize,
    ) -> Result<ValueCompound> {
        Ok(ValueCompound::array(Some(length), Some(variant.to_owned())))
    }

    fn serialize_map(self, _length: Option<usize>) -> Result<ValueCompound> {
        Ok(ValueCompound::object(None))
    }

    fn serialize_struct(self, name: &'static str, _length: usize) -> Result<ValueCompound> {
        if name == RAW_VALUE_TOKEN {
            return Ok(ValueCompound::raw(ValueCompoundKind::RawValue(None)));
        }
        if name == crate::number::NUMBER_TOKEN {
            return Ok(ValueCompound::raw(ValueCompoundKind::Number(None)));
        }
        Ok(ValueCompound::object(None))
    }

    fn serialize_struct_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
        _length: usize,
    ) -> Result<ValueCompound> {
        Ok(ValueCompound::object(Some(variant.to_owned())))
    }

    fn collect_str<T: fmt::Display + ?Sized>(self, value: &T) -> Result<Value> {
        Ok(Value::String(value.to_string()))
    }
}

/// The `Value` of a `Decimal`, given its text as a `Value::String`: the string
/// (exact, with its scale, and it never fails), or with `arbitrary_precision` a
/// number kept as that text.
fn decimal_value(value: Value) -> Value {
    #[cfg(feature = "arbitrary_precision")]
    if let Value::String(text) = &value {
        if let Some(number) = Number::from_text(Cow::Borrowed(text)) {
            return Value::Number(number);
        }
    }
    value
}

enum ValueCompoundKind {
    Array(Vec<Value>),
    Object(Map<String, Value>),
    RawValue(Option<Value>),
    /// A number kept as text.
    Number(Option<Value>),
}

/// The sequence, map and struct state of [`ValueSerializer`]; not nameable.
#[doc(hidden)]
pub struct ValueCompound {
    kind: ValueCompoundKind,
    pending_key: Option<String>,
    variant: Option<String>,
}

impl ValueCompound {
    fn array(length: Option<usize>, variant: Option<String>) -> Self {
        Self {
            kind: ValueCompoundKind::Array(Vec::with_capacity(length.unwrap_or(0))),
            pending_key: None,
            variant,
        }
    }

    fn object(variant: Option<String>) -> Self {
        Self {
            kind: ValueCompoundKind::Object(Map::new()),
            pending_key: None,
            variant,
        }
    }

    fn raw(kind: ValueCompoundKind) -> Self {
        Self {
            kind,
            pending_key: None,
            variant: None,
        }
    }

    fn push<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        match &mut self.kind {
            ValueCompoundKind::Array(values) => {
                values.push(value.serialize(ValueSerializer)?);
                Ok(())
            }
            ValueCompoundKind::Object(_) => Err(Error::message("expected an array")),
            ValueCompoundKind::RawValue(_) => Err(invalid_raw_value()),
            ValueCompoundKind::Number(_) => Err(crate::number::invalid_number()),
        }
    }

    fn insert<T: Serialize + ?Sized>(&mut self, key: String, value: &T) -> Result<()> {
        match &mut self.kind {
            ValueCompoundKind::Object(values) => {
                values.insert(key, value.serialize(ValueSerializer)?);
                Ok(())
            }
            ValueCompoundKind::Array(_) => Err(Error::message("expected an object")),
            ValueCompoundKind::RawValue(_) => Err(invalid_raw_value()),
            ValueCompoundKind::Number(_) => Err(crate::number::invalid_number()),
        }
    }

    fn finish(self) -> Result<Value> {
        if self.pending_key.is_some() {
            return Err(Error::message("map key has no value"));
        }
        let value = match self.kind {
            ValueCompoundKind::Array(values) => Value::Array(values),
            ValueCompoundKind::Object(values) => Value::Object(values),
            ValueCompoundKind::RawValue(value) => {
                return value.ok_or_else(invalid_raw_value);
            }
            ValueCompoundKind::Number(value) => {
                return value.ok_or_else(crate::number::invalid_number);
            }
        };
        if let Some(variant) = self.variant {
            Ok(Value::Object(Map::from([(variant, value)])))
        } else {
            Ok(value)
        }
    }
}

impl SerializeSeq for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeTuple for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_element<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeTupleStruct for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeTupleVariant for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        self.push(value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeMap for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_key<T: Serialize + ?Sized>(&mut self, key: &T) -> Result<()> {
        if self.pending_key.is_some() {
            return Err(Error::message("map key has no value"));
        }
        self.pending_key = Some(key.serialize(KeySerializer)?);
        Ok(())
    }

    fn serialize_value<T: Serialize + ?Sized>(&mut self, value: &T) -> Result<()> {
        let key = self
            .pending_key
            .take()
            .ok_or_else(|| Error::message("map value has no key"))?;
        self.insert(key, value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeStruct for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        match &mut self.kind {
            ValueCompoundKind::RawValue(output) => {
                if key != RAW_VALUE_TOKEN || output.is_some() {
                    return Err(invalid_raw_value());
                }
                let serialized = value.serialize(ValueSerializer)?;
                let Value::String(raw) = serialized else {
                    return Err(invalid_raw_value());
                };
                *output = Some(crate::from_str(&raw)?);
                Ok(())
            }
            ValueCompoundKind::Number(output) => {
                if key != crate::number::NUMBER_TOKEN || output.is_some() {
                    return Err(crate::number::invalid_number());
                }
                let Value::String(text) = value.serialize(ValueSerializer)? else {
                    return Err(crate::number::invalid_number());
                };
                let number = Number::from_text(Cow::Owned(text))
                    .ok_or_else(crate::number::invalid_number)?;
                *output = Some(Value::Number(number));
                Ok(())
            }
            _ => self.insert(key.to_owned(), value),
        }
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}

impl SerializeStructVariant for ValueCompound {
    type Ok = Value;
    type Error = Error;

    fn serialize_field<T: Serialize + ?Sized>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<()> {
        self.insert(key.to_owned(), value)
    }

    fn end(self) -> Result<Value> {
        self.finish()
    }
}
