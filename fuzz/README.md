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
```

`parse_value` only requires "did not panic". The other targets also require
that paired public paths return the same success value or both fail.
