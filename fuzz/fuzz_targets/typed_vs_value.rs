#![no_main]

use blazingly_json::{from_slice, from_value, Value};
use libfuzzer_sys::fuzz_target;
use serde::de::DeserializeOwned;
use std::fmt::Debug;

fn agree<T: Debug + DeserializeOwned + PartialEq>(data: &[u8]) {
    let direct = from_slice::<T>(data);
    let value = from_slice::<Value>(data);
    // `-0` is the float -0.0 in a `Value`, which an integer target rejects,
    // while the typed parser reads it as the integer 0 (known, kept).
    let negative_zero = match &value {
        Ok(Value::Number(n)) => n.as_f64().is_some_and(|f| f == 0.0 && f.is_sign_negative()),
        _ => false,
    };
    let via = value.and_then(from_value::<T>);
    match (direct, via) {
        (Ok(left), Ok(right)) => assert_eq!(left, right),
        (Err(_), Err(_)) => {}
        (Ok(_), Err(_)) if negative_zero => {}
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
