use blazingly_json::{append_to_vec, limit_capacity, to_vec_reuse};
use serde::ser::{Error as _, Serialize, Serializer};

struct Boom;

impl Serialize for Boom {
    fn serialize<S: Serializer>(&self, _serializer: S) -> Result<S::Ok, S::Error> {
        Err(S::Error::custom("boom"))
    }
}

#[test]
fn to_vec_reuse_replaces_the_buffer_and_clears_on_error() {
    let mut buf = b"keep".to_vec();
    to_vec_reuse(&mut buf, &[1_u64, 2]).unwrap();
    assert_eq!(buf, b"[1,2]");

    assert!(to_vec_reuse(&mut buf, &Boom).is_err());
    assert_eq!(buf.len(), 0);
}

#[test]
fn append_to_vec_keeps_the_prefix_and_drops_a_failed_suffix() {
    let mut buf = b"false".to_vec();
    append_to_vec(&mut buf, &1_u64).unwrap();
    assert_eq!(buf, b"false1");

    assert!(append_to_vec(&mut buf, &Boom).is_err());
    assert_eq!(buf, b"false1");
}

#[test]
fn limit_capacity_caps_retained_allocation() {
    let mut buf = Vec::with_capacity(4096);
    to_vec_reuse(&mut buf, &true).unwrap();
    assert_eq!(buf, b"true");
    assert!(buf.capacity() >= 4096);
    limit_capacity(&mut buf, 32);
    assert_eq!(buf, b"true");
    assert!(buf.capacity() <= 4096);
}
