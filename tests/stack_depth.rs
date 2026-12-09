//! The default depth limit must stay parseable on a small thread stack: a
//! frame that grows per nesting level would overflow a firmware or worker
//! thread long before `Limits::max_depth` says stop.

use blazingly_json::{from_str, Document, Limits, Value};

const STACK: usize = 512 * 1024;

fn nested_arrays(depth: usize) -> String {
    format!("{}1{}", "[".repeat(depth), "]".repeat(depth))
}

fn nested_objects(depth: usize) -> String {
    format!("{}1{}", "{\"a\":".repeat(depth), "}".repeat(depth))
}

fn on_small_stack<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(work)
        .unwrap()
        .join()
        .unwrap()
}

#[test]
fn default_depth_of_arrays_parses_into_value_on_a_small_stack() {
    let depth = Limits::DEFAULT.max_depth;
    let text = nested_arrays(depth);
    assert!(on_small_stack(move || from_str::<Value>(&text).is_ok()));
}

#[test]
fn default_depth_of_objects_parses_into_value_on_a_small_stack() {
    let depth = Limits::DEFAULT.max_depth;
    let text = nested_objects(depth);
    assert!(on_small_stack(move || from_str::<Value>(&text).is_ok()));
}

#[test]
fn one_level_past_the_limit_is_an_error_not_an_overflow() {
    let text = nested_arrays(Limits::DEFAULT.max_depth + 1);
    assert!(on_small_stack(move || from_str::<Value>(&text).is_err()));
}

#[test]
fn a_document_has_no_depth_to_overflow() {
    // `Document` parses without recursion, so only the limit stops it.
    let text = nested_arrays(Limits::DEFAULT.max_depth);
    assert!(on_small_stack(move || Document::parse(&text).is_ok()));
}
