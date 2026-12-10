//! Guards a documentation claim: `Decimal` itself never allocates, but the
//! crate always needs the `alloc` feature and, in a final `no_std` binary, a
//! global allocator, so no text may say that `Decimal` works "without an
//! allocator" or "without `alloc`".

use std::fs;
use std::path::Path;

const BANNED: [&str; 4] = [
    "without an allocator",
    "no allocator needed",
    "works without `alloc`",
    "without `alloc`",
];

fn check(path: &Path, failures: &mut Vec<String>) {
    let text = fs::read_to_string(path).unwrap();
    for (number, line) in text.lines().enumerate() {
        for phrase in BANNED {
            if line.contains(phrase) {
                failures.push(format!("{}:{}: {phrase}", path.display(), number + 1));
            }
        }
    }
}

#[test]
fn docs_do_not_claim_decimal_needs_no_allocator() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut failures = Vec::new();
    check(&root.join("README.md"), &mut failures);
    check(&root.join("CHANGELOG.md"), &mut failures);
    for entry in fs::read_dir(root.join("src").join("decimal")).unwrap() {
        check(&entry.unwrap().path(), &mut failures);
    }
    assert_eq!(failures.len(), 0, "{failures:#?}");
}
