#![no_main]

//! The reader stream must reproduce the slice stream whatever sizes the
//! reader's reads have. The first four bytes choose the read sizes (cycled);
//! the rest is the input.

use std::io::{self, Read};

use blazingly_json::{stream_from_reader, Deserializer, Value};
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

type Step = (
    Result<Value, (blazingly_json::ErrorCategory, usize, usize, Option<usize>)>,
    usize,
);

fn collect<I: Iterator<Item = blazingly_json::Result<Value>>>(
    mut stream: I,
    offset: impl Fn(&I) -> usize,
) -> Vec<Step> {
    let mut steps = Vec::new();
    while let Some(step) = stream.next() {
        let failed = step.is_err();
        let step = step.map_err(|e| (e.category(), e.line(), e.column(), e.byte_offset()));
        steps.push((step, offset(&stream)));
        if failed {
            assert!(stream.next().is_none(), "not fused");
            return steps;
        }
    }
    steps.push((Ok(Value::Null), offset(&stream)));
    steps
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
    // Not UTF-8 input: the reader stream behaves as on the valid prefix,
    // except that where it needs bytes past that prefix it ends with a UTF-8
    // syntax error located at the first invalid byte. Input that ends inside
    // a character instead ends with the slice stream's Eof error moved past
    // the bytes of that cut-off character.
    let (valid, cut) = match std::str::from_utf8(input) {
        Ok(_) => (input.len(), false),
        Err(error) => (error.valid_up_to(), error.error_len().is_none()),
    };
    let expected = collect(
        Deserializer::from_slice(&input[..valid]).into_iter::<Value>(),
        |s| s.byte_offset(),
    );
    let reader = Scheduled {
        data: input,
        schedule,
        turn: 0,
    };
    let actual = collect(stream_from_reader::<_, Value>(reader), |s| s.byte_offset());
    if valid == input.len() {
        assert_eq!(actual, expected);
    } else {
        let (last, before) = actual.split_last().unwrap();
        assert!(last.0.is_err(), "{actual:?}");
        assert_eq!(Some(before), expected.get(..before.len()));
        let at_invalid = matches!(
            last.0,
            Err((blazingly_json::ErrorCategory::Syntax, _, _, Some(at))) if at == valid
        );
        let extra = input.len() - valid;
        let past_cut = cut
            && match (expected.get(before.len()), last) {
                (
                    Some((Err((blazingly_json::ErrorCategory::Eof, line, column, Some(at))), end)),
                    (Err((blazingly_json::ErrorCategory::Eof, l, c, Some(a))), e),
                ) => line == l && column + extra == *c && at + extra == *a && end == e,
                _ => false,
            };
        assert!(
            at_invalid || past_cut || expected.get(before.len()) == Some(last),
            "{actual:?} {expected:?}"
        );
    }
});
