//! The `core` writer shim that replaces `std::io::Write` without the `std`
//! feature. Run with `--no-default-features --features alloc`.
#![cfg(not(feature = "std"))]

use blazingly_json::io::{self, Write};
use blazingly_json::{append_to_vec, json, to_writer, ErrorCategory};

/// Accepts at most `left` bytes, then fails.
struct Failing {
    left: usize,
    taken: Vec<u8>,
}

impl Write for Failing {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.left == 0 {
            return Err(io::ErrorKind::Other.into());
        }
        let n = buf.len().min(self.left);
        self.left -= n;
        self.taken.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

/// Takes no bytes at all.
struct Zero;

impl Write for Zero {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Ok(0)
    }
}

#[test]
fn writer_failure_is_an_io_error() {
    let value = json!({"key": [1, 2, 3], "name": "value"});
    let mut writer = Failing {
        left: 5,
        taken: Vec::new(),
    };
    let error = to_writer(&mut writer, &value).unwrap_err();
    assert!(error.is_io());
    assert_eq!(error.category(), ErrorCategory::Io);
    assert!(writer.taken.len() <= 5);
}

#[test]
fn zero_length_write_is_an_io_error() {
    let error = to_writer(Zero, &json!([1])).unwrap_err();
    assert!(error.is_io());
    assert_eq!(error.category(), ErrorCategory::Io);
}

#[test]
fn vec_is_a_writer() {
    let mut out = Vec::new();
    to_writer(&mut out, &json!({"a": [true, null]})).unwrap();
    assert_eq!(out, br#"{"a":[true,null]}"#);
}

#[test]
fn append_to_vec_appends_after_existing_bytes() {
    let mut out = b"prefix".to_vec();
    append_to_vec(&mut out, &json!([1, 2])).unwrap();
    assert_eq!(out, b"prefix[1,2]");
}
