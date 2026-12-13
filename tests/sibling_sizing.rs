//! The elements of an array are sized, and an object's keys sorted, like the
//! element before them. Whatever the elements look like, each must read as it
//! does on its own.

use blazingly_json::{from_str, Document, Value};

/// Reads `elements` as one array, through both `from_str` and
/// `Document::to_value`, and checks each element against the element read
/// on its own, the order of its keys included.
fn check(elements: &[&str]) {
    let text = format!("[{}]", elements.join(","));
    let whole: Value = from_str(&text).unwrap();
    let document = Document::parse(&text).unwrap();
    let from_document = document.root().to_value();
    let whole = whole.as_array().unwrap();
    let from_document = from_document.as_array().unwrap();
    assert_eq!(whole.len(), elements.len());
    assert_eq!(from_document.len(), elements.len());
    for ((element, read), built) in elements.iter().zip(whole).zip(from_document) {
        let alone: Value = from_str(element).unwrap();
        assert_eq!(read, &alone, "{element}");
        assert_eq!(built, &alone, "{element}");
        assert_eq!(read.to_string(), alone.to_string(), "{element}");
        assert_eq!(built.to_string(), alone.to_string(), "{element}");
    }
}

#[test]
fn objects_with_the_same_keys_in_the_same_order() {
    check(&[
        r#"{"name":"a","id":1,"email":"x@y","active":true}"#,
        r#"{"name":"b","id":2,"email":"z@y","active":false}"#,
        r#"{"name":"c","id":3,"email":"w@y","active":true}"#,
    ]);
}

#[test]
fn objects_whose_keys_change_order_or_names() {
    check(&[
        r#"{"b":1,"a":2,"c":3}"#,
        r#"{"b":1,"a":2,"c":3}"#,
        r#"{"a":1,"b":2,"c":3}"#,
        r#"{"c":1,"b":2,"a":3}"#,
        r#"{"b":1,"a":2,"d":3}"#,
        r#"{"b":1,"aa":2,"c":3}"#,
        r#"{"b":1,"a":2,"a":3}"#,
        r#"{"b":1,"a":2,"c":3}"#,
        r#"{"b":1,"b":2,"b":3}"#,
        r#"{"b":1,"a":2,"c":3}"#,
    ]);
}

#[test]
fn objects_that_grow_and_shrink() {
    let mut elements = Vec::new();
    for len in [3usize, 3, 40, 1, 0, 16, 15, 15, 17, 2, 70, 70, 5] {
        let keys: Vec<String> = (0..len)
            .map(|at| format!(r#""k{:02}":{at}"#, (at * 7) % len.max(1)))
            .collect();
        elements.push(format!("{{{}}}", keys.join(",")));
    }
    let elements: Vec<&str> = elements.iter().map(String::as_str).collect();
    check(&elements);
}

#[test]
fn objects_with_a_common_head_and_long_keys() {
    check(&[
        r#"{"prefix_long_name_b":1,"prefix_long_name_a":2}"#,
        r#"{"prefix_long_name_b":1,"prefix_long_name_a":2}"#,
        r#"{"prefix_long_name_a":1,"prefix_long_name_b":2}"#,
        r#"{"prefix_long_name_b":1,"prefix_long_name_c":2}"#,
        r#"{"p":1,"q":2}"#,
    ]);
}

#[test]
fn arrays_that_grow_and_shrink() {
    check(&[
        "[1,2,3]",
        "[1,2,3]",
        "[]",
        "[1]",
        "[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20]",
        "[1,2]",
        "[[1,2],[3,4,5],[],[6]]",
        "[[1,2],[3,4,5],[],[6]]",
        "[{\"a\":1},{\"a\":1,\"b\":2},{}]",
    ]);
}

#[test]
fn mixed_elements() {
    check(&[
        "1",
        r#"{"a":1}"#,
        r#""text""#,
        "[1]",
        r#"{"b":1,"a":2}"#,
        "null",
        r#"{"b":1,"a":2}"#,
        "true",
        "[]",
        "{}",
    ]);
}

/// Without `arbitrary_precision` an object that is the token alone with the
/// digits of a wide integer reads as that number; any other stays an object.
#[cfg(not(feature = "arbitrary_precision"))]
#[test]
fn the_number_token_in_an_array() {
    check(&[
        r#"{"$serde_json::private::Number":"1"}"#,
        r#"{"$serde_json::private::Number":"123456789012345678901234567890"}"#,
        r#"{"$serde_json::private::Number":"2","b":1}"#,
        r#"{"b":1,"$serde_json::private::Number":"2"}"#,
    ]);
}

/// The room an array of an array gets from the one before it: exact when the
/// sizes repeat, given back when it is much more than was used.
#[test]
fn arrays_get_the_room_of_the_one_before() {
    let capacities = |text: &str| -> Vec<usize> {
        let value: Value = from_str(text).unwrap();
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|element| element.as_array().unwrap().capacity())
            .collect()
    };
    let eight = "[1,2,3,4,5,6,7,8]";
    let twenty = "[1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20]";
    assert_eq!(
        capacities(&format!("[{eight},{eight},{eight}]"))[1..],
        [8, 8]
    );
    // An empty array after a long one holds nothing.
    assert_eq!(capacities(&format!("[{eight},[]]"))[1], 0);
    // Two elements where twenty were guessed: the room is given back.
    assert_eq!(capacities(&format!("[{twenty},[1,2]]"))[1], 2);
    // More than guessed: grown as any other array.
    assert!(capacities(&format!("[{eight},{twenty}]"))[1] >= 20);
}
