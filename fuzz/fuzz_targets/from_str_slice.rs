#![no_main]

use blazingly_json::Value;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let slice = blazingly_json::from_slice::<Value>(data);
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let text = blazingly_json::from_str::<Value>(text);
    match (text, slice) {
        (Ok(left), Ok(right)) => assert_eq!(left, right),
        (Err(_), Err(_)) => {}
        (left, right) => panic!("from_str/from_slice disagree: {left:?} vs {right:?}"),
    }
});
