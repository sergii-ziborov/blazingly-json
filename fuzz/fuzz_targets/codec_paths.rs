#![no_main]

use blazingly_json::JsonObject;
use libfuzzer_sys::fuzz_target;

#[derive(Debug, PartialEq, JsonObject)]
struct Ping<'a> {
    method: &'a str,
    #[serde(default)]
    id: Option<u64>,
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        let _ = Ping::from_json_slice(data);
        return;
    };
    let recognized = Ping::recognize_str(text);
    let decoded = Ping::decode_str(text);
    let dispatched = Ping::from_json_str(text);
    if let Some(recognized) = recognized {
        let decoded = decoded.expect("exact hit must decode");
        let dispatched = dispatched.expect("exact hit must dispatch");
        assert_eq!(recognized, decoded);
        assert_eq!(recognized, dispatched);
    } else {
        match (decoded, dispatched) {
            (Ok(left), Ok(right)) => assert_eq!(left, right),
            (Err(_), Err(_)) => {}
            (left, right) => panic!("codec paths disagree: {left:?} vs {right:?}"),
        }
    }
});
