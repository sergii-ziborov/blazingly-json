# Consumer-derived contract

This contract was derived before integration. No consumer repository is
modified by this work.

## Audited consumers

| Consumer | JSON roles |
| --- | --- |
| mcport | JSON-RPC/MCP line parsing, mutable request values, response writing |
| Weavatrix Rust | MCP tools, CLI JSON, graph snapshots, config/import maps, memory codec |
| RadioChron | persisted configuration and reports |
| radiochron-mcp | JSON-RPC/MCP tools, resources, schemas, progress and cancellation |
| Blazingly / BlazingAPI | HTTP bodies, typed extraction, MCP, JSON-RPC, OpenAPI/docs, JWT claims, Cargo JSONL |

## Required public surface

- `Value`, `Map<String, Value>`, and `Number`;
- `json!`;
- `from_str`, `from_slice`, `from_value`;
- `to_string`, `to_string_pretty`, `to_vec`, `to_vec_pretty`, `to_writer`,
  `to_value`;
- borrowed, validated raw sub-values for routing an MCP/JSON-RPC envelope
  without constructing a complete mutable DOM;
- `serde_json::value::RawValue`-style borrowed and boxed values, verbatim
  serialization, owned-string reuse, and `to_raw_value`;
- an allocation-free recognizer primitive for generated canonical layouts,
  where any mismatch falls back to the general parser;
- a slice deserializer usable by `serde_path_to_error`;
- string, bool, signed, unsigned, float, null, array, and object values;
- object/array access, mutation, indexing, JSON Pointer, and `take`;
- literal and dynamic `json!` object keys;
- Serde structs, maps, sequences, options, enums, newtypes, and byte sequences.

## Deliberate exclusions

- JSON5, comments, trailing commas, NaN, and infinities;
- `preserve_order`;
- direct compatibility with every private `serde_json` implementation detail
  other than the established RawValue and `arbitrary_precision` number Serde
  tokens.

Excluded for 0.1 and added in 0.2.0: arbitrary-precision numbers (the
`arbitrary_precision` feature) and synchronous `Read`-based parsing
(`from_reader`, `json_lines`, `stream_from_reader`).

Big integers were added in 0.2.1: an integer outside `i64`/`u64` is kept exactly
by `Value`, `Number` and `Document` in every build, where 0.2.0 rejected it
unless `arbitrary_precision` was on.

An excluded feature is added only after a real consumer call site or a measured
hot path justifies it.

## Acceptance gates before any replacement decision

1. Differential fixtures must agree with `serde_json` on valid values and
   reject the same invalid JSON classes used by the consumers.
2. Property tests must round-trip the supported value domain.
3. Parser depth and malformed Unicode must fail safely.
4. Benchmarks must cover MCP requests, typed HTTP bodies, JWT claims, graph
   payloads, JSONL metadata, and compact response serialization.
5. Each consumer must compile and pass its own tests in a separate temporary
   integration experiment before any real dependency edit.
6. `mcport` must preserve response semantics end to end, not merely improve a
   parser microbenchmark.
