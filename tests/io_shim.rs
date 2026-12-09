//! The `core` writer shim that replaces `std::io::Write` without the `std`
//! feature. Run with `--no-default-features --features alloc`.
#![cfg(not(feature = "std"))]

use blazingly_json::io::{self, Read, Write};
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

#[test]
fn byte_slice_is_a_reader() {
    let mut input: &[u8] = b"hello world";
    let mut buf = [0_u8; 4];
    assert_eq!(input.read(&mut buf).unwrap(), 4);
    assert_eq!(&buf, b"hell");
    let mut rest = [0_u8; 16];
    assert_eq!(input.read(&mut rest).unwrap(), 7);
    assert_eq!(&rest[..7], b"o world");
    // The end of the input is a zero-length read, every time.
    assert_eq!(input.read(&mut rest).unwrap(), 0);
    assert_eq!(input.read(&mut rest).unwrap(), 0);
}

#[test]
fn mutable_reference_is_a_reader() {
    fn read_all(mut reader: impl Read) -> usize {
        let mut buf = [0_u8; 3];
        let mut total = 0;
        loop {
            match reader.read(&mut buf).unwrap() {
                0 => return total,
                n => total += n,
            }
        }
    }
    let mut input: &[u8] = b"0123456789";
    assert_eq!(read_all(&mut input), 10);
    assert_eq!(input.len(), 0);
}

#[test]
fn read_kinds_exist_and_display() {
    let interrupted = io::Error::from(io::ErrorKind::Interrupted);
    let would_block = io::Error::from(io::ErrorKind::WouldBlock);
    assert_eq!(interrupted.kind(), io::ErrorKind::Interrupted);
    assert_eq!(would_block.kind(), io::ErrorKind::WouldBlock);
    assert_ne!(interrupted.kind(), would_block.kind());
    assert_eq!(interrupted.to_string(), "operation interrupted");
    assert_eq!(would_block.to_string(), "operation would block");
    // Shared by reads and writes: 0.2.0 said "writer error" when it only wrote.
    assert_eq!(
        io::Error::from(io::ErrorKind::Other).to_string(),
        "I/O error"
    );
}
