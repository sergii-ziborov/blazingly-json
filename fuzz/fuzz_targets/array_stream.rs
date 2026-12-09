#![no_main]

//! The array stream must give the elements and the first error of
//! `from_slice::<Vec<Value>>` whatever sizes the reader's reads have. The
//! first four bytes choose the read sizes (cycled; zero is an interrupted
//! read); the rest is the input.

use std::io::{self, Read};

use blazingly_json::{array_from_reader, from_slice, ErrorCategory, Value};
use libfuzzer_sys::fuzz_target;

struct Scheduled<'a> {
    data: &'a [u8],
    schedule: [usize; 4],
    turn: usize,
}

impl Read for Scheduled<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = self.schedule[self.turn % 4];
        self.turn += 1;
        if size == 0 {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        let n = size.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

type Failure = (ErrorCategory, usize, usize, Option<usize>);

/// The elements, then how the stream ended: `Ok(offset)` for a clean end.
type Steps = (Vec<Value>, Result<usize, Failure>);

fn collect(reader: impl Read) -> Steps {
    let mut stream = array_from_reader::<_, Value>(reader);
    let mut values = Vec::new();
    for item in &mut stream {
        match item {
            Ok(value) => values.push(value),
            Err(e) => {
                assert!(stream.next().is_none(), "not fused");
                return (
                    values,
                    Err((e.category(), e.line(), e.column(), e.byte_offset())),
                );
            }
        }
    }
    assert!(stream.next().is_none(), "not fused");
    let end = stream.byte_offset();
    (values, Ok(end))
}

fuzz_target!(|data: &[u8]| {
    if data.len() < 4 {
        return;
    }
    let (head, input) = data.split_at(4);
    let schedule = [0, 1, 2, 3].map(|index| usize::from(head[index]) % 64);
    if schedule.iter().all(|&size| size == 0) {
        return;
    }
    // Not UTF-8 input: the stream behaves as on the valid prefix, except that
    // where it needs bytes past that prefix it ends with a UTF-8 syntax error
    // located at the first invalid byte. Input that ends inside a character
    // instead ends with the prefix's Eof error moved past the bytes of that
    // cut-off character.
    let (valid, cut) = match std::str::from_utf8(input) {
        Ok(_) => (input.len(), false),
        Err(error) => (error.valid_up_to(), error.error_len().is_none()),
    };

    // The reference: the whole valid prefix, read in the largest pieces, and
    // checked against `Vec<Value>`.
    let (expected_values, expected_end) = collect(&input[..valid]);
    match from_slice::<Vec<Value>>(&input[..valid]) {
        Ok(vec) => {
            assert_eq!(vec, expected_values);
            assert_eq!(expected_end, Ok(valid));
        }
        Err(e) => assert_eq!(
            expected_end,
            Err((e.category(), e.line(), e.column(), e.byte_offset()))
        ),
    }

    let reader = Scheduled {
        data: input,
        schedule,
        turn: 0,
    };
    let (values, end) = collect(reader);
    if valid == input.len() {
        assert_eq!(values, expected_values);
        assert_eq!(end, expected_end);
        return;
    }
    // Elements before the end are a prefix of the reference's (an element
    // that touches the bad bytes may be lost), and the end is an error that
    // is the reference's, a UTF-8 error at the first bad byte, or the
    // reference's Eof moved past the cut-off character.
    assert!(
        values.len() <= expected_values.len() && values[..] == expected_values[..values.len()],
        "{values:?} vs {expected_values:?}"
    );
    let Err(failure) = end else {
        panic!("the stream ended cleanly on input that is not UTF-8");
    };
    let at_invalid = matches!(
        failure,
        (ErrorCategory::Syntax, _, _, Some(at)) if at == valid
    );
    let extra = input.len() - valid;
    let past_cut = cut
        && values.len() == expected_values.len()
        && matches!(
            (expected_end, failure),
            (
                Err((ErrorCategory::Eof, line, column, Some(at))),
                (ErrorCategory::Eof, l, c, Some(a)),
            ) if line == l && column + extra == c && at + extra == a
        );
    assert!(
        at_invalid || past_cut || (values.len() == expected_values.len() && end == expected_end),
        "{failure:?} {expected_end:?}"
    );
});
