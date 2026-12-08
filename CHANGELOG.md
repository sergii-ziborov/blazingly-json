# Changelog

## 0.2.0 (unreleased)

### Breaking

- `Number` is no longer `Copy` (it is still `Clone`). With the
  `arbitrary_precision` feature a number can hold its text, and a feature
  must not remove a trait, so `Copy` goes in every build. Replace copies with
  `.clone()` or borrow the number.
- `Number::is_f64` is no longer a `const fn`.

### Added

- `Number::as_u128`, `Number::from_i128`, `Number::from_u128`,
  `Value::as_u128`, and `FromStr for Number`.
- The `Value` and `Number` visitors accept `visit_i128`/`visit_u128` in the
  64-bit range.

### Changed

- Truncated input is classified as `ErrorCategory::Eof` wherever it is cut,
  like `serde_json`.
