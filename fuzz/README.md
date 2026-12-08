# Fuzz targets

Standalone crate (not a workspace member) so stable `cargo test` does not
need libFuzzer.

```text
cargo +nightly install cargo-fuzz
cargo +nightly fuzz run parse_value
cargo +nightly fuzz run from_str_slice
cargo +nightly fuzz run typed_vs_value
cargo +nightly fuzz run raw_paths
cargo +nightly fuzz run codec_paths
cargo +nightly fuzz run swar_scalar
cargo +nightly fuzz run stream
```

`parse_value` only requires "did not panic". The other targets also require
that paired public paths return the same success value or both fail. `stream`
feeds the input to the reader stream with a read-size schedule taken from its
first four bytes (0 means `Interrupted`) and requires the slice stream's
values, first error and offsets.
