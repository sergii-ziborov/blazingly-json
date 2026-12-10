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

/// What one nesting level of a `Value` parse may cost, and so how deep a thread
/// of a given stack can read. The budget is for the unoptimized test profile,
/// where a frame that gained a buffer shows as plainly as it does optimized: a
/// level took 2.6 KB for an object and 2.0 KB for an array, and 3.4 KB for an
/// object once a 40-byte buffer sat in every `visit_map` frame. An overflow
/// aborts the whole test binary, which is how this fails.
#[cfg(debug_assertions)]
mod per_level {
    use super::{nested_arrays, nested_objects};
    use blazingly_json::{from_str_with, Limits, Value};

    const DEPTH: usize = 400;
    const PER_LEVEL: usize = 3000;
    const BASE: usize = 64 * 1024;

    fn parse_on_budget(text: String) {
        let limits = Limits::DEFAULT.max_depth(DEPTH + 8);
        std::thread::Builder::new()
            .stack_size(DEPTH * PER_LEVEL + BASE)
            .spawn(move || {
                let value: Value = from_str_with(&text, limits).unwrap();
                drop(value);
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn a_level_of_objects_costs_less_than_the_budget() {
        parse_on_budget(nested_objects(DEPTH));
    }

    #[test]
    fn a_level_of_arrays_costs_less_than_the_budget() {
        parse_on_budget(nested_arrays(DEPTH));
    }
}
