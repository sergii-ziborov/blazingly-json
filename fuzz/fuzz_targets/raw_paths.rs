#![no_main]

use blazingly_json::{from_slice, ErrorCategory, RawJson, Value};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let raw = from_slice::<RawJson<'_>>(data);
    let value = from_slice::<Value>(data);
    match (raw, value) {
        (Ok(raw), Ok(value)) => {
            let again = raw
                .deserialize::<Value>()
                .expect("validated raw must deserialize");
            assert_eq!(again, value);
        }
        (Err(_), Err(_)) => {}
        // Valid JSON that a `Value` cannot hold (an integer outside
        // i64/u64 without arbitrary_precision, a float overflowing f64).
        (Ok(_), Err(error)) if error.category() == ErrorCategory::Data => {}
        (left, right) => panic!("raw/value disagree: {left:?} vs {right:?}"),
    }
});
