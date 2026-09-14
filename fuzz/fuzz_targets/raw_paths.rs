#![no_main]

use blazingly_json::{from_slice, RawJson, Value};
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
        (left, right) => panic!("raw/value disagree: {left:?} vs {right:?}"),
    }
});
