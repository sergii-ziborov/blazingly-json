//! What building an error costs: a static message is not copied, so a syntax
//! error or a wrong type allocates only the box that holds the details, and an
//! error built by serde (a wrong type seen by a visitor, a missing field) one
//! message and the box.

use serde::Deserialize;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::alloc::System;

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Telemetry {
    id: u32,
    name: String,
}

fn allocations<T>(run: impl FnOnce() -> T) -> (T, usize) {
    let region = Region::new(GLOBAL);
    let result = run();
    (result, region.change().allocations)
}

// One test function only: the allocation counters are process-wide.
#[test]
fn error_paths_allocate_little() {
    // A syntax error with a fixed message: the box, nothing else.
    let (error, count) = allocations(|| blazingly_json::from_str::<Telemetry>("{\"id\" 1}"));
    assert_eq!(
        error.unwrap_err().category(),
        blazingly_json::ErrorCategory::Syntax
    );
    assert_eq!(count, 1, "syntax error (expected `:`)");

    let (error, count) = allocations(|| blazingly_json::from_str::<Telemetry>(r#"{"id":1,"#));
    assert_eq!(
        error.unwrap_err().category(),
        blazingly_json::ErrorCategory::Eof
    );
    assert_eq!(count, 1, "early end of input");

    // A value of the wrong type for a field, found by the parser: static text.
    let (error, count) =
        allocations(|| blazingly_json::from_str::<Telemetry>(r#"{"id":"x","name":"n"}"#));
    assert_eq!(
        error.unwrap_err().category(),
        blazingly_json::ErrorCategory::Data
    );
    assert_eq!(count, 1, "wrong type for a field");

    // Built by serde, located by the deserializer: the message and the box,
    // and the position is filled in without building a second error.
    let (error, count) = allocations(|| blazingly_json::from_str::<Telemetry>(r#"{"id":1}"#));
    let error = error.unwrap_err();
    assert_eq!(error.to_string(), "missing field `name` at line 1 column 8");
    assert_eq!(count, 2, "missing field");

    // Out of range: static text, located in place.
    let (error, count) = allocations(|| blazingly_json::from_str::<u8>("300"));
    assert_eq!(
        error.unwrap_err().category(),
        blazingly_json::ErrorCategory::Data
    );
    assert_eq!(count, 1, "integer out of range");
}
