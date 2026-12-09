//! The array stream's memory is bounded by the largest element, not by the
//! array: 16 MiB of small elements stream through a few hundred KiB, where
//! `from_reader::<Vec<T>>` holds the whole input. One huge element grows the
//! buffer and the buffer is given back afterwards.
//!
//! One test only, in a binary of its own: the allocation counters are
//! process-wide, and the generator below allocates nothing, so every byte
//! counted belongs to the stream and to the items it returns.

use std::alloc::System;
use std::sync::atomic::{AtomicUsize, Ordering};

use blazingly_json::io::{self, Read};
use blazingly_json::{array_from_reader, Value};
use stats_alloc::{StatsAlloc, INSTRUMENTED_SYSTEM};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// Largest live heap seen, in bytes above the baseline. Raised by `sample`.
static PEAK: AtomicUsize = AtomicUsize::new(0);
static BASELINE: AtomicUsize = AtomicUsize::new(0);

fn live() -> usize {
    let stats = GLOBAL.stats();
    stats
        .bytes_allocated
        .saturating_sub(stats.bytes_deallocated)
}

/// Live heap above the baseline.
fn above_baseline() -> usize {
    live().saturating_sub(BASELINE.load(Ordering::SeqCst))
}

fn sample() -> usize {
    let now = above_baseline();
    PEAK.fetch_max(now, Ordering::SeqCst);
    now
}

const ELEMENT: &[u8] =
    br#"{"id":1234567,"name":"abcdefghijklmnopqrstuvwxyz","ok":true,"v":[1,2,3]}"#;

/// `[`, `count` elements joined by `,` and `]`, written straight into the
/// caller's buffer; the element at `big_at` is a string of `big_len` bytes.
struct Generator {
    count: usize,
    big_at: Option<usize>,
    big_len: usize,
    /// Index of the element being written, and the offset inside the piece.
    index: usize,
    piece: Piece,
    pos: usize,
    handed_out: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Piece {
    Open,
    Separator,
    Element,
    Close,
    Done,
}

impl Generator {
    fn new(count: usize, big_at: Option<usize>, big_len: usize) -> Self {
        Self {
            count,
            big_at,
            big_len,
            index: 0,
            piece: Piece::Open,
            pos: 0,
            handed_out: 0,
        }
    }

    /// The length of the element at `self.index`.
    fn element_len(&self) -> usize {
        if self.big_at == Some(self.index) {
            self.big_len + 2
        } else {
            ELEMENT.len()
        }
    }
}

impl Read for Generator {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        sample();
        let mut written = 0;
        while written < buf.len() {
            let room = &mut buf[written..];
            match self.piece {
                Piece::Open => {
                    room[0] = b'[';
                    written += 1;
                    self.piece = if self.count == 0 {
                        Piece::Close
                    } else {
                        Piece::Element
                    };
                }
                Piece::Separator => {
                    room[0] = b',';
                    written += 1;
                    self.piece = Piece::Element;
                    self.pos = 0;
                }
                Piece::Element => {
                    let length = self.element_len();
                    let n = room.len().min(length - self.pos);
                    if self.big_at == Some(self.index) {
                        for (offset, byte) in room[..n].iter_mut().enumerate() {
                            let at = self.pos + offset;
                            *byte = if at == 0 || at == length - 1 {
                                b'"'
                            } else {
                                b'x'
                            };
                        }
                    } else {
                        room[..n].copy_from_slice(&ELEMENT[self.pos..self.pos + n]);
                    }
                    written += n;
                    self.pos += n;
                    if self.pos == length {
                        self.pos = 0;
                        self.index += 1;
                        self.piece = if self.index == self.count {
                            Piece::Close
                        } else {
                            Piece::Separator
                        };
                    }
                }
                Piece::Close => {
                    room[0] = b']';
                    written += 1;
                    self.piece = Piece::Done;
                }
                Piece::Done => break,
            }
        }
        self.handed_out += written;
        Ok(written)
    }
}

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

#[test]
fn memory_is_bounded_by_the_largest_element() {
    BASELINE.store(live(), Ordering::SeqCst);

    // (a) 16 MiB of small elements.
    let count = 16 * MIB / (ELEMENT.len() + 1);
    PEAK.store(0, Ordering::SeqCst);
    let mut stream = array_from_reader::<_, Value>(Generator::new(count, None, 0));
    let mut seen = 0;
    while let Some(item) = stream.next() {
        let value = item.unwrap();
        sample();
        assert_eq!(value["id"], 1234567);
        drop(value);
        seen += 1;
    }
    assert_eq!(seen, count);
    let handed_out = stream.get_ref().handed_out;
    assert!(handed_out >= 16 * MIB - ELEMENT.len(), "{handed_out}");
    drop(stream);
    let peak = PEAK.load(Ordering::SeqCst);
    println!("(a) {handed_out} bytes streamed, peak heap {peak} bytes");
    // The whole input would be 16 MiB; a few reads of 64 KiB and the buffers
    // around them are about 330 KiB.
    assert!(peak <= 512 * KIB, "peak {peak}");

    // (b) one 4 MiB element among small ones, (c) and the buffer given back.
    let big = 4 * MIB;
    let before = 100;
    let after = 5000;
    PEAK.store(0, Ordering::SeqCst);
    let mut stream =
        array_from_reader::<_, Value>(Generator::new(before + 1 + after, Some(before), big));
    let mut seen = 0;
    let mut big_seen = false;
    let mut peak_with_big = 0;
    let mut settled = None;
    while let Some(item) = stream.next() {
        let value = item.unwrap();
        peak_with_big = peak_with_big.max(sample());
        if let Value::String(text) = &value {
            assert_eq!(text.len(), big);
            big_seen = true;
        }
        drop(value);
        seen += 1;
        if seen == before + 1 + 1000 {
            settled = Some(above_baseline());
        }
    }
    assert!(big_seen);
    assert_eq!(seen, before + 1 + after);
    drop(stream);
    let peak = PEAK.load(Ordering::SeqCst);
    println!("(b) 4 MiB element: peak heap {peak} bytes");
    // The element itself (4 MiB) and the text buffer that framing grew while
    // it was read (up to its size, doubling), at the samples taken in every
    // read and after every item. The bound is the design's: about four times
    // the largest element, counting the transient doubling inside a parse.
    assert!(peak <= 4 * big + MIB, "peak {peak}");
    assert!(peak >= big, "the element itself is {big} bytes: {peak}");
    let settled = settled.expect("1000 elements after the big one");
    println!("(c) heap 1000 elements after the big one: {settled} bytes");
    assert!(
        settled <= 512 * KIB,
        "the buffer was not given back: {settled}"
    );
}
