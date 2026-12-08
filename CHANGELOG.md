# Changelog

## 0.2.0 (unreleased)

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
