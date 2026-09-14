#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let swar = blazingly_json::__find_string_special(data);
    let scalar = data
        .iter()
        .position(|&byte| byte < 0x20 || matches!(byte, b'"' | b'\\'));
    assert_eq!(swar, scalar);
});
