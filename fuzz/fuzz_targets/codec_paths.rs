#![no_main]

use blazingly_json::JsonObject;
use libfuzzer_sys::fuzz_target;

#[derive(Debug, PartialEq, JsonObject)]
struct Ping<'a> {
    method: &'a str,
    #[serde(default)]
    id: Option<u64>,
}

fn default_limit() -> Option<u64> {
    Some(20)
}

#[derive(Debug, PartialEq, JsonObject)]
struct LimitReq {
    #[serde(default = "default_limit")]
    limit: Option<u64>,
}

fn check_paths<'a, T: JsonObject<'a> + PartialEq + std::fmt::Debug>(input: &'a str) {
    let recognized = T::recognize_str(input);
    let decoded = T::decode_str(input);
    let dispatched = T::from_json_str(input);
    if let Some(recognized) = recognized {
        serde_json::from_str::<serde_json::Value>(input)
            .expect("successful recognizer must accept valid JSON");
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
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        check_paths::<Ping<'_>>(text);
        check_paths::<LimitReq>(text);
        return;
    }
    let _ = Ping::from_json_slice(data);
    let _ = LimitReq::from_json_slice(data);
});
