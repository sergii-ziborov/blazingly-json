//! A one-shot parse of a string with escapes allocates the result once: no
//! scratch buffer for the first escaped string of a deserializer (a 2.35x
//! slowdown on such strings when one was used).

use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

// One test function only: the allocation counters are process-wide.
#[test]
fn first_escaped_string_is_decoded_into_its_result() {
    let input = br#""C:\\workspace\\x""#;
    let region = Region::new(GLOBAL);
    let value = blazingly_json::from_slice::<String>(input).unwrap();
    let stats = region.change();
    assert_eq!(value, r"C:\workspace\x");
    assert_eq!(stats.allocations, 1, "{stats:?}");
    drop(value);

    // From the second escaped string on, the reused scratch buffer: still
    // equal results.
    let pair: Vec<String> = blazingly_json::from_slice(br#"["a\nb","c\td",""]"#).unwrap();
    assert_eq!(pair, ["a\nb", "c\td", ""]);
}
