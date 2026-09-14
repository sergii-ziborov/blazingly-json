#![no_main]

use blazingly_json::Value;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = blazingly_json::from_slice::<Value>(data);
});
