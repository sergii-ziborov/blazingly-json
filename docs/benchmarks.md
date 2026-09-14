# Local benchmark snapshot

These are local development measurements, not universal performance claims.
Each paired harness alternates engine order and reports medians. The benchmark
process was fixed to one logical processor at high priority because unpinned
runs on this hybrid CPU migrated between unlike cores.

## Environment

- CPU: Intel Core Ultra 7 255U, 12 cores / 14 logical processors
- OS/toolchain host: Windows, `x86_64-pc-windows-gnu`
- Rust: 1.97.1
- reference: `serde_json` 1.0.151
- process: logical processor 0, high priority
- snapshot: 14 September 2026, three pinned runs of the custom harnesses

## Compatible API

The owned/typed compatible path is a few percent either way, not multiple
times faster:

| Workload | blazingly-json | serde_json | Relative |
| --- | ---: | ---: | ---: |
| MCP mutable `Value` parse | 950.08-973.47 ns | 957.20-987.45 ns | +0.75% to +2.24% |
| JWT mutable `Value` parse | 1,217.13-1,237.14 ns | 1,128.49-1,159.45 ns | -6.28% to -7.74% |
| MCP typed parse | 650.52-663.90 ns | 607.97-619.97 ns | -6.54% to -6.67% |
| MCP typed encode | 169.97-171.83 ns | 180.62-181.32 ns | +5.29% to +6.68% |
| Weavatrix-like graph parse | 37.85-39.85 us | 32.84-34.97 us | -12.25% to -13.23% |
| Weavatrix-like graph encode | 9.82-10.10 us | 11.25-11.37 us | +12.51% to +15.47% |
| Cargo artifact JSONL parse | 731.93-916.07 ns | 780.65-1,126.04 ns | +6.00% to +22.92% |

Large-payload MiB/s rows below are the previous local snapshot; they were not
re-run for 0.1.7.

At larger scale the difference narrows:

| Workload | blazingly-json | serde_json | Relative |
| --- | ---: | ---: | ---: |
| 1,000,000 typed `u64` values, 6.57 MiB | 254.9 MiB/s | 249.8 MiB/s | +2.01% |
| 1,000,000 typed records, 80.98 MiB | 150.1 MiB/s | 147.6 MiB/s | +1.70% |
| 1,000,000 varied MCP `Value` parses | 69.7 MiB/s | 68.0 MiB/s | +2.48% |

The million-record parse makes exactly 2,000,001 allocations and retains
100.27 MiB with either engine. This is the important boundary: a compatible
owned result has the same strings, vectors, and ownership costs, so parser
micro-optimization cannot produce a 2-3x memory reduction.

Minimal stripped Windows executables are also effectively tied:
990,208 bytes for `blazingly-json` and 989,184 bytes for `serde_json`.

## Borrowed MCP fast path

`RawJson` changes the architecture instead of only changing the parser. The
request envelope borrows routing fields, defers `arguments`, and avoids a
complete request DOM.

Against the current `mcport` `Value` + clone dispatch:

| Request | Fast path | Current mcport | Speedup |
| --- | ---: | ---: | ---: |
| ping | 91.82-95.78 ns | 334.79-356.01 ns | 3.65-3.72x |
| initialize | 217.05-222.77 ns | 1,261.75-1,486.49 ns | 5.76-6.85x |
| tools/call | 583.98-661.10 ns | 1,631.63-2,112.34 ns | 2.79-3.51x |

Allocation measurements per request:

| Request | Fast path | Current mcport |
| --- | ---: | ---: |
| ping | 0 allocations / 0 bytes | 8 allocations / 670 bytes |
| tools/call | 5 allocations / 668 bytes | 27 allocations / 2,702 bytes |

`RawJson` remains the small sized wrapper used by `JsonCursor`. The compatible DST
surface is now provided separately by `blazingly_json::value::RawValue`.

## Compatible `RawValue`

The paired `raw_value_comparison` harness compares the same borrowed, boxed,
owned-string, and verbatim-output operations with
`serde_json::value::RawValue`. Three consecutive local runs produced
(previous snapshot; not re-run for 0.1.7):

| Workload | Speedup range |
| --- | ---: |
| small MCP borrowed parse | 1.22-1.59x |
| small MCP boxed parse | 1.21-1.59x |
| small MCP `from_string` | 1.34-1.54x |
| small MCP verbatim `to_vec` | 1.69-2.36x |
| 1,000,000-number borrowed parse | 1.42-1.79x |
| 1,000,000-number boxed parse | 1.19-1.55x |
| compact flat protocol-record array | 1.62-2.07x |
| large preallocated writer output | approximately 1.00x |

The parser uses strict recognizers for compact number arrays and compact flat
protocol records. Any mismatch takes the fully validating general parser.
Large raw serialization is a memory copy and remains bandwidth-bound.

The allocation harness reports zero allocations for borrowed parsing, one
exact-size allocation for boxed parsing, and zero allocations when
`from_string` can reuse its input buffer. On the same machine serde_json used
one additional temporary 8-byte allocation on the measured small raw paths.
Both borrowed implementations used zero allocations for the 6.57 MiB
million-number payload. Materializing that payload as `Vec<u64>` instead
retained 8 MiB after 18 reallocations.

## Canonical typed MCP path

For a compact `tools/call` layout, the canonical scanners recognize the
complete shape, borrow three fields, parse one `u64` and one boolean, and
fall back to the strict `JsonCursor` on any mismatch. The `&str` path reuses
UTF-8 validation already performed by a line reader. `CanonicalBytesScanner`
matches structural ASCII directly and validates captured ASCII strings while
scanning. Across three consecutive 24-round runs:

| Path | Median range | Speedup over typed serde_json |
| --- | ---: | ---: |
| canonical byte recognizer with inline ASCII validation | 30.46-31.45 ns | 6.65-6.73x |
| canonical typed recognizer, prevalidated `&str` | 29.76-31.34 ns | 6.69-6.83x |
| strict order-independent `JsonCursor` | 243.62-250.05 ns | 0.83-0.84x |
| `serde_json` typed derive | 203.36-209.54 ns | 1.00x |

Both canonical typed paths perform zero allocations and clear the 2-3x target.
The byte and `&str` paths are tied on this snapshot. Hand-written scanner
templates stay compact-only. Reordered fields, escapes, non-ASCII identifiers,
or another schema take the strict fallback. That fallback is behind typed
`serde_json` here; the 6.7x win is the exact recognizer.

## Generated JsonObject mixed traffic

`from_json_slice` tries a compact fused recognizer, then a whitespace-tolerant
declaration-order scan that also accepts trailing unknown fields. Limits stay
enforced on the exact path. Three pinned runs:

| Path | Median range | vs typed serde_json |
| --- | ---: | ---: |
| compact `tools/call` hit | 34.30-37.40 ns | 3.50-3.82x |
| shuffled success mix | 88.30-92.70 ns | 1.38-1.45x |
| JSON-RPC envelope exact hit | 56.60-57.70 ns | 2.38-2.55x |
| forced general `decode_slice` | 131.60-133.50 ns | ~parity |
| serde_json compact `tools/call` | 129.30-131.00 ns | 1.00x |

The shuffled mix keeps whitespace, extras, and optionals on the exact path.
Reorder and escaped strings miss and still decode through the shared field
model. Average dispatch time is
`hit_rate × fast_path + miss_rate × (failed_recognize + fallback)`.

## mcport end to end

The full model includes request parsing, method dispatch, MCP result
construction, structured-content text generation, and response encoding.
Outputs are parsed and compared semantically before timing.

| Request | Fast path | Current mcport | Speedup |
| --- | ---: | ---: | ---: |
| ping | 182.16-200.04 ns | 619.37-689.61 ns | 3.40-3.45x |
| initialize | 514.83-628.21 ns | 3,182.93-4,162.47 ns | 6.15-6.63x |
| tools/list | 1,146.15-1,627.85 ns | 3,498.41-4,907.68 ns | 3.00-3.36x |
| tools/call | 1,027.01-1,208.67 ns | 3,346.05-3,909.93 ns | 3.23-3.30x |

An isolated integration spike in the real `mcport` source passes its original
tests, a new stream-vs-dispatch semantic differential test, documentation
tests, and strict Clippy. See [mcport-integration.md](mcport-integration.md).

## Reproduce

Build a harness and run its newest executable on one logical processor:

```text
cargo bench --bench mcport_end_to_end --no-run
```

```powershell
$exe = (Get-ChildItem target\release\deps -Filter 'mcport_end_to_end-*.exe' |
  Sort-Object LastWriteTime -Descending |
  Select-Object -First 1).FullName
$process = Start-Process -FilePath $exe -NoNewWindow -PassThru
$process.ProcessorAffinity = [IntPtr]1
$process.PriorityClass = 'High'
$process.WaitForExit()
```

Other committed harnesses:

```text
cargo bench --bench paired_comparison
cargo bench --bench large_payload
cargo bench --bench allocation_comparison
cargo bench --bench mcp_fast_path
cargo bench --bench mcp_allocations
cargo bench --bench raw_value_comparison
cargo bench --bench raw_value_allocations
cargo bench --features derive --bench mixed_traffic
cargo bench --bench string_scan
cargo bench --features derive --bench competitors_linux
cargo run --release --manifest-path bench-simd/Cargo.toml
```

Linux x86_64 and ARM64 snapshots are produced by `.github/workflows/benches.yml`.
`string_scan` compares memchr-then-validate with the shared SWAR scanner; it
does not switch the canonical path by itself. A local Windows x86_64 snapshot
had SWAR faster at 4/8/16/32/128/4096 bytes for ASCII, Unicode, and escaped
payloads (about 3-5x on long unescaped strings). That is one host, not a
reason to change the scanner without Linux/ARM numbers. `bench-simd` reports a
copied mutable input and a prepared scratch buffer as two different simd-json
costs.

`mixed_traffic` requires `--features derive`. It reports exact-layout hits
plus whitespace, reordered keys, extra fields, and a late truncated near-miss.
