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
- snapshot: 14 September 2026 (0.1.9), three pinned runs of the custom harnesses

## Compatible API

The owned/typed compatible path is now ahead of `serde_json` on this
snapshot. It is still not a multiple-times win:

| Workload | blazingly-json | serde_json | Relative |
| --- | ---: | ---: | ---: |
| MCP mutable `Value` parse | 875.30-900.41 ns | 947.86-976.96 ns | +8.01% to +8.50% |
| JWT mutable `Value` parse | 1,104.69-1,118.94 ns | 1,130.95-1,142.04 ns | +2.06% to +2.88% |
| MCP typed parse | 514.47-530.05 ns | 602.91-622.53 ns | +17.15% to +17.45% |
| MCP typed encode | 171.20-176.59 ns | 178.18-182.66 ns | +3.43% to +4.60% |
| Weavatrix-like graph parse | 28.18-28.85 us | 32.21-32.90 us | +14.07% to +14.29% |
| Weavatrix-like graph encode | 9.62-9.98 us | 10.92-11.20 us | +12.21% to +13.49% |
| Cargo artifact JSONL parse | 559.40-577.14 ns | 783.59-807.74 ns | +37.39% to +40.12% |

Large-payload MiB/s rows below are the previous local snapshot; they were not
re-run for this pass.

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
| ping | 88.22-201.04 ns | 319.39-760.45 ns | 3.52-3.78x |
| initialize | 240.43-290.68 ns | 1,422.44-2,097.36 ns | 5.92-7.29x |
| tools/call | 579.09-819.13 ns | 1,578.47-2,698.42 ns | 2.73-3.29x |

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
(previous snapshot; not re-run for 0.1.9):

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
| canonical byte recognizer with inline ASCII validation | 29.02-65.44 ns | 6.81-7.44x |
| canonical typed recognizer, prevalidated `&str` | 28.87-68.12 ns | 6.72-7.15x |
| strict order-independent `JsonCursor` | 233.50-563.57 ns | 0.86-0.87x |
| `serde_json` typed derive | 201.90-487.15 ns | 1.00x |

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
| compact `tools/call` hit | 30.00-31.80 ns | 3.03-3.36x |
| shuffled success mix | 72.80-77.30 ns | 1.25-1.38x |
| JSON-RPC envelope exact hit | 39.40-41.70 ns | 3.57-3.82x |
| Serde `from_slice` compact | 77.50-78.40 ns | 1.24-1.30x |
| forced general `decode_slice` | 86.90-88.90 ns | 1.08-1.16x |
| serde_json compact `tools/call` | 96.40-100.80 ns | 1.00x |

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
| ping | 180.93-187.72 ns | 620.93-633.49 ns | 3.36-3.48x |
| initialize | 503.17-522.61 ns | 3,290.54-3,330.86 ns | 6.37-6.54x |
| tools/list | 1,119.43-1,944.60 ns | 3,514.73-6,005.89 ns | 3.09-3.48x |
| tools/call | 1,096.79-2,059.47 ns | 3,615.21-7,941.73 ns | 3.25-3.86x |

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
