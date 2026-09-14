#![no_main]

use blazingly_json::{from_slice, from_value, Value};
use libfuzzer_sys::fuzz_target;
use serde::de::DeserializeOwned;
use std::fmt::Debug;

fn agree<T: Debug + DeserializeOwned + PartialEq>(data: &[u8]) {
    let direct = from_slice::<T>(data);
    let via = from_slice::<Value>(data).and_then(from_value::<T>);
    match (direct, via) {
        (Ok(left), Ok(right)) => assert_eq!(left, right),
        (Err(_), Err(_)) => {}
        (left, right) => panic!("typed/Value disagree: {left:?} vs {right:?}"),
    }
}

fuzz_target!(|data: &[u8]| {
    agree::<Value>(data);
    agree::<bool>(data);
    agree::<i64>(data);
    agree::<u64>(data);
    agree::<String>(data);
    agree::<Vec<Value>>(data);
});
