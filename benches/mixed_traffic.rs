use blazingly_json::JsonCursor;
use std::hint::black_box;
use std::time::{Duration, Instant};

const HIT: &str =
    r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true}}"#;
const WHITESPACE: &str = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source": true}}"#;
const REORDERED: &str =
    r#"{"params":{"include_source":true,"limit":20,"query":"entry points"},"method":"tools/call"}"#;
const EXTRA_FIELD: &str = r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true,"extra":1}}"#;
const LATE_MISS: &str =
    r#"{"method":"tools/call","params":{"query":"entry points","limit":20,"include_source":true"#;

fn recognize(input: &str) -> bool {
    let mut scanner = blazingly_json::CanonicalScanner::new(input);
    scanner
        .literal(r#"{"method":"tools/call","params":{"query":"#)
        .is_some()
        && scanner.plain_string().is_some()
        && scanner.literal(r#","limit":"#).is_some()
        && scanner.unsigned().is_some()
        && scanner.literal(r#","include_source":"#).is_some()
        && scanner.boolean().is_some()
        && scanner.literal("}}").is_some()
        && scanner.is_finished()
}

fn fallback(input: &str) {
    let mut method = None;
    let mut cursor = JsonCursor::from_str(input);
    let _ = cursor.object(|object| {
        while let Some(field) = object.next_field()? {
            match field.name() {
                "method" => method = Some(field.string()?),
                _ => field.skip()?,
            }
        }
        Ok(())
    });
    black_box(method);
}

fn dispatch(input: &str) {
    if recognize(input) {
        return;
    }
    fallback(input);
}

fn median(input: &str, iters: u32) -> Duration {
    let mut samples = Vec::new();
    for _ in 0..iters {
        let start = Instant::now();
        for _ in 0..1_000 {
            dispatch(black_box(input));
        }
        samples.push(start.elapsed() / 1_000);
    }
    samples.sort();
    samples[samples.len() / 2]
}

fn main() {
    println!("mixed traffic (1 000 calls / sample, 21 samples)");
    for (name, input) in [
        ("canonical hit", HIT),
        ("whitespace miss", WHITESPACE),
        ("reordered miss", REORDERED),
        ("extra field miss", EXTRA_FIELD),
        ("late truncated miss", LATE_MISS),
    ] {
        println!("{name:20} {}", format_duration(median(input, 21)));
    }
}

fn format_duration(duration: Duration) -> String {
    format!("{:.2} ns", duration.as_secs_f64() * 1e9)
}
