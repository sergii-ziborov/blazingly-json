# Changelog

## 0.2.1 (unreleased)

Big integers are a real feature: an integer outside `i64`/`u64` is read and
written exactly in every build, not only with `arbitrary_precision`. The
release is source-compatible with 0.2.0: nothing is removed or renamed, and
no trait bound is added. One consequence of adding public names, which Rust
counts as a minor change: code that glob-imports `blazingly_json::*` next to
another glob that exports the same name now fails with E0659 ("is ambiguous"),
for `Decimal` (for example `rust_decimal::prelude::*`), `RoundingMode` (for
example `bigdecimal`'s) and `Complex`, `Complex32`, `Complex64` (for example
`num_complex::*`). Import the name explicitly, or name the crate's.

### Added

- `#[derive(JsonObject)]` supports `#[serde(skip_serializing_if = "path")]` (and
  the same under `blazingly`), which was a compile error: the encoder calls
  `path(&self.field)` and leaves the member out, comma included, when it returns
  `true`. A `None` field is still written as `null` unless it is skipped, exactly
  as serde does, so a struct with `skip_serializing_if = "Option::is_none"` on its
  `Option` fields (JSON-RPC `id`, `result` and `error`, most MCP and LSP types)
  can now derive `JsonObject` and writes the same bytes as `serde_json`. A
  differential test (`tests/derive_serde_parity.rs`) compares the encoder and
  both decoders with `serde_json` on JSON-RPC and MCP shaped structs, every
  subset of the optional members, and random values.
- `#[blazingly(omit_none)]` on a `JsonObject` struct: leave every `None` field
  out of the encoded object instead of writing `null`. It is in the `blazingly`
  namespace, so it never changes what serde's `Serialize` writes for the same
  type.
- `#[blazingly(crate = "path")]` on a `JsonObject` struct: the generated code
  names `path` instead of `blazingly_json`, so a dependency renamed in
  `Cargo.toml` (`bj = { package = "blazingly-json" }`) or reached through
  another crate's re-export compiles. Without the attribute the generated code
  is unchanged, token for token (checked against 0.2.0 on a set of structs
  covering every field kind).
- `array_from_reader` / `array_from_reader_with` and `ArrayStream`: the elements
  of a top-level JSON array, streamed from a reader one at a time, without
  buffering the array. For UTF-8 input and any read sizes the stream returns the
  elements and the first error of `from_slice_with::<Vec<T>>` (category,
  message, line, column and byte offset, relative to the whole input), proven by
  a differential test over a corpus, the JSONTestSuite fixtures, every
  truncation, limits and invalid UTF-8, with one-byte, random and large readers,
  and by a fuzz target (`array_stream`, run in CI). `Limits::max_input` bounds
  one element, `max_depth` counts the enclosing array, the other limits apply
  inside each element, and the number of elements is not limited. `WouldBlock`
  resumes, in the middle of an element too, without rescanning it; `Interrupted`
  is retried. Memory is about 260 KB for a 15 MB array of small records and
  about the size of the largest element otherwise (the buffer shrinks after a
  big element; a counting-allocator test checks it). Measured in one process,
  pinned: visiting each of 54,171 records (15 MB) takes 0.91x the time of
  `from_reader::<Vec<Record>>` with 0.9% of its peak heap (262 KB against 30.2
  MB); collecting them into a `Vec` takes 1.12x the time with half the heap.
  It works without `std`.
- `io::Read` in the `io` module: with `std` the re-export of `std::io::Read`;
  without it a minimal `core` trait (implemented for `&[u8]` and `&mut R`),
  like the existing `io::Write` shim, and `ErrorKind::Interrupted` and
  `WouldBlock` for it. Existing code is unaffected.
- `from_reader`, `from_reader_with`, `json_lines`, `json_lines_with`,
  `stream_from_reader` and `stream_from_reader_with` (with `JsonLines` and
  `ReaderStream`) work without `std`, over `io::Read` like `array_from_reader`
  (UART, a flash or socket shim). With `std` nothing changes: the same
  `std::io::Read`, the same `read_to_end` and `take`, the same bytes and errors.
  Without it, `from_reader` reads in growing steps of at most 64 KiB, retries
  `Interrupted`, and stops after `Limits::max_input + 1` bytes like the `std`
  build. The new tests (`tests/reader_io.rs`) run in both builds.
- `to_slice(&value, &mut buf) -> Result<usize>` and `to_slice_pretty`: serialize
  into a caller's buffer without allocating for the output (the pattern of
  `serde-json-core`'s `to_slice`, with the whole serde data model: maps, enums,
  `u128`, shortest floats, `Decimal`), on every build. The bytes are those of
  `to_vec`. A buffer that is too small is an `is_io()` error whose
  `io_error_kind()` is `WriteZero`. `io::SliceWriter` is the sink, usable alone
  with `to_writer`; in a `no_std` build `io::Write` is now also implemented for
  `&mut [u8]` (`std` has it). A counting-allocator test checks that a typed
  value, enums, maps with integer keys, `u128` and `Value` serialize with zero
  allocations; only a value that serializes through `Display` (`collect_str`)
  allocates, and an error is boxed.
- A public `ser` module: `to_writer_pretty`, `PrettyFormatter::with_indent` (and
  `with_indent_str`), `Serializer::with_formatter`, `Serializer::pretty`,
  `get_ref`, `get_mut` and `into_inner`, over two layouts, `CompactFormatter`
  and `PrettyFormatter`. Pretty output is byte-identical to `serde_json`'s,
  with the default two spaces and with any indent (differential test over
  random documents and a typed value that uses every serde data-model shape).
  `Formatter` and `Output` were `#[doc(hidden)]` and unnameable; they are now
  named and **sealed**, so no one can implement a layout that sets
  `Formatter::COMPACT` and breaks the compact fast path, and later changes to
  them are not breaking. Compact output, and the code of a program that does
  not use these items, are unchanged. `to_vec_pretty`, `to_string_pretty` and
  the other free pretty functions keep a zero-sized two-space layout inside, so
  their speed is as before (paired A/B against 0.2.1: within 1%); the public
  `PrettyFormatter` holds its indent in a field and a custom indent made of
  spaces or tabs is written as one slice per line. The free functions (`to_vec`,
  `to_string`, ...) are also reachable as `ser::to_vec` and so on, as in
  `serde_json`.
- `Error::is_syntax`, `is_data`, `is_eof`, `is_limit`, `classify` (the same
  value as `category`) and `io_error_kind`, next to `is_io`, for source
  compatibility with `serde_json` and for framing loops that read more bytes on
  `is_eof`. They agree with `serde_json`'s on a corpus of malformed and
  truncated inputs; `is_limit` has no `serde_json` counterpart (its recursion
  limit is a syntax error, here a separate `Limit` category).
- `tests/thread_safety.rs` also covers `SliceWriter`, `CompactFormatter`,
  `PrettyFormatter`, `Compound` and the `Serializer` instantiations.
- `Decimal`: an exact decimal number for money, with up to 38 significant
  digits and a scale of 0..=38 (like SQL `DECIMAL(38, s)`), in `Copy` 20 bytes
  with no heap use, no new dependency and no allocation in `Decimal` itself (it
  builds for the embedded targets, `riscv32imc` included; the crate as a whole
  still needs the `alloc` feature and, in a final `no_std` binary, a
  `#[global_allocator]`). The digits and the scale are kept as
  written (`19.90` prints back as `19.90`); equality, ordering and hashing are
  by value (`1.50 == 1.5`), `is_identical` also compares the scale, and there is
  no negative zero. `Decimal::from_json_number` and `FromStr` read exactly the
  JSON number grammar (an exponent is applied to the digits; `1e999999999` is an
  error at once, with no work proportional to the exponent). Arithmetic is
  checked: `checked_add`, `checked_sub`, `checked_mul`, an order-independent
  `checked_sum` (wide accumulator), `checked_mul_round` and `checked_div_round`
  (the exact product or quotient, rounded once), `round_dp`, `rescale`,
  `rescale_exact` and `to_minor_units`. Rounding always names a `RoundingMode`
  (`HalfEven`, `HalfAwayFromZero`, `HalfTowardZero`, `AwayFromZero`,
  `TowardZero`, `Ceiling`, `Floor`, with the Java, `rust_decimal` and C# names as
  `#[doc(alias)]`); there is no default and there are no panicking operators.
  `to_text()` prints plain notation into a 41-byte stack buffer, `Display`
  honours width, flags and precision (padding, or rounding half to even).
  Conversions: `From` the integer types up to 64 bits, `TryFrom<i128/u128>`,
  `TryFrom<Decimal>` for `i64/i128/u64/u128` (whole numbers only),
  `from_f64_lossy` and `to_f64_lossy` (named for what they do; no `From<f64>`).
  Checked against `bigdecimal` and `rust_decimal` in `ci/decimal-diff` (a crate
  of its own, so neither is a dependency): about 128 million parse, format,
  arithmetic, rounding and comparison cases without a difference. Flash on
  `riscv32imc` (size probes `decimal` and `decimal_arith`, budgeted in CI):
  parse and print 5 620 bytes, with add, rounded multiply and divide and compare
  17 420; nothing when `Decimal` is not used. README: "Exact decimals for money".
- `Decimal` and serde. **Reading is strict:** a `Decimal` is read from a JSON
  number exactly, with the digits and scale as written and never through an
  `f64` (this crate's text deserializer hands it the number token; so does
  `serde_json`'s `arbitrary_precision`), from an integer (`i64`, `u64`, `i128`,
  `u128`), and from a string in plain notation (`"19.90"`; an exponent in a
  string is a syntax error). A number that reaches it as an `f64` is an error
  (`DecimalErrorKind::InexactFloat`, with a message that does not depend on the
  format), whatever its digits: the paths where that happens are serde's buffers
  (`flatten`, `tag`, `untagged`), `from_value`, `serde_json` without its
  `arbitrary_precision`, and float-only formats such as TOML. The README has the
  table, path by path; every path is exact or an error, and none changes an
  amount silently (a one-entry `{"$serde_json::private::Number":"19.90"}` object
  is the number it holds where serde buffers the input, and an error on the
  direct typed read: always the amount the document spells; with
  `arbitrary_precision`, `from_value` of an integer above `u64` into a `flatten`,
  `tag` or `untagged` target is an error, as in `serde_json`). **Writing is a string:** every serializer writes
  `"19.90"`, scale kept. `decimal::serde::number` (and `::option`) writes a bare
  number through this crate's serializers instead (a string elsewhere), and
  `decimal::serde::lenient` (and `::option`) also reads an `f64` of at most 15
  significant digits and below 2^53 (so a big integer that a reader turned into
  a float is an error, never `1e22`; the limits are documented there). `to_value` and `json!`
  hold `Value::String` (the number text with `arbitrary_precision`) and never
  fail or panic. `Number`, `Value` and `DocValue` have `as_decimal` (exact, `None`
  for an `f64`) and `as_decimal_lossy` (with the 15-digit guard);
  `Number::from_decimal` returns `None` where a `Number` cannot hold the value
  exactly; `Field::decimal` reads an object member; `From<DecimalError> for
  Error`; `#[derive(JsonObject)]` accepts `Decimal` fields (bare, in an `Option` or a
  `Vec`, with no attribute). A field typed with the bare name `Decimal` is
  either this crate's type (strict, through serde) or your own
  `#[derive(JsonObject)]` type of that name, a nested object with exactly the
  0.2.0 behaviour and output: the derive cannot resolve types, so for every
  path ending in `Decimal` except one through `blazingly_json` (which is always
  this crate's type) it generates code that dispatches through a hidden trait
  and the compiler picks, so `Decimal`, `money::Decimal`, a re-export
  (`types::Decimal`) and `crate::Decimal` all work and no
  `#[blazingly(nested)]` is needed. Another crate's `Decimal` (`rust_decimal`,
  `bigdecimal`) needs `#[blazingly(serde)]`, and a field without it gets an
  error that says so. A struct with a `Decimal` value present leaves the
  canonical fast path; an absent or `null` `Option<Decimal>` does not. A map key is the
  plain-notation string, and keys equal by value (`1.5`, `1.50`) collide. The
  deserializer's number scan is not generic, so newtype structs that are not a
  `Decimal` pay nothing: a new `newtype` size probe is smaller than before
  (26 114 bytes on `riscv32imc`, from 26 168) and every other probe is
  unchanged; a struct with a `Decimal` field, parsed and written back, is 32 926
  bytes (`decimal_serde`), against 38 948 with an `f64`.
- Opt-in `float-table` feature (no dependency): the float parser gets `core`'s
  full table of powers of five (651 entries, 10.4 KB) in place of the 129-entry
  table and its composition for large exponents, so Eisel-Lemire covers every
  exponent in one lookup. A number with more than 19 digits is first bracketed
  by two Eisel-Lemire runs (`w` and `w + 1`), as `core` does, and its leading
  digits are read eight at a time. Parsed values are unchanged bit for bit: a
  unit test recomputes the table, and the float differential tests ran 482
  million tokens against `core` with the feature on. Measured in one process,
  pinned, against the default build: 17 digits with a decimal exponent of 65 to
  300 in magnitude 0.56x the time (1.15x `core`'s; the default build 2.1x),
  20 to 40 digits 0.71x (1.13x `core`'s, from 1.6x), `f64` subnormals 0.8x
  (still 1.7x `core`'s), ordinary numbers 0.82x to 0.92x (a 17 MB file of mixed
  floats 0.92x; layout alone moves a result by about 5%, so read that as not
  slower, not as a gain). Flash: +8.4 KB on `thumbv7em`, +8.5 KB on
  `riscv32imc` (`typed_table` size probe). The default build is unchanged,
  flash size included. CI builds, lints and tests it, on the embedded targets
  too, and runs a slice of the long differential.
- Opt-in `simdutf8` feature: `from_slice`, `from_reader` (and the JSON Lines and
  reader streams), `Document::parse_slice` and `JsonObject::decode_slice`
  validate UTF-8 with the `simdutf8` crate (optional, `default-features =
  false`; its `std` feature only with ours). Accepted inputs and every error,
  byte offset included, are unchanged: a failure is checked again with
  `core::str::from_utf8`. The default dependency tree is the same.
  `tests/utf8_validation.rs` runs in both configurations; CI builds, lints and
  tests the feature, with and without `std`, on the embedded targets too.
  Measured in one process, pinned (re-measured by an independent harness, 3 runs
  of 21 reps, default and `-C target-cpu=native` builds): `from_slice` of a 15 MB
  array (5% non-ASCII) +5% to +7% against the default build, `from_reader` +5%
  to +12%,
  `Document::parse_slice` +4% to +19%, a 171-byte message 2% to 7% slower (5 to 15 ns).
- Big integers without a feature. `from_str`, `from_slice`, `from_reader`,
  the streams, `Number::from_str` and `Document::parse` keep an integer outside
  `i64`/`u64` as its exact decimal digits (any length; `Limits::max_number`
  bounds untrusted input) instead of failing with "integer is out of range".
  `Number` holds an integer below 2^120 itself (no allocation) and a larger one as
  its digits (one 48-byte box, and a second allocation beyond 46 digits);
  `Document` points into the input (none). Integers that fit 64 bits take the
  same path as before.
- `Number::as_u128`/`as_i128`, `Value::as_u128`/`as_i128` and the new
  `DocValue::as_u128`/`as_i128` read an integer of up to 128 bits however it
  is stored; `as_f64` rounds a wider one correctly (`None` beyond `f64`);
  `Number::as_str` and `DocValue::number_text` return the digits. The last two
  no longer need `arbitrary_precision`.
- `From<i128>` and `From<u128>` for `Number` and `Value`, and
  `PartialEq<i128>`/`PartialEq<u128>` for `Value`.
- A typed `Number` field (`struct Event { id: Number }`) holds any JSON
  integer and writes it back exactly, in every format this crate writes.
- Opt-in compact error messages: `--cfg blazingly_json_compact_errors`, set by an
  application in `RUSTFLAGS` or `.cargo/config.toml` (a cfg, so no library in the
  tree can turn it on). No message is formatted through `core::fmt`: custom
  validation text is `invalid data`, `invalid type`/`invalid value`/`invalid
  length` name the kind only, `unknown variant`/`unknown field` drop the expected
  list, and field names are kept. The category, line, column and byte offset are
  unchanged.
- `tests/thread_safety.rs` pins at compile time that the public types are `Send`,
  `Sync` and `Unpin` whenever their parameters are, and runs parallel parses
  against the sequential result; `examples/parallel_json_lines.rs` parses a JSON
  Lines file on every core with `std::thread::scope`. README: "Threads" and
  "Embedded targets" (sizes, RAM, stack, `Limits::max_depth` for a small stack).
- CI: `riscv32imc-unknown-none-elf` (built with `-Zbuild-std`), a flash-size
  report with budgets (`ci/size-report.sh`, `ci/size-probe`), and the compact
  error messages.
- `serde_json` parity for `Value`, each checked against `serde_json` doing the
  same thing (`tests/value_parity.rs`): `Eq` and `Hash` for `Value`, and `Hash`
  for `Number` and `Map` (`Number` and `Map` were already `Eq`), so a `Value`
  can be a `HashSet` member or a `HashMap` key; equal values hash the same, and
  `0.0` and `-0.0` hash alike where they are equal. Unlike `serde_json`'s, a
  set keeps `18446744073709551617` and `18446744073709551618` apart: wide
  integers are not rounded to an `f64`. `FromStr` (`"...".parse::<Value>()`,
  as `from_str`), `From<Map<String, Value>>`, `From<Cow<str>>`, `From<&[T]>`,
  `From<[T; N]>`, `FromIterator<T>` (an array) and `FromIterator<(K, V)>` (an
  object; a later duplicate key wins), `Value::as_null`,
  `PartialEq<String>` both ways, `Index`/`IndexMut` by `String` and `&String`
  (the same rules as `&str`), and `Value::sort_all_objects`, a documented
  no-op because a `Map` is always key-sorted. `Value::into_string`,
  `into_array` and `into_object` move the contents out (`serde_json` has no
  such methods). `{:#}` formats a `Value` pretty-printed, the same text as
  `serde_json`'s `{:#}` and `to_string_pretty`, written straight into the
  formatter with no intermediate `String`; `{}` is unchanged. The new
  non-generic functions are `#[inline]`, so they are compiled only where they
  are called: a program that does not call them is unchanged, and every flash
  size probe is byte-identical except `newtype` (see the `RawJson` fix).
- `json!` accepts any expression as an object key, as `serde_json`'s does
  (`KEY: 1`, `names[0]: 1`, `prefix.to_owned() + "_id": 1`); before, only a
  literal or a parenthesized expression was accepted. Literal and
  parenthesized keys expand as before.
- Deserializing from a borrowed `Value`, as in `serde_json`: `serde::Deserializer`
  for `&Value`, so `T::deserialize(&value)` decodes a subtree without consuming
  or cloning the `Value`. It reads what `from_value` reads from the owned value,
  with the same error messages, and strings and object keys are visited as
  borrowed `&str`: a `&str` field (or a `#[serde(borrow)]` `Cow<str>`) points
  into the `Value`, through serde's buffer for tagged and untagged enums too.
  The private types behave as from an owned `Value`: a `Box<RawValue>` gets the
  value written back as compact JSON (as `serde_json`), a `&RawValue` and a
  `RawJson` are an error (a `Value` holds no JSON text to borrow), a `Decimal`
  reads the exact number (a number kept as text is read from that text,
  borrowed), and a number kept as text reaches `deserialize_any` as from the
  owned `Value`. Also `serde::Deserializer` for `Map<String, Value>`,
  `&Map<String, Value>`, `Number` and `&Number` (each as the `Value` holding
  it), and `IntoDeserializer` for `Value`, `&Value`, `Map<String, Value>`,
  `&Map<String, Value>` and `Number`, so serde's `MapDeserializer` and
  `SeqDeserializer` carry them. Tested against `from_value` (same result and
  message), `serde_json`'s `&Value` (typed structs, every enum representation,
  options, maps with integer, boolean and `char` keys, borrowed fields) and,
  with `arbitrary_precision`, `serde_json` with that feature
  (`tests/value_ref.rs`, `tests/ap_differential/tests/value_ref.rs`).
- `value::Serializer`: the serializer behind `to_value`, public as
  `serde_json::value::Serializer` is (`x.serialize(value::Serializer)`), `Copy`,
  `Send` and `Sync`.
- `Complex<T>` (`Complex64`, `Complex32`), in the new `complex` module: a
  complex number with parts of `f32`, `f64`, any primitive integer or
  `Decimal`, `#[repr(C)]` and laid out as `num_complex::Complex`, in `no_std`
  builds too and with no new default dependency.
  - Serde: written as `[re, im]`, the bytes `num_complex` writes for finite
    values (and exactly its bytes in compact formats); a NaN or infinite part
    is the Zarr v3 string `"NaN"`, `"Infinity"` or `"-Infinity"`, never `null`,
    and reads back. Reading is strict: `[re, im]` and `{"re": .., "im": ..}`
    (with mathjs's `"mathjs": "Complex"`), anything else an error with its
    line and column, each part by its own type's rules (`Complex<i32>` refuses
    `1.5`, `Complex<Decimal>` is exact, an `f32` part is rounded once from the
    digits). `with` modules: `complex::serde::finite` (a non-finite part is
    an error), `object` (writes `{"re", "im"}`), `pair` (`[re, im]` only: 11 KB
    less flash than the default on `riscv32imc`), `lenient` (also Python's
    `{"__complex__": ..}` and `"(1+2j)"`, R and MATLAB `"1+2i"`, .NET's
    `Real`/`Imaginary`, other NaN spellings, a bare number) and `interleaved`
    (a `Vec<Complex<T>>` as one flat `[re0, im0, re1, im1, ...]`), each with
    `::option`.
  - `Value::as_complex` and `DocValue::as_complex`; `#[derive(JsonObject)]`
    fields typed `Complex`, `Complex32` or `Complex64` (a user's own
    `JsonObject` type of that name still works as before).
  - Text: `Display` (`1.5-2i`, with precision) and `FromStr` for the forms
    Rust, Python, R and MATLAB print (`"(1+2j)"`, `"3 - 4.5i"`, `"-i"`,
    `"inf+nanj"`), with `ParseComplexError` and its `ParseComplexErrorKind`.
  - Arithmetic: `+`, `-`, `*`, `/` with complex and scalar operands and their
    assign forms, `Neg`, `Sum`, `conj`, `norm_sqr`, `scale`, `unscale`,
    `inv`, `is_nan`, `is_infinite`, `is_finite`, and with `std` `norm`, `arg`,
    `to_polar`, `from_polar`, `cis`. Float division is Smith's algorithm with
    the Baudin-Smith refinement, so it does not overflow where the textbook
    formula does (`(1e200+1e200i) / (1e200+1e200i)` is `1`, not `NaN`).
    Integer and `Decimal` parts get `checked_add`, `checked_sub`,
    `checked_mul`, `checked_neg` and `checked_norm_sqr`, exact for the
    integers (only the result has to fit, through 256 bits for `i128`), and
    `Complex<Decimal>::checked_div_round` rounds each part once.
  - Conversions from and to `T`, `(T, T)` and `[T; 2]`; slices to and from the
    interleaved layout (`from_interleaved`, `extend_from_interleaved`,
    `to_interleaved`, `extend_interleaved`, `interleave`).
  - The `num-complex` feature (optional dependency, without its default
    features): `From` both ways and derive fields typed `num_complex::Complex`.
  - Code that does not use `Complex` does not change: every flash-size probe is
    byte for byte what it was. New probes `complex_serde`, `complex_pair`,
    `complex_vec`, `complex_arith` and `complex_lenient` with CI budgets;
    `ci/complex-diff` (against `num_complex` with `serde_json`, postcard and
    `serde_test`, and division against the exact rational quotient; in CI),
    `ci/complex-bench`, a fuzz target (`complex`, in CI), property tests and
    `examples/complex.rs`.

### Changed
- Parsing an array of wide integers (20 to 40 digits) into a `Value` is
  faster: the digits are read once straight from the parser instead of through
  the number token map (five allocations per number), and an integer below
  2^120 (36 digits and some of 37) is held in the `Number` itself, with no
  allocation. `Number` is still 16 bytes and every integer is still exact.
  Measured two ways, which differ because of what they do with the result.
  In one process, parsing 100,000 such integers and dropping the `Value`
  (14 rounds, one core): 0.25x the time of 0.2.0, 4 times faster (faster in 14
  of 14); an earlier build of this release, before the stack changes below, was
  0.22x and 0.72x the time of `jiter`'s `JsonValue` (16 of 16), and the final
  code is about 6% slower than that build. By an
  independent harness (15 rounds, a process per build and row, pinned to one
  core, paired per round) that also reads every number back with
  `Number::as_str`: 17.5 ms against 52.6 ms, 0.35x (faster in 15 of 15), with
  a peak working set of 13.5 MiB against 17.7, and 0.38x `serde_json` with
  `arbitrary_precision` (15 of 15). That row is still 1.23x `jiter`'s time
  (this crate faster in 1 round of 15) and 2.7x `serde_json`'s `Value`, which
  rounds each integer to an `f64`: `Number::as_str` of an integer below 2^120
  now returns a formatted `Cow::Owned` string (it borrowed before), one
  allocation per call, so a loop that reads the text of every wide integer pays
  for it; `as_u128`, `as_i128`, `Display` and serialization read the integer
  directly and pay nothing. An integer of 2^120 or more still keeps its digits
  (one 48-byte box, and a second allocation for more than 46 digits).
- Reading a `Decimal` from a plain number token (up to 19 digits, no exponent:
  nearly every amount) takes one word-at-a-time scan instead of a digit loop and
  a second pass, and hands the number over packed instead of as text. Measured
  by the same independent harness, on 200,000 `{"id":..,"price":x}` records:
  14.8 ms against 18.8 ms, 0.76x (faster in 14 of 15 rounds); the `Decimal`
  read is 1.25x the time of reading the same field as an `f64` (it was 1.78x),
  and 0.93x that of `serde_json` reading an `f64` (it was 1.19x). Digits and
  scale are exactly as before, as is every error and its position, checked by
  the differential tests against `bigdecimal` and `rust_decimal`. Peak memory is
  unchanged.
- Parsing into a `Value` takes less stack per nesting level than 0.2.0, about
  11% less (x86_64 Windows, optimized: a thread with a 1 MiB stack parses about
  2,760 levels of objects or arrays against 2,442 with 0.2.0; 380 bytes a level
  against 429; with `arbitrary_precision` 3,020 against 2,266). Number and
  string values, and the keys and entries of an object, are read in functions
  of their own, so none of them adds to the frame of every level. Earlier
  builds of this release took 23% more than 0.2.0 (1,985 levels, 529 bytes),
  and 47% more before that (1,655 levels), because the visitor that keeps a
  wide integer out of the token map sat in that frame. On `riscv32imc`
  (`opt-level = "z"`) a level still takes 144 bytes against 0.2.0's 128.
  `tests/stack_depth.rs` pins a per-level budget so that it cannot grow again
  unnoticed: the optimized one (`cargo test --release`, which CI now runs) is
  overflowed by those builds for objects and arrays, the unoptimized one for
  arrays. At the default `max_depth` of 128 the
  parser needs about 49 KB (0.2.0: 55 KB). Speed elsewhere is level with 0.2.0:
  parsing a 76 KB document, a 15 MB array of records and 10 MB of mixed numbers
  into a `Value` is within 4% of it in the same process (medians of 14 rounds,
  the numbers file 1.04x, which is inside what a rebuild alone moves).
- Inputs that used to fail with `integer is out of range` now succeed for
  `Value`, `Number` and `Document`: `from_str::<Value>("18446744073709551616")`,
  `-9223372036854775809`, `2^127 - 1`, and any wider integer. Typed `u64`/`i64`
  targets still report the overflow, typed `u128`/`i128` are as before, and a
  typed `f64`/`f32` rounds. `serde_json`'s `Value` rounds such an integer to an
  `f64`; this crate does not.
- `Number::from_i128` and `Number::from_u128` return `Some` for every value
  (the `Option` is kept for compatibility). `to_value` and `json!` accept every
  `i128`/`u128`, and the `Value` and `Number` visitors accept any
  `visit_i128`/`visit_u128`.
- A `Number` or `Value` holding a 65 to 128 bit integer serializes through
  `serialize_u128`/`serialize_i128`, so `serde_json::to_string` writes the
  exact digits. One wider than 128 bits is written as `serde_json`'s private
  number struct (`{"$serde_json::private::Number":"..."}` from `serde_json`
  without its `arbitrary_precision`, a plain number with it), which this crate
  reads back as the same number. This crate's own serializers write the digits
  either way. `serde_json::to_value` fails on a 65 to 128 bit integer without
  its feature, as it does for a `u128`.
- `deserialize_any` hands an integer outside `i64`/`u64` to a visitor as the
  one-entry token map, as `serde_json` does with `arbitrary_precision` (and as
  this crate already did with its feature). It cannot use `visit_u128`:
  `serde`'s buffer for `untagged`, internally tagged and `flatten` data has no
  128-bit variant, and the token map keeps `Value` and `Number` working there
  (from text and from `from_value`). A typed `u128`/`i128` field still does not
  work in `untagged`, internally tagged and `flatten` data, as in 0.2.0: use a
  `Number` field. `from_str::<serde_json::Value>` of such an integer now gets
  that token object (it was an error), other self-describing value types see
  the same map, and an `untagged` variant that takes a map of strings matches it
  (0.2.0 reported an error; `serde_json` matches an `f64` variant by rounding).
  In-range integers and floats are unchanged, and an `untagged` enum with a
  `u64` variant still matches them.
- A `Number` that holds an integer outside `i64`/`u64` is none of `is_u64`,
  `is_i64` and `is_f64`, and `as_f64` is `None` above `f64::MAX`. Input that
  0.2.0 rejected while parsing can now reach code that unwraps `as_f64`; set
  `Limits::max_number` (the default is unlimited) when the input is untrusted.
- This crate's serializers and `to_value` treat `serde_json`'s private number
  struct as a number in every build, not only with `arbitrary_precision`. Only
  hand-written `Serialize` impls can name it: a `serde_json::Number` from
  `serde_json`'s own feature is now written as a number instead of an object,
  and a struct with that name whose text is not one JSON number is an error.
- Without `arbitrary_precision`, `Value` reads an object that holds that token
  alone, with the digits of an integer outside `i64`/`u64` as its text, as the
  number; any other object with the same key (`{"...Number":"5"}`, `"1.5"`, a
  text that is not a number) stays the object it was, as in 0.2.0, so what
  `to_string` wrote reads back as it was. `Number` accepts only that token map.
  `Document` keeps the object, and `Document::to_value` applies the same rule
  as `Value`. `Limits::max_number` does not cover the text inside this object
  form (`max_string` does).
- JSONTestSuite `i_number_too_big_neg_int`, `i_number_too_big_pos_int` and
  `i_number_very_big_negative_int` are accepted.
- The `arbitrary_precision` feature behaves as in 0.2.0. It now only adds floats
  and `-0` kept as text, and the strict private-token reading.
- The `invalid type` and `invalid value` messages are `serde_json`'s: a float is
  written with the shortest digits (``floating point `1e+300` ``, was a 300-digit
  `1000...0.0`; `5e-324`, was a 327-character `0.000...5`) and a null the type
  did not expect is `null` (was `unit value`). Everything else is the same text.
  This also removes about 11 KB of `core`'s float formatting from a firmware that
  does not print floats itself.
- Errors allocate less: a fixed message is not copied (a syntax error or a
  value of the wrong type is one allocation, the box; a `missing field` or an
  `invalid type` from a visitor is two, was four), and a container whose visitor
  failed no longer builds a second error for its closing bracket. A
  `JsonObject::encode_vec` of a small object is one allocation (was five).
- A `Document` gives back the node capacity it did not use (a parsed
  `medium.json` keeps 120 KB, was 173 KB; a dense array of integers 320 KB, was
  623 KB), reserves `len / 12 + 8` nodes instead of `len / 8 + 4` on a 32-bit
  target, and a flat document no longer allocates the container stack (384 bytes).
- The string scanner and the `Document` digit step use 32-bit words on a 32-bit
  target (64-bit targets compile the same code as before).
- Flash on an embedded target: a typed struct with an `f64` is 12.6 KB smaller
  on `thumbv7em` and `riscv32imc` (`opt-level = "z"`, LTO), a typed struct
  without a float 8.7 KB smaller.
- `Limits::max_depth` documents the stack a level costs and recommends a low
  limit on a small stack.
- Floats that leave the fast paths are parsed in-crate, correctly rounded and without
  `core`'s float parser: Eisel-Lemire over the whole `f64` and `f32` range
  (including subnormals) with an explicit error interval, then an exact comparison
  of the digits (at most 768, as in `core`) with the halfway point in a
  fixed-size big integer for the inputs the interval cannot decide. No heap (a
  token with an exponent of 2^16 or more used to allocate a `String`), no new
  dependency, no `unsafe`, and the fast paths are unchanged. Results are
  bit-identical to `str::parse`: checked on 482 million tokens, each as `f64` and
  `f32` (random, exponent bands, 20 to 5,000 digits, exact halfway points and
  their neighbours, a subnormal's 770-digit halfway point, spelling variants), 0
  differences (`cargo test --release --lib float::slow::tests::differential_long -- --ignored`).
  Hard inputs are faster than before (in-process A/B, pinned to one core, medians of
  three runs): 17 digits outside the table 9% faster, 20 to 40 digits 19%, 17-digit
  subnormals the same as before for `f64` and 2.2x faster for `f32`, exact halfway
  cases 3.8x, 800 digits 2x, a subnormal's 770-digit halfway point 3.3x (and 3.3x
  faster than `core`'s own parser on it); ordinary floats are unchanged. Flash on an
  embedded target: a typed
  struct with an `f64` is another 14.7 KB smaller on `thumbv7em` and 13.3 KB on
  `riscv32imc` (`opt-level = "z"`, LTO), a `Document` 15.2 and 14.4 KB, and no
  `dec2flt` symbol is linked. (`examples/float_hard.rs` times the hard cases against `core`.)
- Numbers read into `Value` and other untyped targets (untagged enums, flatten) are
  scanned once: a float token goes straight to the number converter instead of being
  scanned for its extent first, and the token text is cut from the input instead of
  re-validated. Same-process A/B against `serde_json` (pinned to one core, medians of
  5 runs, busy machine): `Vec<Value>` of integers 0.79x to 0.88x, of floats 0.64x to
  0.92x, `Value::from_str` of a 76 KB document 0.96x to 1.02x. Error texts and
  positions are unchanged.
- An untyped integer of up to 18 digits is read in one loop and handed to the visitor
  as `u64`/`i64`, with no token and no text (a float with such an integer part goes
  straight to the converter); anything else takes the path above, so errors are
  unchanged. Same A/B: `Vec<Value>` of integers 0.85x to 0.97x, of floats 0.87x to
  0.91x, `Value::from_str` of the 76 KB document 1.00x to 1.07x.
- A wide integer sits behind a thin pointer, so `Number` stays 16 bytes (the
  big-integer text would have made it 24) and `Value` 32. With `arbitrary_precision`,
  where floats are text too, `Number` is 24 bytes and `Value` 32. `to_string(&Value)` is
  1.0x to 1.2x of `serde_json` depending on how the benchmark binary is laid out
  (0.99x to 1.24x measured), and `Value::from_str` is unchanged within noise.
- Smaller `Value` and typed builds on embedded targets: the recursive skip functions and
  the untyped float converter are no longer duplicated at their call sites. `riscv32imc`
  `opt-level = "z"`, `ci/size-probe`: typed 40,490 to 38,948 bytes, integer-only typed
  28,572 to 27,042, `Value` 32,778 to 30,864; speed within noise. The untyped integer
  path above then added 390 bytes to `Value` (31,254 now; typed and integer-only typed
  are unchanged).
- Speed against 0.2.0 is neutral where it was re-checked, with one caveat. Typed
  `Vec<u64>` and `to_string(&Value)` read 3% to 7% slower in a benchmark binary that
  links 0.2.0 and the current code side by side, and level with 0.2.0 (1.02x and 1.06x,
  medians of three runs of 21) in one that links ten builds from 0.2.0 to now. The
  serialiser's hot path is unchanged (the wide-integer arm is outlined and cold), no single commit in between moves either number
  reproducibly, and identical sources compile to results that differ by that much when
  other code in the binary changes, so it is code layout and not a regression. These
  two figures should be read as plus or minus 5%.
- `tests/stack_depth.rs` pins that the default `max_depth` (128) parses into a `Value`
  on a 512 KiB thread stack, for arrays and objects, and (in the unoptimized test
  profile) a budget of 3 KB a level for 400 levels of either.

### Fixed

- The `JsonObject` derive wrote the `check_string` limit statements of the
  exact-layout recognizer in a different order on every compilation (a
  `HashSet` was iterated), so the generated code, and the binary, were not
  reproducible. The order is now sorted; behaviour is the same.
- Docs: `#[derive(JsonObject)]` states its 64-field cap (serde has none).
- `Document::parse` of a float with a huge exponent and fraction digits
  (`1.25e-99999999999999999999`) panicked with "attempt to subtract with overflow" in
  builds with overflow checks (debug builds, tests, fuzzing); a release build without
  them gave the right value. Present in 0.2.0. It reads as `0.0` (or an out-of-range
  error for a positive exponent) like `Value` does.
- `examples/parallel_json_lines.rs` reports an error's line and byte offset in the
  whole file, not in the chunk a thread parsed.
- Docs: `Limits::max_depth` says that `Document::to_value` and serializing a
  `DocValue` still recurse once per level. The riscv32imc flash table in the README
  matches `ci/size-probe` (`Value` 31,254, `Document` 22,688).
- `array_from_reader` and `stream_from_reader` gave a different result depending
  on how the reader split malformed input, against their promise of the same
  result however the reader splits it (all three found by a differential run
  over 2.5 million mutated documents). A number or literal followed by junk
  under `Limits::max_input` (`[1aaaaaaaaaaaaaaaaaaaa]` with `max_input(5)`, read
  as `[1` and the rest) was a `Limit` error that dropped the element `1`: it
  is now the element, and the junk the next error, as when the read is not cut.
  A number or literal followed by a byte that is not UTF-8 (`[1x\xff]`, read as
  `[1` and the rest) reported the bad byte and dropped the element, where the
  unsplit read returns it and fails on the `x`. A `"` among the four bytes of a
  `\uXXXX` escape (`["\u12"]`) ended the string early in the framer, so a cut
  there gave `incomplete Unicode escape` where `from_slice` and the unsplit
  stream say `invalid Unicode escape`; the four bytes now belong to the escape.
  `stream_from_reader` had the same three faults in 0.2.0. Only malformed input
  was affected; the category and byte offset of the error were the same in the
  third case.
- With `std` off, the `Display` text of `io::ErrorKind::Other` is `I/O error`
  (it was `writer error` in 0.2.0, when the shim only wrote): `Other` now also
  stands for a failed read. This is the only visible change to the shim's
  existing items.
- `RawJson` could be built in safe code from text that was never validated: its
  `Deserialize` took any borrowed string, so a deserializer that forwards
  `deserialize_newtype_struct` to `deserialize_any` (serde's
  `BorrowedStrDeserializer`, for one: `<RawJson as
  Deserialize>::deserialize(BorrowedStrDeserializer::new("{\"a\":"))`) made a
  `RawJson` of `{"a":`, which `as_raw_value` and `Serialize` then wrote out
  verbatim into the output document. It now takes the private one-entry marker
  map that this crate's deserializer answers with, the handshake `RawValue`
  (and `serde_json`'s `RawValue`) uses, and refuses a bare string. Every
  parser path captures as before (`from_str`, `from_slice`, streams, a
  `&RawValue` as deserializer, `Field::raw`), at the same speed (in-process
  A/B against the code before, pinned, 15 interleaved rounds: a JSON-RPC
  envelope with two `RawJson` fields 0.998x, a 76 KB document 1.003x, 2 MB of
  records as `Vec<RawJson>` 1.016x, a control row 0.979x). The deserializer's
  newtype branch for `RawJson` now hands any newtype visitor the marker map
  instead of a string, which serde's derived newtype visitors reject with less
  code: the `newtype` size probe is 8 bytes smaller on `riscv32imc` (26 438)
  and 32 on `thumbv7em`. Present in 0.2.0.
- With `arbitrary_precision`, `Number` (and so `Value`) equality was not
  transitive: two floats compared by value (`0.0 == -0.0`) and a float against
  a number kept as text by the text the float prints as (`-0.0 == "-0.0"`),
  but `0.0 != "-0.0"`. With the feature a number now is its JSON text
  throughout, as in `serde_json` with its feature: two floats compare by the
  text they print as, which is by their bits, so `Number::from_f64(0.0) !=
  Number::from_f64(-0.0)` and `json!(0.0) != json!(-0.0)` with the feature
  (they are still equal without it). A float still equals a number kept as
  text when that text is how it prints, so what `to_string` writes reads back
  equal. Equality is now an equivalence relation in every build, checked over
  every pair of a pool of numbers built every way there is and over random
  triples, and `Hash` agrees with it (`tests/number_eq_hash.rs`, run with and
  without the feature). Present in 0.2.0.
- `from_value::<Box<RawValue>>` (and a `Box<RawValue>` field read from an owned
  `Value`) failed with "invalid type: newtype struct", where `serde_json` writes
  the value back as compact JSON. It now does the same. A `RawJson` read from a
  `Value` is still an error, now one that says why (a `Value` holds no JSON text
  to borrow) instead of "invalid type: newtype struct". Present in 0.2.0.

## 0.2.0 (2026-12-08)

### Breaking

- `Number` is no longer `Copy` (it is still `Clone`). With the
  `arbitrary_precision` feature a number can hold its text, and a feature
  must not remove a trait, so `Copy` goes in every build. Replace copies with
  `.clone()` or borrow the number.
- `Number::is_f64` is no longer a `const fn`.
- New default `std` feature. Crates that set `default-features = false` must
  now enable `std` or `alloc`; with neither, the build stops with
  "blazingly-json requires the std or the alloc feature".
- `serde` is now a traits-only dependency: this crate no longer turns on
  `serde`'s `derive` feature, which dependents used to get through feature
  unification. Enable `serde = { version = "1", features = ["derive"] }`
  yourself if you derive `Serialize`/`Deserialize`.
- `blazingly-json-derive` 0.2 needs `blazingly-json` 0.2: its generated code
  uses the library's hidden `__private` module (that is what lets it expand
  in a `#![no_std]` crate). The two crates are now released in lockstep, and
  `blazingly-json` depends on exactly the same version of the derive crate.

### Added

- `pub mod dom`: a safe tape DOM, `Document` (`parse`, `parse_with`,
  `parse_slice`, `parse_slice_with`) with borrowed `DocValue` views and the
  `Elements`/`Members` iterators. It accepts exactly what `Value` accepts and
  reports the same errors.
- `StreamDeserializer` and `Deserializer::into_iter` (also without `std`):
  whitespace-separated values in one slice, like `serde_json`'s.
- `from_reader` and `from_reader_with` (`std`).
- `json_lines`, `json_lines_with` and `JsonLines` (`std`): one value per
  line, continuing after a line with a syntax or data error.
- `stream_from_reader`, `stream_from_reader_with` and `ReaderStream` (`std`):
  a value stream from any `std::io::Read`.
- `pub mod io`: `std::io` with `std`, a minimal `Write` shim without it.
- The streams and the `Document` iterators implement `Debug` (without
  requiring it of the item or reader type).
- `no_std` support: the `std` (default) and `alloc` features; without `std`
  the crate is `#![no_std]` and needs only a global allocator. CI builds it
  for `thumbv7em-none-eabihf` and `riscv32imac-unknown-none-elf`.
- `Number::as_u128`, `Number::from_i128`, `Number::from_u128`,
  `Value::as_u128`, and `FromStr for Number`.
- The `Value` and `Number` visitors accept `visit_i128`/`visit_u128` in the
  64-bit range.
- The `arbitrary_precision` feature (also without `std`): floats, `-0` and
  integers outside `i64`/`u64` are kept in `Value`, `Number` and `Document`
  as their exact JSON text and interoperate with `serde_json`'s
  `arbitrary_precision` through its private number token. Adds
  `Number::as_str` and `DocValue::number_text` with the feature. Without the
  feature, oversized integers are still a `Data` error. Deserializing from a
  `Value` visits numbers as `serde_json`'s `Value` does (wide integers as
  `u128`/`i128`, a float in its shortest spelling as `f64`).
- docs.rs builds with all features, so feature-gated items are documented.

### Changed

- The `lexical-core` dependency is gone: floats are parsed by a safe in-crate
  parser (Clinger, Eisel-Lemire, then `core`), correctly rounded for `f64`
  and directly (not through `f64`) for `f32`. A number whose leading
  fraction zeros cancel a huge exponent (`0.000…5e1000010`) keeps its exact
  value.
- `Error` is boxed: 8 bytes instead of 64.
- Truncated input is classified as `ErrorCategory::Eof` wherever it is cut,
  like `serde_json`.
- An unknown string escape (`"\x"`) is located at the character after the
  backslash, like `serde_json` (column 3 for `"\x"`, was 4).
- `from_value::<f32>` rejects a number outside the `f32` range as `Data`, as
  `from_str::<f32>` does, instead of returning infinity.
