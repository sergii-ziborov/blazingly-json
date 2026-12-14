# blazingly-json

[![CI](https://github.com/sergii-ziborov/blazingly-json/actions/workflows/ci.yml/badge.svg)](https://github.com/sergii-ziborov/blazingly-json/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/blazingly-json.svg)](https://crates.io/crates/blazingly-json)

Focused, safe, Tokio-free JSON for MCP, JSON-RPC, API, config, snapshot, and
JSONL workloads.

`blazingly-json` is not an incomplete reimplementation of every
`serde_json` feature. Its supported surface was derived from real call sites
in mcport, Weavatrix Rust, RadioChron, Blazingly, and BlazingAPI, then tested
differentially against `serde_json`.

The general compatible parser is now ahead of `serde_json` on the measured
protocol workloads. The large remaining gain still comes from changing
architecture: borrow the envelope, avoid a mutable DOM, serialize responses
directly, and use an exact schema-aware recognizer where the producer emits a
canonical layout.

Current status: pre-1.0 and published. The crate passes differential and
property tests, Rust 1.78, strict Clippy, rustdoc, packaging, Linux CI, and
Windows CI. It is the engine every crate in the
[Blazingly](https://github.com/sergii-ziborov/blazingly) framework encodes and
decodes with, on every request that carries a JSON body.

## Performance summary

### 0.2.0 against other Rust JSON crates

Local Windows measurements on 8 December 2026, Intel Core Ultra 7 255U pinned
to a performance core (logical processor 0) at high priority, Rust 1.97.1,
`x86_64-pc-windows-gnu`, `opt-level = 3`, LTO, one codegen unit. Each cell is
the median of three run medians; runs disturbed by other processes were
discarded and repeated. Ratios are speed against `serde_json` 1.0.157 (default
features) in the same build; above 1 is faster. sonic-rs 0.5.12 is shown from a
`-C target-cpu=native` build, because it selects SIMD only at compile time.

| Workload | blazingly-json 0.2.0 | serde_json | simd-json 0.19 | sonic-rs 0.5 |
| --- | ---: | ---: | ---: | ---: |
| small borrowed typed message, `from_str` | 1.32x | 1.00x | 0.76x | 1.02x |
| 76.5 KB document into an owned `Value` | 0.98x | 1.00x | 1.07x | 7.00x |
| 76.5 KB document into a read-only `Document` | 6.19x | - | - | - |
| 15 MB `Vec<Record>`, `from_str` | 1.10x | 1.00x | 0.71x | 1.09x |
| 15 MB `Vec<Record>`, `from_reader` (in memory) | 1.56x | 1.00x | - | 1.80x |
| serialize 54,171 records, `to_string` | 1.07x | 1.00x | 0.86x | 0.86x |
| 1,000,000 `u64` into `Vec<u64>` | 1.17x | 1.00x | 0.68x | 0.88x |
| 1,000,000 `f64` into `Vec<f64>` | 1.12x | 1.00x | 0.75x | 0.97x |

Read these with care:

- The generic serde paths are at parity with `serde_json` or modestly ahead,
  not multiples ahead. `from_slice` into `Vec<Record>` is 0.94x, because the
  byte APIs validate UTF-8 inside the timed region.
- `Document` is a read-only tape that borrows unescaped strings from the input.
  Compare it with the input-borrowing trees (simd-json borrowed value 1.79x,
  jiter 1.64x, serde_json_borrow 1.83x) rather than with an owned `Value`.
  sonic-rs's `Value` is still faster (7.00x native, 6.48x default build).
- `from_reader` reads the whole input into memory before parsing, while
  `serde_json::from_reader` parses byte by byte. It is faster but holds the
  whole document.
- Every float in the three test documents (1,216,929 tokens) parses to the
  correctly rounded `f64` in blazingly-json, simd-json, sonic-rs, and jiter.
  `serde_json` without `float_roundtrip` differs by 1-2 ulp on 4.5-9.1% of them.
- In a size probe (parse a small struct, print a field, serialize it back,
  stripped release build) blazingly-json adds 48.6 KB over the baseline,
  against 61.4 KB for `serde_json`, 92 KB for simd-json and 184 KB for sonic-rs.
  Without features its normal dependency tree is `itoa`, `memchr`, `serde`,
  `serde_core`, and `zmij`.
- 0.2.1 re-run of the same harness (same machine, but shared with other builds: every
  run was flagged as disturbed and some rows spread 50% or more, so read the ratios
  only): small typed message 1.27x, owned `Value` 0.99x (simd-json owned 1.02x; an
  in-process A/B of `Value::from_str` alone gave 1.00x to 1.07x), `Value` from
  `from_slice` 1.17x of `serde_json`'s `from_slice`, `Document` 6.16x (sonic-rs
  `Value` 6.85x in the default build, 7.07x native), `Vec<Record>` `from_str` 1.01x
  and `from_slice` 0.89x of `serde_json`'s `from_str` (the `from_slice` row compares
  two entry points: against `serde_json`'s own `from_slice` it is faster),
  `from_reader` 1.75x (sonic-rs 1.78x default, 2.03x native). The remaining
  `from_reader` and `from_slice` gap to sonic-rs is UTF-8 validation, which sonic-rs
  does with `simdutf8`; closing it needs an `unsafe` unchecked `&str` or a new
  dependency.
- Synthetic data on one laptop. Your payload shape will move the ranking.

### 0.1.9 workload snapshots

The sections below are the 0.1.9 snapshot and were not re-run for 0.2.0.

Local Windows measurements on 14 September 2026 (0.1.9), Intel Core Ultra 7 255U,
Rust 1.97.1, `x86_64-pc-windows-gnu`. Each custom harness ran three times
pinned to logical processor 0 at high priority and reports median ranges.
These are workload measurements, not universal parser claims.

### Canonical typed MCP call

A compact `tools/call` recognizer borrows three strings, parses a `u64` and a
boolean, verifies complete consumption, and falls back to the strict
order-independent parser on any mismatch.

| Path | Median range | Speedup over typed `serde_json` |
| --- | ---: | ---: |
| `CanonicalBytesScanner` over ASCII canonical bytes | 29.02-65.44 ns | 6.81-7.44x |
| `CanonicalScanner` over prevalidated `&str` | 28.87-68.12 ns | 6.72-7.15x |
| strict order-independent `JsonCursor` | 233.50-563.57 ns | 0.86-0.87x |
| typed `serde_json` derive | 201.90-487.15 ns | 1.00x |

Both canonical paths allocate zero bytes. The byte and `&str` scanners are
tied on this snapshot. The byte scanner still avoids a complete UTF-8
pre-pass: it matches structural ASCII directly and validates captured ASCII
strings while scanning.

Hand-written `CanonicalScanner` templates stay compact-only. The fastest byte
method `plain_ascii_string` rejects non-ASCII fields. Reordered fields,
escapes, non-ASCII identifiers, and another schema are not treated as errors:
they take the strict `JsonCursor` fallback. On this snapshot that fallback is
behind typed `serde_json`; the ~7x win is the exact recognizer, not the
general parser. Absolute nanoseconds moved with the host; the ratio did not.

### Generated `JsonObject` codec

The derive emits a compact fused try first, then a whitespace-tolerant
declaration-order recognizer that also accepts trailing unknown fields.
Unknown values are skipped with the same escape, surrogate, and UTF-8
rules as the general parser. Nested objects inherit the root layout
instead of retrying compact and spaced at every level. Reordered keys
still fall back. Three pinned `mixed_traffic` / envelope
`competitors_linux` runs:

| Path | Median range | vs typed `serde_json` |
| --- | ---: | ---: |
| `from_json_slice` compact `tools/call` | 30.00-31.80 ns | 3.03-3.36x |
| `from_json_slice` shuffled success mix | 72.80-77.30 ns | 1.25-1.38x |
| `from_json_str` exact JSON-RPC envelope | 39.40-41.70 ns | 3.57-3.82x |
| `from_slice` compact (Serde API) | 77.50-78.40 ns | 1.24-1.30x |
| forced `decode_slice` compact | 86.90-88.90 ns | 1.08-1.16x |
| typed `serde_json` compact `tools/call` | 96.40-100.80 ns | 1.00x |

The shuffled mix includes whitespace, extras, optional present/absent, Unicode,
and escapes. Reorder and escaped strings miss the exact path and still decode.
That is why mixed traffic stays above 1x while remaining far below a compact
hit. Forced `decode_slice` and ordinary `from_slice` are now faster than
`serde_json` on the same borrowed `Cow` model; the general parser no longer
loses that comparison.

### MCP runtime architecture

Borrowed request routing plus direct response serialization compared with
mcport's original owned-`Value` + clone implementation:

| Request | Borrowed path | Original mcport | Speedup |
| --- | ---: | ---: | ---: |
| ping | 180.93-187.72 ns | 620.93-633.49 ns | 3.36-3.48x |
| initialize | 503.17-522.61 ns | 3,290.54-3,330.86 ns | 6.37-6.54x |
| tools/list | 1,119.43-1,944.60 ns | 3,514.73-6,005.89 ns | 3.09-3.48x |
| tools/call | 1,096.79-2,059.47 ns | 3,615.21-7,941.73 ns | 3.25-3.86x |

Allocation measurements for request dispatch:

| Request | Borrowed path | Original mcport |
| --- | ---: | ---: |
| ping | 0 allocations / 0 bytes | 8 allocations / 670 bytes |
| tools/call with owned arguments | 5 allocations / 668 bytes | 27 allocations / 2,702 bytes |
| canonical typed tools/call | 0 allocations / 0 bytes | 27 allocations / 2,702 bytes |

### `RawValue`

`blazingly_json::value::RawValue` implements the common
`serde_json::value::RawValue` contract: borrowed and boxed deserialization,
verbatim serialization, `from_string`, `from_string_unchecked`, `get`,
`into_string`, `to_raw_value`, constants, cloning, and direct deserialization
from `&RawValue`.

Three paired local runs after warm-up produced these ranges
(previous snapshot; not re-run for 0.1.9):

| Workload | Speedup over `serde_json::RawValue` |
| --- | ---: |
| small MCP borrowed parse | 1.22-1.59x |
| small MCP boxed parse | 1.21-1.59x |
| small MCP `from_string` | 1.34-1.54x |
| small MCP verbatim `to_vec` | 1.69-2.36x |
| 1,000,000-number borrowed parse, 6.57 MiB | 1.42-1.79x |
| 1,000,000-number boxed parse | 1.19-1.55x |
| compact protocol-record array borrowed parse | 1.62-2.07x |
| large preallocated writer output | approximately 1.00x |

Large output is memory-bandwidth-bound and is reported as parity, not as a
multiple-times win. For a complete raw document, `RawValue::to_vec` and
`RawValue::write_to` bypass the generic Serde marker path. Embedded raw values
remain compatible with ordinary `to_vec`, `to_writer`, and pretty output.

Allocation measurements:

| Operation | blazingly-json | serde_json |
| --- | ---: | ---: |
| small borrowed parse | 0 | 1 allocation / 8 bytes |
| small boxed parse | 1 allocation / 154 bytes | 2 allocations / 162 bytes |
| `from_string` with reusable capacity | 0 | 1 allocation / 8 bytes |
| 1,000,000-number borrowed parse | 0 | 0 |
| same payload as owned `Vec<u64>` in serde_json | - | 1 allocation + 18 reallocations / 8 MiB live |

The raw parser first tries strict compact numeric-array and flat
protocol-record recognizers. They must consume a complete value; whitespace,
escaping, nesting, or any shape mismatch takes the fully validating general
fallback.

### Compatible API and large payloads

The compatible owned/typed path does not reach a multiple-times speedup.
On this snapshot it is ahead of `serde_json` on every paired row:

| Workload | blazingly-json | serde_json | Difference |
| --- | ---: | ---: | ---: |
| MCP mutable `Value` parse | 875.30-900.41 ns | 947.86-976.96 ns | +8.01% to +8.50% |
| JWT mutable `Value` parse | 1,104.69-1,118.94 ns | 1,130.95-1,142.04 ns | +2.06% to +2.88% |
| MCP typed parse | 514.47-530.05 ns | 602.91-622.53 ns | +17.15% to +17.45% |
| MCP typed encode | 171.20-176.59 ns | 178.18-182.66 ns | +3.43% to +4.60% |
| Weavatrix-like graph parse | 28.18-28.85 us | 32.21-32.90 us | +14.07% to +14.29% |
| Weavatrix-like graph encode | 9.62-9.98 us | 10.92-11.20 us | +12.21% to +13.49% |
| Cargo artifact JSONL parse | 559.40-577.14 ns | 783.59-807.74 ns | +37.39% to +40.12% |

Large-payload MiB/s rows and stripped-exe sizes below are the previous local
snapshot; they were not re-run for this pass.

| Workload | blazingly-json | serde_json | Difference |
| --- | ---: | ---: | ---: |
| 1,000,000 `u64` values | 254.9 MiB/s | 249.8 MiB/s | +2.01% |
| 1,000,000 typed records, 80.98 MiB | 150.1 MiB/s | 147.6 MiB/s | +1.70% |
| 1,000,000 varied MCP `Value` parses | 69.7 MiB/s | 68.0 MiB/s | +2.48% |

Parsing one million owned records makes exactly 2,000,001 allocations and
retains 100.27 MiB with either engine: the owned strings and vectors dominate,
not the parser. Minimal stripped Windows executables are also effectively tied:
990,208 bytes for `blazingly-json` and 989,184 bytes for `serde_json`.

The conclusion is deliberate: replacing `serde_json` with another compatible
owned DOM cannot honestly promise 2-3x less memory or 2-3x more speed. The
canonical and generated `JsonObject` APIs exist to remove that ownership work.

## Usage

```toml
[dependencies]
blazingly-json = { version = "0.2", features = ["derive"] }
serde = { version = "1", features = ["derive"] }
```

### Serde-compatible typed JSON

```rust
use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize, Serialize)]
struct Request<'a> {
    method: &'a str,
    limit: u64,
}

let request: Request<'_> =
    blazingly_json::from_str(r#"{"method":"search","limit":20}"#)?;
let encoded = blazingly_json::to_string(&request)?;
# Ok::<(), blazingly_json::Error>(())
```

### Zero-copy envelope

`RawJson` validates a nested value and borrows its exact input without building
a DOM. The payload is materialized only if a selected handler needs it.

```rust
use blazingly_json::{RawJson, Value};
use serde::Deserialize;

#[derive(Deserialize)]
struct Call<'a> {
    method: &'a str,
    #[serde(borrow)]
    arguments: RawJson<'a>,
}

let call: Call<'_> = blazingly_json::from_str(
    r#"{"method":"query_graph","arguments":{"limit":20}}"#,
)?;
let arguments = call.arguments.deserialize::<Value>()?;
# Ok::<(), blazingly_json::Error>(())
```

### Drop-in-style `RawValue`

The type is available both at `blazingly_json::value::RawValue` and at the
crate root.

```rust
use blazingly_json::value::{to_raw_value, RawValue};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct Input<'a> {
    #[serde(borrow)]
    payload: &'a RawValue,
}

#[derive(Serialize)]
struct Output<'a> {
    payload: &'a RawValue,
}

let input: Input<'_> =
    blazingly_json::from_str(r#"{"payload": { "limit": 20 }}"#)?;
assert_eq!(input.payload.get(), r#"{ "limit": 20 }"#);

let output = blazingly_json::to_string(&Output {
    payload: input.payload,
})?;
assert_eq!(output, r#"{"payload":{ "limit": 20 }}"#);

let owned = to_raw_value(&[1, 2, 3])?;
assert_eq!(owned.get(), "[1,2,3]");
# Ok::<(), blazingly_json::Error>(())
```

### Order-independent protocol cursor

`JsonCursor` visits only routing fields, skips unknown values safely, and validates
the complete document.

```rust
use blazingly_json::JsonCursor;

let mut method = None;
let mut cursor = JsonCursor::from_str(r#"{"jsonrpc":"2.0","method":"ping"}"#);
cursor.object(|request| {
    while let Some(field) = request.next_field()? {
        match field.name() {
            "method" => method = Some(field.string()?),
            _ => field.skip()?,
        }
    }
    Ok(())
})?;
cursor.end()?;
assert_eq!(method.as_deref(), Some("ping"));
# Ok::<(), blazingly_json::Error>(())
```

### Generated schema codec

Describe the message once. The derive emits an order-independent decoder, a
declaration-order recognizer that allows whitespace around tokens and trailing
unknown fields (including optional present/absent), and an encoder.
Both decoders share one field model: logical name, JSON-encoded name, aliases,
presence / null / default, and write rules. Keys that only become equal after
JSON unescaping still collide.

```rust,ignore
use blazingly_json::JsonObject;

#[derive(JsonObject)]
struct Call<'a> {
    method: &'a str,
    limit: u64,
}

let call = Call::from_json_str(r#"{"limit":20,"method":"search"}"#)?;
assert_eq!((call.method, call.limit), ("search", 20));
assert_eq!(call.encode_string()?, r#"{"method":"search","limit":20}"#);
# Ok::<(), blazingly_json::Error>(())
```

Unsupported `serde` / `blazingly` attributes are compile errors. The optional
`derive` feature keeps proc-macro infrastructure out of the core crate.

The encoder writes the same bytes as `serde_json::to_string` for the same
struct, which a differential test checks on JSON-RPC and MCP shaped types: a
`None` field is `null`, and `#[serde(skip_serializing_if = "path")]` calls
`path(&self.field)` and leaves the member out (comma included) when it returns
`true`, as MCP and LSP types do with `Option::is_none`:

```rust,ignore
#[derive(JsonObject)]
struct Request<'a> {
    jsonrpc: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>, // a notification has no `id` member at all
    method: &'a str,
}
```

Two attributes are specific to this crate, in the `blazingly` namespace, so a
type that also derives serde's `Serialize` is not affected by them:

| Attribute | Effect |
|---|---|
| `#[blazingly(crate = "bj")]` | The path the generated code uses for this crate, for a dependency renamed in `Cargo.toml` or re-exported by another crate. serde has `#[serde(crate = ...)]` for the same reason. |
| `#[blazingly(omit_none)]` | Leave every `None` field out of the encoded object instead of writing `null`: a shorthand for `skip_serializing_if = "Option::is_none"` on each `Option` field. |

A struct has at most 64 fields (serde has no such cap); a larger one goes
through the serde path, where every `serde` attribute works.

### Expected-layout recognizer

`CanonicalScanner` matches one frequent compact form. The word *canonical*
here means that expected on-the-wire layout, not cryptographic JSON
canonicalization and not a format for signatures. Use it through
`JsonObject` or as a primitive with a mandatory fallback. A successful
recognizer must consume the complete input.

```rust
use blazingly_json::CanonicalScanner;

let input = r#"{"method":"search","limit":20}"#;
let mut scanner = CanonicalScanner::new(input);
let recognized = (|| {
    scanner.literal(r#"{"method":"#)?;
    let method = scanner.plain_string()?;
    scanner.literal(r#","limit":"#)?;
    let limit = scanner.unsigned()?;
    scanner.literal("}")?;
    scanner.is_finished().then_some((method, limit))
})();

if let Some((method, limit)) = recognized {
    assert_eq!((method, limit), ("search", 20));
} else {
    // Parse with JsonCursor or from_str: the input may still be valid JSON.
}
```

## Supported surface

- `Value`, `Map<String, Value>`, `Number`, and `json!`; `Number` is `Clone`
  but not `Copy` since 0.2.0, and has `as_u128`/`as_i128`, `from_i128`,
  `from_u128`, `as_str` and `FromStr` (one JSON number, no surrounding
  whitespace); an integer of any size is kept exactly (see Big integers);
- `serde_json`'s `Value` construction and conversion surface: `Eq` and
  `Hash` for `Value`, `Number` and `Map` (wide integers stay distinct in a
  `HashSet`), `FromStr`, `From<Map>`, `From<Cow<str>>`, `From<&[T]>`,
  `From<[T; N]>`, `FromIterator` of values (an array) and of key-value pairs
  (an object), `as_null`, `PartialEq<String>`, indexing by `String` and
  `&String`, `sort_all_objects` (a no-op: objects are always key-sorted), and
  `{:#}` for pretty `Display`; `json!` takes any expression as a key; plus
  `into_string`, `into_array` and `into_object`, which `serde_json` lacks;
- `Decimal`: an exact 38-digit decimal for money, read from a JSON number
  without an `f64`, with checked arithmetic and explicit rounding (see Exact
  decimals for money); `Number`, `Value` and `DocValue` have `as_decimal`;
- `Document` and `DocValue` (`dom`): a read-only tape DOM with borrowed
  views, accepting what `Value` accepts and reporting the same errors;
- `from_str`, `from_slice`, `from_str_with`, `from_slice_with`, `from_value`,
  `from_reader`, `json_lines`, `stream_from_reader`, `array_from_reader`, and
  `Deserializer::into_iter` (see Readers and value streams);
- `T::deserialize(&value)` without consuming the `Value`, with `&str` fields
  borrowed from it (the same result and errors as `from_value`), serde
  `Deserializer` for `Map` and `Number` too, `IntoDeserializer` for `Value`,
  `&Value`, `Map`, `&Map` and `Number`, and `value::Serializer` (what
  `to_value` uses), as in `serde_json`;
- `JsonObject::from_json_str_with` / `from_json_slice_with` sharing the same `Limits`;
- `to_string`, pretty/string/vector/writer variants (`to_writer_pretty`,
  `PrettyFormatter::with_indent` and `Serializer::with_formatter` in the
  `ser` module, byte-identical to `serde_json`'s pretty output),
  `to_slice` / `to_slice_pretty` (into a caller's buffer, no allocation,
  also without `std`), `to_vec_reuse`, `append_to_vec`, `limit_capacity`,
  and `to_value`;
- Serde structs, maps, sequences, options, enums, newtypes, and bytes;
- string, boolean, signed, unsigned, float, null, array, and object values;
- access, mutation, indexing, JSON Pointer, and `take`;
- validated borrowed `RawJson`;
- drop-in-style borrowed/boxed `RawValue` and `to_raw_value`;
- routing-oriented `JsonCursor`;
- schema-derived `JsonObject` codecs (`derive` feature);
- expected-layout `CanonicalScanner` and `CanonicalBytesScanner`;
- `ErrorCategory` plus `byte_offset` for Syntax / Data / Eof / Limit / Io; input
  that ends early is `Eof` wherever it is cut (every proper prefix of a valid
  document, as in `serde_json`), a well-formed value of the wrong type or range
  is `Data`, and text decoding
  locates schema errors (missing, unknown and duplicate fields, unknown
  variants) at the same line and column as `serde_json`. Unlike `serde_json`,
  a float too large for `f64` is `Data` for every target (unless
  `arbitrary_precision` is on), an integer outside `i64`/`u64` is `Data` for a
  typed `u64`/`i64` target but kept exactly by `Value`, `Number` and
  `Document` (see Big integers), and a value of the wrong type is still
  checked against `Limits`, so it can be `Limit`;
- `Limits` applied to every parser path;
- strict RFC 8259 parsing with recursion limits and source locations;
- vendored JSONTestSuite `y_`/`n_` fixtures plus a locked `i_` policy;
- coverage-guided fuzz targets in `fuzz/` (nightly / libFuzzer).

Deliberate exclusions:

- JSON5, comments, trailing commas, NaN, and infinities;
- `preserve_order`;
- private `serde_json` implementation details other than the established
  `RawValue` and `arbitrary_precision` number Serde tokens used for
  interoperability.

## Big integers

An integer outside `i64`/`u64` is never rounded and never an error, in every
build (0.2.0 rejected it unless `arbitrary_precision` was on; `serde_json`
rounds it to an `f64`, `jiter` returns a big integer). Integers that fit 64
bits take the same fast path as before and do not allocate.

| | An integer outside `i64`/`u64` |
|---|---|
| `from_str`, `from_slice`, `from_reader`, streams `::<Value>`, `Number::from_str` | an integer below 2^120 is held in the `Number` itself (no allocation); a larger one is kept as its exact digits in one 48-byte box (a second allocation beyond 46 digits), any length |
| `Document::parse` | a node that points into the input (no allocation) |
| `as_u128`, `as_i128` (`Value`, `Number`, `DocValue`) | `Some` when it fits 128 bits, `None` otherwise |
| `as_f64` | correctly rounded; `None` above `f64::MAX` (about 1.8e308) |
| `Number::as_str`, `DocValue::number_text` | the digits (`as_str` borrows them from 2^120 up and formats a new string below that; `number_text` borrows) |
| `to_string`, `to_vec`, `to_writer`, pretty, `Display` | the exact digits |
| `to_value`, `json!`, `From<i128>`, `From<u128>` | exact, for any `i128`/`u128` |
| typed `u128`/`i128` | exact up to the type's range, `Data` beyond |
| typed `u64`/`i64` | `Data` ("integer is out of range"), as before |
| typed `f64`/`f32` | rounded, `Data` when it overflows |

A `Number` field of a typed struct holds any JSON integer, such as a snowflake
or a 256-bit id, and writes it back exactly:

```rust
use blazingly_json::{from_str, to_string, Number};
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
struct Event {
    id: Number,
}

let input = r#"{"id":1606938044258990275541962092341162602522202993782792835301376}"#;
let event: Event = from_str(input)?;
assert_eq!(event.id.as_u128(), None); // wider than 128 bits
assert_eq!(event.id.as_str(), "1606938044258990275541962092341162602522202993782792835301376");
assert_eq!(to_string(&event)?, input);
# Ok::<(), blazingly_json::Error>(())
```

Setting `Limits::max_number` bounds the length of an integer from untrusted
input: an integer of 2^120 or more keeps its digits in one 48-byte box, plus one allocation of its own length beyond 46 digits, in `Value` and `Number`.
`as_u128`/`as_i128` and serialization do not scan a text too long for 128 bits.

Such a `Number` is none of `is_u64`, `is_i64` and `is_f64`, and `as_f64` is
`None` when it is above `f64::MAX`. Code that unwraps `as_f64` on a number from
untrusted input, as it may with `serde_json`'s default `Number`, must set
`Limits::max_number` (the default is unlimited) or handle `None`. The limit
covers the integer as a JSON number, not the token-object form below.

Working with `serde_json` (without its own `arbitrary_precision` feature):

- A 65 to 128 bit integer is serialized as a `u128`/`i128`, so
  `serde_json::to_string` writes the exact digits. `serde_json::to_value`
  cannot hold it and fails, as it does for a `u128`.
- A wider integer is serialized as `serde_json`'s private number struct. It is
  lossless and round-trips through any self-describing format, which a float
  (rounds), a string (loses the number type) or an error (the value cannot be
  logged) would not. `serde_json` writes
  `{"$serde_json::private::Number":"..."}`, which `Value` and `Number` read
  back as the same number, and with its `arbitrary_precision` feature it
  writes the plain JSON number. This crate's serializers write the plain
  digits either way.
- `deserialize_any` hands such an integer to a visitor as that one-entry map,
  as `serde_json` does with its feature, because `serde`'s buffer for
  `untagged`, internally tagged and `flatten` data has no 128-bit variant and
  the map survives it. `Value` and `Number` keep working there, from text and
  from a `Value` (`from_value`) alike. A typed `u128`/`i128` field does not
  (`serde`'s buffer cannot hold one: use a `Number` field in `untagged`,
  internally tagged and `flatten` data). An `untagged` variant of `u64` or
  `f64` does not match such an integer (`serde_json` matches the `f64` one by
  rounding it), and an `untagged` map variant such as `HashMap<String, String>`
  does match it, as the one-entry token map (0.2.0 reported an error).
  `from_str::<serde_json::Value>` of one gives the token object, where
  `serde_json` itself would give a float, and other self-describing value
  types (`toml`, YAML, `serde_value`) see the same map.
- Without `arbitrary_precision`, `Value` reads an object that is the token
  alone, with the digits of an integer outside `i64`/`u64` as its text, as
  that number. Any other object with the same key (`{"...Number":"5"}`,
  `"1.5"`, a text that is not a number) stays the object it was, so what
  `to_string` wrote reads back as it was. `Document` keeps the object too,
  and `Document::to_value` applies the same rule as `Value`. `Number` accepts
  only that token map. With `arbitrary_precision` the token is strict, as in
  0.2.0.

## Exact decimals for money

`Decimal` holds up to 38 significant digits with a scale of 0..=38, like SQL
`DECIMAL(38, s)`: 20 bytes, `Copy`, no heap, no dependency, and it works in
`no_std` builds. It never allocates (the crate itself still needs the `alloc`
feature and, in a final `no_std` binary, a `#[global_allocator]`, like the rest
of it). The value is the digits and the scale
exactly as written: `19.90` keeps its two fraction digits and prints back as
`19.90`. Equality, ordering and hashing are by value (`1.50 == 1.5`);
`is_identical` also compares the scale. Arithmetic is checked (an overflow is
`None`, never a panic or a wrap) and every rounding names a `RoundingMode`:
there is no default and there are no `+`, `-`, `*`, `/` operators.

```rust
use blazingly_json::{Decimal, RoundingMode};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Payment<'a> {
    id: &'a str,
    currency: &'a str,
    amount: Decimal,
    #[serde(default)]
    fee: Option<Decimal>,
}

// A JSON number is read exactly: the digits and the scale as written, never
// through an `f64`. (A JSON string, "1999.90", is read the same way.)
let json = r#"{"id":"p-1","currency":"EUR","amount":1999.90,"fee":0.50}"#;
let payment: Payment = blazingly_json::from_str(json)?;
assert_eq!(payment.amount.to_string(), "1999.90"); // the scale is kept
assert_eq!(payment.amount, "1999.9".parse()?); // equal by value
assert!(!payment.amount.is_identical("1999.9".parse()?)); // not the same scale
let charged = payment.amount.checked_add(payment.fee.unwrap_or_default());
assert_eq!(charged.unwrap().to_string(), "2000.40");

// It is written as a JSON string, scale kept, by every serializer (`serde_json`
// writes the same): a string cannot lose digits in a JavaScript client.
assert_eq!(
    blazingly_json::to_string(&payment)?,
    r#"{"id":"p-1","currency":"EUR","amount":"1999.90","fee":"0.50"}"#
);

// Summing: exact, order-independent (a wide accumulator), `None` only when the
// exact total does not fit 38 digits.
let items = ["19.99", "0.01", "100.00"].map(|s| s.parse::<Decimal>().unwrap());
let total = Decimal::checked_sum(items).expect("overflow");
assert_eq!(total.to_string(), "120.00");
assert_eq!(total.to_minor_units(2, RoundingMode::HalfEven), Some(12_000)); // cents

// VAT: the exact product has four fraction digits; round once, with a named mode.
let net: Decimal = "2.50".parse()?;
let rate: Decimal = "0.05".parse()?;
assert_eq!(net.checked_mul(rate).unwrap().to_string(), "0.1250");
let vat = net.checked_mul_round(rate, 2, RoundingMode::HalfEven).unwrap();
assert_eq!(vat.to_string(), "0.12"); // banker's rounding: the tie goes to the even digit
let vat_up = net.checked_mul_round(rate, 2, RoundingMode::HalfAwayFromZero).unwrap();
assert_eq!(vat_up.to_string(), "0.13");
assert_eq!(net.checked_add(vat).unwrap().to_string(), "2.62");

// Division rounds the exact quotient once: the 120.00 total split three ways.
let share = total.checked_div_round("3".parse()?, 2, RoundingMode::HalfEven);
assert_eq!(share.unwrap().to_string(), "40.00");
# Ok::<(), blazingly_json::Error>(())
```

`RoundingMode` has seven modes, named for what they do to the value:

| mode | 2.5 | -2.5 | 1.6 | 1.1 | other names |
|---|---|---|---|---|---|
| `HalfEven` | 2 | -2 | 2 | 1 | `HALF_EVEN`, `MidpointNearestEven`, banker's rounding |
| `HalfAwayFromZero` | 3 | -3 | 2 | 1 | `HALF_UP`, `MidpointAwayFromZero`, school rounding |
| `HalfTowardZero` | 2 | -2 | 2 | 1 | `HALF_DOWN`, `MidpointTowardZero` |
| `AwayFromZero` | 3 | -3 | 2 | 2 | `UP`, `RoundUp` |
| `TowardZero` | 2 | -2 | 1 | 1 | `DOWN`, `ToZero`, truncation |
| `Ceiling` | 3 | -2 | 2 | 2 | `CEILING`, `ToPositiveInfinity` |
| `Floor` | 2 | -3 | 1 | 1 | `FLOOR`, `ToNegativeInfinity` |

The other names are `#[doc(alias)]` on each variant, so a rustdoc search for
`HALF_UP` finds it. The table above is Java's `RoundingMode` table, and it is
tested through every rounding path: `round_dp`, `rescale`, `to_minor_units`,
`checked_mul_round`, `checked_div_round` (both branches, and a negative
divisor) and `Display` with a precision.

What each way of making a `Decimal` accepts:

| Source | Accepted | Rejected |
|---|---|---|
| `str::parse`, `Decimal::from_json_number(&[u8])` | the JSON number grammar: `19.90`, `-0.5`, `1.50e-2`, `1E+2`, `0` | a syntax error for `+1`, `.5`, `5.`, `01`, `1_000`, a space, `NaN`, `Infinity`, `0x10` |
| the same, limits | 38 digits and a scale of 38: `1e-38`, `99999999999999999999999999999999999999` | out of range beyond them, trailing zeros included (`1.` and 38 zeros); `0e-50` too |
| the same, exponents | applied to the digits: `1.5e2` is `150`, `1e3` is `1000`, `0e999999999` is `0` | `1e999999999` is out of range at once: no loop or allocation depends on the exponent |
| the same, zero | `-0`, `-0.00`, `-0e5` are zero, with the scale written (`0.00`); there is no negative zero | |
| `From<i8..i64, isize, u8..u64, usize>` | always, exact, scale 0 | |
| `TryFrom<i128>`, `TryFrom<u128>` | up to 38 digits | 10^38 and above |
| `Decimal::new(mantissa, scale)`, `from_minor_units(units, scale)` | `from_minor_units(1999, 2)` is `19.99` | `None` for more than 38 digits or a scale above 38 |
| `f64` | `from_f64_lossy` (the shortest text that reads back as the float, normalized: `100.0` is `100`), `to_f64_lossy` (correctly rounded) | no `From<f64>`; `None` for NaN, an infinity or a value out of range; `0.1 + 0.2` is `0.30000000000000004` |
| `TryFrom<Decimal>` for `i64`, `i128`, `u64`, `u128` | whole numbers that fit (`2.00` is `2`) | a fraction or a value outside the type |

`Display` prints plain notation with the exact scale, never an exponent, and
honours width, fill, alignment, `+`, `0` and a precision: a larger precision
pads with zeros (`{:.4}` of `1.5` is `1.5000`) and a smaller one rounds half to
even (`{:.1}` of `1.25` is `1.2`); use `round_dp` for another mode.
`to_text()` gives the same text in a 41-byte stack buffer, so a firmware prints
a `Decimal` without allocating. The sign helpers follow `f64`:
`is_sign_positive` is true for zero (so does `rust_decimal`'s), and
`is_positive`, `is_negative` and `signum` have the mathematical meaning.

### Decimals in JSON and serde

**Writing.** A `Decimal` is written as a JSON string with its scale kept
(`"19.90"`) by every serializer: this crate's, `serde_json`, TOML, CBOR. The
same struct then has one wire format whatever serializes it, and a string cannot
lose digits in a JavaScript client (a bare number does past 15 to 17 digits).
`#[serde(with = "blazingly_json::decimal::serde::number")]` (and
`...::number::option`) writes a bare number instead, `19.90`, through this
crate's serializers, which is what an exact echo of a number-typed API needs;
any other serializer has no way to write an exact bare number and writes the
string. `to_value` and `json!` hold the string too (`Value::String("19.90")`),
which is exact and never fails or panics; with `arbitrary_precision` they hold
the number text. `Number::from_decimal` returns `None` where a `Number` cannot
hold the value exactly: without that feature, anything with a scale.

**Reading is strict.** A `Decimal` is read from a JSON number token exactly (the
digits and scale as written, never converted to an `f64`), from an integer, and
from a string in plain notation (`"19.90"`; an exponent in a string, `"1e5"`, is
a syntax error). It is never read from a binary float: a number that arrives as
an `f64` is an error ("a decimal cannot be read from a binary float"), whatever
its digits. Where a number arrives as an `f64` depends on the path:

| Where the number comes from | Default build | with `arbitrary_precision` |
|---|---|---|
| a typed field, `Option<Decimal>`, `Vec<Decimal>`, a bare `Decimal`, through `from_str`, `from_slice`, `from_reader`, `json_lines`, the streams, `Field::decimal` or a `#[derive(JsonObject)]` field | exact: digits and scale as written | the same |
| a JSON string on any path | exact, plain notation only | the same |
| an integer on any path, 38-digit ones included | exact, scale 0 | the same |
| `#[serde(flatten)]` into a struct with a `Decimal`, `#[serde(tag = "...")]`, `#[serde(untagged)]` (serde buffers the input first) | a fraction or an exponent is an error (inside `untagged`, serde reports only "data did not match any variant") | exact, scale kept |
| `#[serde(flatten)]` into a map, with the `Decimal` a named field of the outer struct | exact (only the unknown keys are buffered) | the same |
| `from_value`, `T::deserialize(&value)`, `Value::as_decimal`, `Number::as_decimal` | a fraction is an error or `None`: a `Value` holds an `f64` | exact, scale kept (but `from_value` into a `flatten`, `tag` or `untagged` target fails for an integer above `u64`, as `serde_json` does: `from_value` visits it as a `u128` and serde's buffer refuses that; read it from text, or into a plain field) |
| `Document`, `DocValue::as_decimal` | a fraction is `None`: the document holds an `f64` | exact |
| `serde_json` without its `arbitrary_precision` | a fraction is an error (its parser makes an `f64`, and not always a correctly rounded one) | not applicable |
| `serde_json` with its `arbitrary_precision` | text: exact; from its `Value`, a number whose text is how its `f64` prints (`-0.5`) is an error, the rest is exact | the same |
| TOML, CSV and other formats that carry a fractional number only as a float | an error; a string is exact | the same |
| CBOR, bincode, postcard (not human-readable) | the string written is exact; a float or an integer from another producer is an error | the same |

Every row either gives the digits that were written or an error. None changes an
amount without saying so. One more shape is read on the buffered rows only: the
one-entry object `{"$serde_json::private::Number":"19.90"}`, which is how
`serde_json` with `arbitrary_precision` hands over a number kept as text, reads
as the number it holds (serde's buffer cannot tell it from a number), while the
direct typed read refuses it as an object. It is always exactly the amount the
document spells, never a different one; do not write amounts that way. (`tests/decimal_serde.rs`, `tests/ap_differential`
and `ci/decimal-diff` run every row, with amounts such as `1.000000000000000001`
and `0.1000000000000000000001` that an `f64` cannot tell from `1` and `0.1`.)
Prefer strings, or keep a `Decimal` out of `flatten`, `tag` and `untagged`
positions. Turning on `arbitrary_precision` to make the buffered rows exact is
possible, but a Cargo feature is on for the whole dependency tree: it also
changes how every `f64` in an `untagged` enum or a `flatten` is read, in code
that never mentions `Decimal`.

Two ways to accept more, both explicit:

- `#[serde(with = "blazingly_json::decimal::serde::lenient")]` (and
  `...::lenient::option`) also reads an `f64`, when its shortest text has at most
  15 significant digits and is below 2^53 (about 9.007e15): exact for any number
  written with at most 15 digits, with the scale of that text (`19.90` becomes
  `19.9`), and an error for 16 or 17 digits. A big integer that a reader turned
  into a float (`serde_json` without `arbitrary_precision` reads
  `10000000000000000000001` as `1e22`) is an error too, not `1e22`. It cannot see
  a fraction written with 16 or more digits whose double prints in 15 or fewer
  (`0.1000000000000000000001` becomes `0.1`), so use it only where the data
  cannot have that many digits.
- `Value::as_decimal_lossy`, `Number::as_decimal_lossy` and
  `DocValue::as_decimal_lossy` apply the same guard.

A `Decimal` as an object key is its string, read in plain notation. Keys that are
equal by value but spelled differently (`"1.5"`, `"1.50"`) are the same key: in a
`HashMap<Decimal, _>` or `BTreeMap<Decimal, _>` the last one read wins and the
others are dropped without an error. Use `String` keys where the text of the key
matters.

`#[derive(JsonObject)]` accepts `Decimal` fields, bare or in an `Option` or a
`Vec`, with no attribute. This crate's `Decimal` is read through the exact serde
path and written as a string. A struct with a `Decimal` value present leaves the
canonical fast path, as it does for any serde field; a required `Decimal`
always does, and an `Option<Decimal>` that is absent or `null` does not. A type
of your own called `Decimal`, itself a `#[derive(JsonObject)]` type, still works
as a nested object exactly as in 0.2.0, however you name it: `Decimal`,
`money::Decimal` or `crate::money::Decimal`. The derive sees only the written
path and does not guess: for every path except one through `blazingly_json` it
generates code that the compiler resolves to whichever type the path names, so
neither the crate's `Decimal` reached through a `use` or a re-export
(`types::Decimal`, `crate::Decimal`) nor your own object needs
`#[blazingly(nested)]` (still accepted, as is `#[blazingly(serde)]`). A path
through `blazingly_json` is always this crate's type, and a `Vec<Decimal>` is
read and written through serde for either type, as in 0.2.0. A `Decimal` from
another crate (`rust_decimal`, `bigdecimal`) is not a `JsonObject`: give the
field `#[blazingly(serde)]`.

`Decimal` is checked against `bigdecimal` over the whole 38-digit range and
against `rust_decimal` where it stays exact (at most 28 digits), by `ci/decimal-diff`:
a crate of its own, outside the workspace and never published, so neither is a
dependency of this one. The run behind this release compared about 128 million
parse, format, add, subtract, multiply, divide, round and compare cases with no
difference, and the library's own property tests check every operation against
a schoolbook big-integer reference.

## Complex numbers

`Complex<T>` (`Complex64`, `Complex32`) is a complex number with `re` and `im`
parts of a float, an integer or a `Decimal`, in `no_std` builds too, with no
new dependency. It is laid out as `num_complex::Complex` (`#[repr(C)]`, the
same field names) and converts to and from it with the `num-complex` feature,
so a program keeps num-complex's math and uses this type at the JSON edge, or
uses it on its own.

```rust
use blazingly_json::{Complex, Complex64};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Point {
    hz: f64,
    z: Complex64,
}

let point = Point { hz: 1e3, z: Complex::new(50.0, -159.15) };
let json = blazingly_json::to_string(&point)?;
assert_eq!(json, r#"{"hz":1000.0,"z":[50.0,-159.15]}"#);

// A NaN or infinite part is a Zarr v3 string, never `null`, and reads back.
let nan = blazingly_json::to_string(&Complex::new(f64::NAN, f64::NEG_INFINITY))?;
assert_eq!(nan, r#"["NaN","-Infinity"]"#);

// The text form, as Rust, Python, R and MATLAB print it.
let z: Complex64 = "(1.5-2j)".parse()?;
assert_eq!(z, Complex::new(1.5, -2.0));
assert_eq!(z.to_string(), "1.5-2i");
# Ok::<(), Box<dyn std::error::Error>>(())
```

What it does that `num_complex` with `serde_json` does not:

- **Non-finite parts survive.** `num_complex` + `serde_json` writes a NaN or
  infinite part as `null`, which then fails to read back (or, through a
  `Value`, reads as a different value). Here it is `"NaN"`, `"Infinity"` or
  `"-Infinity"` (the Zarr v3 convention, also NumPy's and pandas' choice), and
  `complex::serde::finite` turns it into an error instead. Finite values are
  the same bytes `num_complex` writes, and compact formats (postcard, bincode)
  get exactly its bytes, so stored data and other services keep working.
- **One strict default, and a lenient reader for the boundary.** The default
  reads `[re, im]` and `{"re": .., "im": ..}` (with mathjs's
  `"mathjs": "Complex"` tag) and rejects anything else with the line and
  column: an array of 3, a missing or duplicate key, `null`, a bare number.
  `complex::serde::lenient` also reads what Python (`{"__complex__": ...}`,
  `"(1+2j)"`), R and MATLAB (`"1+2i"`), .NET (`Real`/`Imaginary`, with
  `Magnitude`/`Phase` ignored) and the NaN spellings of other tools write.
- **Each part follows its own type.** A `Complex<i32>` refuses `1.5` as an
  `i32` does; a `Complex<Decimal>` is exact; a `Complex<f32>` part is rounded
  once, straight from the digits (never through `f64`).
- **Flat arrays.** `complex::serde::interleaved` reads and writes a
  `Vec<Complex<T>>` as `[re0, im0, re1, im1, ...]`, the layout of FFT
  buffers, I/Q samples and NumPy's `view(float64)`, and
  `complex::{from_interleaved, to_interleaved, interleave}` convert slices.
- **Division that does not overflow.** `/` is Smith's algorithm with the
  Baudin-Smith refinement: `(1e200+1e200i) / (1e200+1e200i)` is `1`, where
  the textbook formula gives `NaN`. Integer and `Decimal` parts get
  `checked_add`, `checked_sub`, `checked_mul` (exact: only the result has to
  fit) and `Complex<Decimal>::checked_div_round`.
- **`Value`, `Document`, the derive and streams.** `Value::as_complex` and
  `DocValue::as_complex` read one without a type to deserialize into;
  `#[derive(JsonObject)]` takes a field typed `Complex` (this crate's, or
  `num_complex::Complex` with the feature); `array_from_reader` streams them.

`with = "complex::serde::pair"` reads `[re, im]` only, which on a small target
leaves out the code that dispatches on every JSON type (11 KB of flash less
than the default in the `complex_pair` probe on `riscv32imc`).

`ci/complex-bench` reads and writes 100,000 values as `[[re, im], ...]`.
The table shows the median of the per-round time ratios on Windows x86-64,
with one pinned logical CPU and 15 interleaved rounds. Each ratio divides
Blazingly's time by the competitor's time. Lower is faster.

| | serde_json (`float_roundtrip`) + num-complex | sonic-rs + num-complex | simd-json + num-complex |
|---|---:|---:|---:|
| read `Complex<f64>` | 0.656 | 0.797 | 0.546 |
| write `Complex<f64>` | 1.027 | 1.048 | 0.826 |
| read `Complex<f32>` | 0.697 | 0.760 | 0.605 |
| write `Complex<f32>` | 1.023 | 0.996 | 0.784 |

The benchmark checks the bit pattern of every decoded component before
timing. All four readers passed for both corpora. The `simd-json` read
includes copying the input into a mutable buffer. An earlier run with the
default serde_json float parser found 17,016 `f64` pairs with differing bits.
The sizes in flash are in "Embedded targets".

## Features and `no_std`

- `std` (default): enables `std::io` and the `std::error::Error` impl.
- `alloc`: the library is `#![no_std]` and needs only a global allocator. Use
  `default-features = false, features = ["alloc"]`. `to_writer`, `Serializer`
  and `RawValue::write_to` stay available through the
  `blazingly_json::io::Write` shim (implemented for `Vec<u8>`, `&mut [u8]`,
  `io::SliceWriter` and `&mut W`), and `from_reader`, `json_lines`,
  `stream_from_reader` and `array_from_reader` through the
  `blazingly_json::io::Read` shim (implemented for `&[u8]` and `&mut R`); with
  `std` those paths are `std::io::Write` and `std::io::Read`. As with
  `serde_json`, a `#![no_std]` crate that implements a shim trait for its own
  type breaks if another crate in the graph enables `std`.
- `derive`: `#[derive(JsonObject)]`. The generated code and `json!` also
  expand in a `#![no_std]` crate.
- `num-complex` (off by default; also without `std`): `From` conversions
  between `Complex<T>` and `num_complex::Complex<T>`, and
  `#[derive(JsonObject)]` fields typed `num_complex::Complex`. It adds the
  [`num-complex`](https://crates.io/crates/num-complex) crate, without its
  default features.
- `arbitrary_precision` (also without `std`): integers outside `i64`/`u64` are
  exact in every build (see Big integers); this feature also keeps a number
  with a fraction or exponent, and `-0`, in `Value`, `Number` and `Document` as
  its JSON text, exactly as written, and writes it back verbatim, so
  `to_string(&from_str::<Value>(s)?)` reproduces every number token. Integers in
  range stay `i64`/`u64` and do not allocate. `as_f64` is `None` for a
  number too large for `f64`, and a float too large for `f64` (`1e400`) is
  accepted instead of being a `Data` error. Text numbers compare as text
  (`1.0 != 1.00`), and so do floats, by the text they print as, as in
  `serde_json` with the feature: `0.0 != -0.0`, and `Number::from_f64(0.5)`
  equals a parsed `0.5` (without the feature floats compare by value, so
  `0.0 == -0.0`). With the feature, a wide integer is always written as the
  token, even when it fits 128 bits.
  Numbers travel as `serde_json`'s private `$serde_json::private::Number`
  token, so values pass to and from `serde_json` with its
  `arbitrary_precision` feature; `serde_json`'s parser respells `-0` as `0`
  and exponents as `e+N`, this crate does not. Typed targets (`f64`, `u64`,
  `u128`, structs) are parsed as without the feature. Like `serde_json`'s,
  the feature changes `deserialize_any` for every visitor: from text, floats
  and wide integers arrive as the one-entry token map, so an untagged enum
  with an `f64` variant no longer matches a float (an untagged `u64` variant
  still matches in-range integers). From a `Value` (`from_value`), as from
  `serde_json`'s `Value`, a wide integer is visited as `u128`/`i128` and a
  float whose text is its `f64`'s shortest spelling (`1.5`, not `1.50` or
  `1e2`) as `f64`; other text numbers are the token map. Because `-0` stays
  a float spelled `-0` (where `serde_json`'s parser reads the integer `0`),
  it always reaches `deserialize_any` as the token map: an internally
  tagged or untagged enum with an `f64` or `i64` field rejects `-0` with
  the feature on. Applications should opt in, not libraries.
  Each text number is one allocation, so set `Limits::max_number` for
  untrusted input (without the feature this applies to integers outside
  `i64`/`u64` only).
- `simdutf8` (off by default; also without `std`): validates UTF-8 with the
  [`simdutf8`](https://crates.io/crates/simdutf8) crate, an optional
  dependency, in `from_slice`, `from_reader`, the JSON Lines and reader streams,
  `Document::parse_slice` and `JsonObject::decode_slice`/`from_json_slice`.
  Nothing else changes: the accepted inputs and every error, its byte offset
  included, are those of the default build (a failure is checked again with
  `core::str::from_utf8`, which says where the input went wrong). It pays off
  on inputs of a few KB and up, such as `from_slice` of a large array and
  `Document::parse_slice`; a message of a few hundred bytes gets 2% to 7%
  slower (measured, 171 bytes), so leave it off for small messages. With `std` the CPU is detected at run time (AVX2, SSE4.2);
  without it `simdutf8` uses the target features the build was compiled for
  (`-C target-feature=+avx2`, or `-C target-cpu=native`) and otherwise falls
  back to `core`'s routine. This crate gets no `unsafe` from it.
- `float-table` (off by default; with and without `std`, no dependency): gives
  the float parser `core`'s full table of powers of five, 651 entries and
  10.4 KB, in place of the default 129 entries (2 KB, decimal exponents
  `-64..=64`) plus a composition for the rest. Eisel-Lemire then finds `5^q`
  for every exponent in one lookup: a number with a large exponent
  (`1.7976931348623157e308`, `2.2250738585072014e-308`) no longer takes the
  slow path, and a number with more than 19 digits is first tried with two
  Eisel-Lemire runs (the first 19 digits, and one more in the last place), as
  `core` does, and read with eight digits at a time. The result is the same bit
  for bit: a unit test recomputes the table, and the float differential tests
  (482 million tokens) compare the parser with `core`'s `str::parse`. Measured
  against the default build in one process, pinned: 17-digit numbers with a
  decimal exponent of 65 to 300 in magnitude take 0.56x the time (1.15x `core`'s;
  2.1x it without the feature), 20 to 40 digit numbers 0.71x, `f64` subnormals
  0.8x (still 1.7x `core`'s), and ordinary numbers 0.82x to 0.92x (layout alone
  moves a result by about 5%: not slower, not a promised gain). It costs 8.4 KB of flash on `thumbv7em` and 8.5 KB on
  `riscv32imc` (see "Embedded targets"), so a firmware that parses only
  small or ordinary numbers should leave it off. The default build is
  unchanged: same code, same flash size on every probe.

CI builds the library for `thumbv7em-none-eabihf` and
`riscv32imac-unknown-none-elf` without `std`, and for `riscv32imc-unknown-none-elf`
(ESP32-C3 class: no atomics, no unaligned loads) with `-Zbuild-std`.

### Embedded targets

Sizes are from the firmware-shaped probes in `ci/size-probe` (a linked
`#![no_main]` binary, `opt-level = "z"`, LTO, `panic = "abort"`; `ci/size-report.sh`
prints the table and CI runs it). Flash is code plus read-only data, in bytes,
for a serde-derive struct with an `f64` (typed), the same without the float
(typed int), a parse into `Value` and a parse into `Document`, on
`riscv32imc-unknown-none-elf`:

| probe | 0.2.1 before this work | now | `serde_json` | `serde-json-core` |
|---|---:|---:|---:|---:|
| typed (parse and write back) | 66 438 | 39 220 | 33 902 | 42 505 |
| typed int | 37 138 | 27 312 | 33 182 | 7 955 |
| `Value` | 48 396 | 34 792 | 17 486 | n/a |
| `Document` | 40 396 | 22 688 | n/a | n/a |

`Decimal` (see "Exact decimals for money") costs nothing until it is used: the
`newtype` probe, two serde newtype structs (`struct Seq(u64)`,
`struct Dev<'a>(&'a str)`) and no `Decimal`, is 26 446 bytes on `riscv32imc`
and 24 962 on `thumbv7em`. The same probe was 26 168 and 24 766 before the type
existed, and 26 114 and 24 762 with it: the rest is the in-place read of wide
integers into a `Value`, not `Decimal`. (The deserializer's number scan is not
generic, so a newtype struct that is not a `Decimal` does not instantiate it.)
The `decimal` probe parses a JSON number and prints it
back through `to_text()`: 5 620 bytes on `riscv32imc` and 5 662 on `thumbv7em`.
The `decimal_arith` probe adds a checked add, a rounded multiply, a rounded
divide and a comparison to that: 17 420 bytes on `riscv32imc` and 14 422 on
`thumbv7em`. The `decimal_serde` probe is the typed struct with a `Decimal`
where `typed` has an `f64`, parsed and written back: 33 188 bytes on
`riscv32imc` and 30 708 on `thumbv7em`, against 39 220 and 35 118 for the `f64`.
The `float-table` feature (the `typed_table` probe) adds the rest of `core`'s
power table: typed grows from 39 220 to 47 736 bytes on `riscv32imc` and from
35 118 to 43 502 on `thumbv7em`.
On `riscv32imc`, the probes above that do not use `Complex` fit within the
same flash budgets after adding the type. A struct with a `Complex<f32>` field in
place of the `f64` (`complex_serde`), parsed and written back, is 55 054 bytes
on `riscv32imc` and 47 734 on `thumbv7em`: the default reads both the array
and the object form, so it asks for "any" value and links the general number
path and, on a target without an FPU for `f64`, its soft-float routines. With
`with = "complex::serde::pair"` (`complex_pair`, `[re, im]` only) it is 43 998
and 38 186, against 40 108 and 34 698 for a plain `(f32, f32)` tuple: the rest
is the `f32` rounded once from the digits and the `"NaN"` and `"Infinity"`
words. Eight bins as an interleaved array, parsed, scaled and written back
(`complex_vec`), are 40 364 and 35 234; multiply, divide, conjugate and
`norm_sqr` on `Complex<f32>` without JSON (`complex_arith`) are 2 762 and 292
(the difference is soft float on `riscv32imc`); the `lenient` reader of two
values (`complex_lenient`) is 53 432 and 47 888.

`serde_json` without `float_roundtrip` does not round floats correctly;
this crate does, with its own parser (about 2.7 KB of the flash above on
`thumbv7em`, 3.6 KB on `riscv32imc`) instead of `core`'s, whose float parser,
with its 10 KB power table, would add 13 to 16 KB. The rest of what a build
links is up to you:

- **Error messages.** `serde`'s default text for a wrong-typed number links
  `core`'s float formatting (about 11 KB). This crate writes it with its own
  code, in `serde_json`'s wording, so a firmware that does not print floats
  itself does not pay for it. To drop the formatting of values altogether, an
  application (never a library) can set `--cfg blazingly_json_compact_errors`
  in `RUSTFLAGS` or `.cargo/config.toml`:

  ```toml
  [build]
  rustflags = ["--cfg", "blazingly_json_compact_errors"]
  ```

  Messages then name the kind and keep field and variant names, and drop the
  values and the "expected" lists (`invalid type: floating point`,
  `invalid length 1`, ``unknown field `c` ``); `serde::de::Error::custom` text
  becomes `invalid data`. `Error::category`, `line`, `column` and `byte_offset` are
  unchanged, and they are what code should handle an error by.
- **RAM.** A `Document` reserves its node tape up front: `len / 8 + 4` nodes on
  a 64-bit host, `len / 12 + 8` on a 32-bit target (a node is 16 bytes), and
  gives back what it did not use, so a parsed `Document` keeps about its
  document's size: 120 KB for the 76.5 KB `medium.json` (it kept 173 KB).
  A flat document does not allocate the container stack at all, and
  `JsonObject::encode_vec` is one allocation for a small object, like
  `to_vec`. Serialize into a buffer you keep with `to_vec_reuse` to allocate
  nothing. `from_str` into a struct that borrows its strings allocates
  nothing.
- **Stack.** Parsing into `Value` recurses: 160 bytes a level on `thumbv7em`,
  144 on `riscv32imc` (`opt-level = "z"`), so the default `max_depth` of 128 can
  take 20 KB. Set `Limits::DEFAULT.max_depth(16)` (or whatever your stack
  allows) on a small stack: deeper input is then a `Limit` error instead of a
  stack overflow. On x86_64, optimized, a level takes about 380 bytes (a thread
  with a 1 MiB stack parses about 2,760 levels); the embedded figures above were
  measured before 0.2.1 and not repeated. `Document` parses without recursion.
- **Floats.** `f32` fields are parsed and rounded from the digits without
  going through `f64`, which matters on a chip with no (or a single-precision)
  FPU. `Value` and `Document` store `f64`.

## Threads

blazingly-json has no global, static or thread-local state and uses no interior
mutability. Every public type is `Send + Sync` whenever its type parameters
are: `Value`, `Number`, `Limits`, `Error`, `Document`, `DocValue`,
`Deserializer`, `JsonLines<R, _>`, `ReaderStream<R, _>`, `ArrayStream<R, _>`,
`Serializer<W, _>` and
the rest. The item type of a stream never restricts it. A `&Document` or
`&Value` can be shared across threads, and independent parses never contend,
so parsing scales with cores, for example over chunks of a JSON Lines file with
`std::thread::scope` (`examples/parallel_json_lines.rs`). The guarantees are
checked at compile time in `tests/thread_safety.rs`. `Error` is not
`UnwindSafe` because it can wrap a `std::io::Error`.

## Readers and value streams

- `Deserializer::into_iter` (also without `std`): whitespace-separated values
  in one slice, with `serde_json`'s `StreamDeserializer` semantics up to the
  first error, after which it stops.
- `from_reader` / `from_reader_with` (also without `std`): read to the end, then parse
  like `from_slice`. `Limits::max_input` bounds the bytes read.
- `stream_from_reader` / `stream_from_reader_with` (also without `std`): values from a
  reader that may never end. They give the same values, first error and
  positions as `Deserializer::into_iter` over the same bytes, however the
  reader splits them; `max_input` bounds each value.
- `json_lines` / `json_lines_with` (also without `std`): one value per line; a bad line is
  reported and the stream goes on.
- `array_from_reader` / `array_from_reader_with` (also without `std`): the
  elements of a top-level array, one at a time (next section).

The reader functions read in 64 KiB pieces, so they do not need a
`BufReader`. Values must own their data (`DeserializeOwned`; `Box<RawValue>`
works).

### Streaming a top-level array

`from_reader::<Vec<T>>` holds the whole input and the whole result.
`array_from_reader` returns each element as soon as it is complete, so a
multi-gigabyte array of records costs the memory of one record:

```rust
use blazingly_json::{array_from_reader, Value};

let input = b"[{\"id\":1},\n {\"id\":2}]\n";
let mut ids = Vec::new();
for item in array_from_reader::<_, Value>(&input[..]) {
    ids.push(item?["id"].as_u64().unwrap());
}
assert_eq!(ids, [1, 2]);
# Ok::<(), blazingly_json::Error>(())
```

`examples/array_stream.rs` streams a file or standard input.

- **Same result as `Vec<T>`.** For UTF-8 input and any read sizes (one byte at
  a time included) it returns the elements and the first error of
  `from_slice_with::<Vec<T>>`: the same category, message, line, column and
  byte offset, relative to the whole input. A top-level value that is not an
  array, a missing `,`, a trailing comma, a missing `]` and data after the `]`
  are the errors `Vec<T>` gives. This is tested differentially (the JSONTestSuite
  fixtures, a corpus, truncations at every byte, limits, invalid UTF-8) and by a
  fuzz target. After an error, or at the end, it returns `None`; a read that
  fails with `WouldBlock` is returned and the next call resumes, in the middle
  of an element too.
- **Limits.** Each element is a document of its own: `Limits::max_input`
  bounds one element (at most that plus 64 KiB is buffered; to bound the whole
  input wrap the reader in `Read::take`), `max_depth` counts the enclosing
  array, and `max_string`, `max_number` and `max_collection` apply inside
  each element. The number of elements is not limited.
- **After the `]`** it reads to the end of the input to check that only
  whitespace follows, as `from_slice` does, so on a connection that stays
  open it waits for the end.
- **Memory.** About 260 KB while streaming the 15 MB record array below, from
  64 KiB reads plus the text buffer; a huge element grows the buffer to about
  its size and the buffer is shrunk after it (`tests/array_memory.rs` counts
  the allocations).
- **Speed.** Measured in one process, pinned to one core, 54,171 records in
  15 MB, `Record` with 11 fields, interleaved, 5 runs of 21 repetitions each,
  median of the per-run ratios with [min..max] (the machine was busy, and
  code layout alone moves a result by about 5%): visiting each element and
  dropping it takes 0.91x the time of `from_reader::<Vec<Record>>` (1.10x the
  throughput, [0.81..1.16]) with 0.9% of its peak heap (262 KB against 30.2
  MB: the 15 MB input plus the 15 MB result), the same as `from_slice` on a
  slice; collecting the elements into a `Vec<Record>` takes 1.12x the time of
  `from_reader` (0.89x the throughput, [0.87..0.94]) with half its peak heap
  (16.5 MB). A file read through `File` gives the same ratios. `sonic-rs` and
  `serde_json` have no equivalent: `sonic-rs` reads the whole input, and
  `serde_json` needs a hand-written `Visitor`.

## Dependencies and safety

The runtime dependencies are `serde` (traits only, without its `derive`
feature), `memchr`, `itoa`, and `zmij`; `simdutf8` and `num-complex` are
optional, each behind its feature. Float parsing is in-crate (a
safe Clinger and Eisel-Lemire fast path, an Eisel-Lemire slow path with an
error interval for the whole exponent range, and an exact big-integer
comparison for the few inputs left; it uses no `core` float parsing, and no
heap). `serde_json` is a development-only oracle for differential tests and
benchmarks. Tokio, Hyper, and Axum are absent.

`unsafe_code` is denied crate-wide. The sole exception is `raw_value.rs`,
which contains three documented `repr(transparent)` DST conversions between
`str` and `RawValue`. No parser, scanner, serializer, or other module may use
unsafe code. The optional `from_string_unchecked` API is itself unsafe and
states the same validity invariant as the serde_json API it replaces.

## Competitive position

- `serde_json`: broad compatibility, maturity, ecosystem, and an excellent
  borrowed `RawValue`;
- `sonic-rs`: SIMD parsing and lazy field access;
- `simd-json`: SIMD tape plus borrowed and owned DOMs, with mutable-input and
  unsafe-code trade-offs;
- `serde_json_borrow`: borrowed DOM and reduced string allocation;
- `jiter`: iterator/schema-oriented parsing plus Serde support.

`blazingly-json` does not claim to beat every engine on every document. Its
target is portable, low-MSRV protocol performance, a tiny auditable unsafe
island for `RawValue`, and generated schema-aware MCP/API codecs with a strict
fallback.

See:

- [benchmark methodology and full results](docs/benchmarks.md);
- [consumer-derived compatibility contract](docs/consumer-contract.md);
- [consumer compile/test probes](docs/consumer-validation.md);
- [competitor and MCP runtime analysis](docs/competitors.md);
- [mcport integration spike](docs/mcport-integration.md).

## Verification

```text
cargo fmt --all -- --check
cargo test --locked --all-features --lib --tests
cargo test --locked --manifest-path tests/ap_differential/Cargo.toml
cargo clippy --locked --all-features --lib --tests -- -D warnings
cargo +1.78 check --locked --all-features --lib
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
cargo package
cargo build --manifest-path fuzz/Cargo.toml --locked

cargo bench --bench paired_comparison
cargo bench --bench large_payload
cargo bench --bench allocation_comparison
cargo bench --bench mcp_fast_path
cargo bench --bench mcp_allocations
cargo bench --bench mcport_end_to_end
cargo bench --bench raw_value_comparison
cargo bench --bench raw_value_allocations
cargo bench --features derive --bench mixed_traffic
cargo bench --bench string_scan
cargo bench --features derive --bench competitors_linux
cargo run --release --manifest-path bench-simd/Cargo.toml
cargo +nightly fuzz build
```

## License

MIT
