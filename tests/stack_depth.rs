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
/// of a given stack can read. An overflow aborts the whole test binary, which
/// is how this fails.
///
/// The frames that matter are the optimized ones, so the tight budget is the
/// one for an optimized build (`cargo test --release`): on `x86_64` Windows a
/// level takes 368 bytes for an object or an array, 336 with
/// `arbitrary_precision` (on Linux the frame is 320). 0.2.0 took 416, and
/// 8c51126 took 512 (480 with the feature; a 448-byte frame on Linux), which
/// overflows this budget.
///
/// The unoptimized test profile keeps a temporary per expression, so its
/// costs say little about the optimized ones: a level takes 2.1 KB for an
/// object and 1.5 KB for an array there, against 2.2 KB and 1.7 KB in 0.2.0
/// and 8c51126. Its array budget still fails on 8c51126; its object budget
/// fails on a frame that gains a buffer (a 40-byte one in every `visit_map`
/// frame made an object level 3.4 KB).
mod per_level {
    use super::{nested_arrays, nested_objects};
    use blazingly_json::{from_str_with, Limits, Value};

    #[cfg(not(debug_assertions))]
    const DEPTH: usize = 8000;
    #[cfg(not(debug_assertions))]
    const OBJECT: usize = 432;
    #[cfg(not(debug_assertions))]
    const ARRAY: usize = 432;

    #[cfg(debug_assertions)]
    const DEPTH: usize = 2000;
    #[cfg(debug_assertions)]
    const OBJECT: usize = 2400;
    #[cfg(debug_assertions)]
    const ARRAY: usize = 1600;

    /// Room for the thread itself, whatever the depth: at the depths above it
    /// adds at most 32 bytes to a level's budget.
    const BASE: usize = 64 * 1024;

    fn parse_on_budget(text: String, per_level: usize) {
        let limits = Limits::DEFAULT.max_depth(DEPTH + 8);
        std::thread::Builder::new()
            .stack_size(DEPTH * per_level + BASE)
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
        parse_on_budget(nested_objects(DEPTH), OBJECT);
    }

    #[test]
    fn a_level_of_arrays_costs_less_than_the_budget() {
        parse_on_budget(nested_arrays(DEPTH), ARRAY);
    }
}
