# blazingly-json-derive

Proc-macro codecs for [`blazingly-json`](https://crates.io/crates/blazingly-json).

Enable the `derive` feature on `blazingly-json` and use `#[derive(JsonObject)]`.
The crate is optional so the core parser does not depend on proc-macro
infrastructure.

Both generated decoders share one field model: logical name, JSON-encoded name,
aliases, presence / null / default, and write rules. The exact-layout
recognizer tries a compact fused form first, then a whitespace-tolerant
declaration-order scan that also accepts trailing unknown fields. Skipped
values use the same string rules as the general parser. The order-independent
decoder and the ordinary Serde `from_slice` path use that same parser, which
is now faster than `serde_json` on the measured borrowed protocol models.
`Option` fields encode `None` as JSON `null`, as serde does, so a custom default
applies only when the field is absent; `#[serde(skip_serializing_if = "path")]`
(for example `Option::is_none`) leaves the member out, and the `blazingly`
container attributes `omit_none` and `crate = "path"` leave every `None` out
and rename the crate path in the generated code. A struct has at most 64 fields. Mark an unknown type with `#[blazingly(nested)]` or
`#[blazingly(serde)]` when the default (nested `JsonObject` vs Serde
primitive list) is not what you want.
