//! `to_slice` and `to_slice_pretty` allocate nothing on success: the output
//! goes straight into the caller's buffer, and no scratch buffer is built for
//! strings, numbers or keys.

use serde::Serialize;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;
use std::collections::BTreeMap;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[derive(Serialize)]
enum Mode {
    Auto,
    Manual(u8),
    Pair(u8, u8),
    Detail { level: i16 },
}

#[derive(Serialize)]
struct Reading<'a> {
    device: &'a str,
    escaped: &'a str,
    seq: u64,
    wide: u128,
    temp: f64,
    ok: bool,
    mode: Mode,
    modes: [Mode; 3],
    samples: &'a [f32],
    note: Option<&'a str>,
    by_id: &'a BTreeMap<u32, &'a str>,
    unit: (),
}

// One test function only: the allocation counters are process-wide.
#[test]
fn to_slice_does_not_allocate() {
    let mut by_id = BTreeMap::new();
    by_id.insert(1, "one");
    by_id.insert(20, "tw\"o");
    let reading = Reading {
        device: "esp32-01",
        escaped: "line\nbreak \u{1} é \u{1F600}",
        seq: 1234,
        wide: u128::MAX,
        temp: 21.5,
        ok: true,
        mode: Mode::Detail { level: -3 },
        modes: [Mode::Auto, Mode::Manual(1), Mode::Pair(2, 3)],
        samples: &[0.5, 1.0e-7, 3.0e10],
        note: None,
        by_id: &by_id,
        unit: (),
    };
    let expected = blazingly_json::to_string(&reading).unwrap();
    let expected_pretty = blazingly_json::to_string_pretty(&reading).unwrap();
    let mut buf = [0_u8; 1024];

    let region = Region::new(GLOBAL);
    let len = blazingly_json::to_slice(&reading, &mut buf).unwrap();
    let stats = region.change();
    assert_eq!(stats.allocations, 0, "{stats:?}");
    assert_eq!(&buf[..len], expected.as_bytes());

    let region = Region::new(GLOBAL);
    let len = blazingly_json::to_slice_pretty(&reading, &mut buf).unwrap();
    let stats = region.change();
    assert_eq!(stats.allocations, 0, "{stats:?}");
    assert_eq!(&buf[..len], expected_pretty.as_bytes());

    // A `Value` and a plain array too.
    let value = blazingly_json::json!({"a": [1, 2.5, "x"], "b": {"c": null}});
    let region = Region::new(GLOBAL);
    blazingly_json::to_slice(&value, &mut buf).unwrap();
    blazingly_json::to_slice(&[1, 2, 3], &mut buf).unwrap();
    let stats = region.change();
    assert_eq!(stats.allocations, 0, "{stats:?}");

    // A full buffer is an error, which is boxed: the failure path allocates.
    let mut small = [0_u8; 8];
    assert!(blazingly_json::to_slice(&reading, &mut small).is_err());
}
