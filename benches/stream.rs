//! Value streams over NDJSON (design section 3.5): in-memory parsing, the
//! buffered reader, the slice stream, the reader stream and JSON Lines, with
//! `serde_json`'s stream for reference.

use std::hint::black_box;
use std::io::Write;

use criterion::{criterion_group, criterion_main, Criterion, Throughput};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[allow(dead_code)]
struct Record {
    id: u64,
    kind: String,
    path: String,
    score: f64,
    tags: Vec<String>,
    active: bool,
}

fn records(count: u64) -> (Vec<u8>, Vec<u8>) {
    let mut lines = Vec::new();
    let mut array = vec![b'['];
    for id in 0..count {
        let record = format!(
            r#"{{"id":{id},"kind":"function","path":"src/module_{}/symbol_{id}.rs","score":0.{},"tags":["a","bé"],"active":{}}}"#,
            id % 128,
            id % 1000,
            id % 2 == 0
        );
        writeln!(lines, "{record}").unwrap();
        if id != 0 {
            array.push(b',');
        }
        array.extend_from_slice(record.as_bytes());
    }
    array.push(b']');
    (lines, array)
}

fn streams(c: &mut Criterion) {
    let (lines, array) = records(20_000);
    let mut group = c.benchmark_group("stream");
    group.throughput(Throughput::Bytes(lines.len() as u64));

    group.bench_function("A1 from_slice Vec<Record>", |b| {
        b.iter(|| {
            blazingly_json::from_slice::<Vec<Record>>(black_box(&array))
                .unwrap()
                .len()
        });
    });
    group.bench_function("A2 from_reader Vec<Record>", |b| {
        b.iter(|| {
            blazingly_json::from_reader::<_, Vec<Record>>(black_box(&array[..]))
                .unwrap()
                .len()
        });
    });
    group.bench_function("A3 array_from_reader Record (each dropped)", |b| {
        b.iter(|| {
            blazingly_json::array_from_reader::<_, Record>(black_box(&array[..]))
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("A4 array_from_reader collected into Vec<Record>", |b| {
        b.iter(|| {
            blazingly_json::array_from_reader::<_, Record>(black_box(&array[..]))
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
                .len()
        });
    });
    group.bench_function("A5 from_reader Vec<Value>", |b| {
        b.iter(|| {
            blazingly_json::from_reader::<_, Vec<blazingly_json::Value>>(black_box(&array[..]))
                .unwrap()
                .len()
        });
    });
    group.bench_function("A6 array_from_reader Value (each dropped)", |b| {
        b.iter(|| {
            blazingly_json::array_from_reader::<_, blazingly_json::Value>(black_box(&array[..]))
                .map(|value| value.unwrap().is_object())
                .filter(|&object| object)
                .count()
        });
    });
    group.bench_function("L1 memchr lines + from_slice", |b| {
        b.iter(|| {
            black_box(&lines)
                .split(|&byte| byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| blazingly_json::from_slice::<Record>(line).unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("slice StreamDeserializer", |b| {
        b.iter(|| {
            blazingly_json::Deserializer::from_slice(black_box(&lines))
                .into_iter::<Record>()
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("ReaderStream", |b| {
        b.iter(|| {
            blazingly_json::stream_from_reader::<_, Record>(black_box(&lines[..]))
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("JsonLines", |b| {
        b.iter(|| {
            blazingly_json::json_lines::<_, Record>(black_box(&lines[..]))
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("L3 serde_json StreamDeserializer from_slice", |b| {
        b.iter(|| {
            serde_json::Deserializer::from_slice(black_box(&lines))
                .into_iter::<Record>()
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.bench_function("L4 serde_json StreamDeserializer from_reader", |b| {
        b.iter(|| {
            serde_json::Deserializer::from_reader(black_box(&lines[..]))
                .into_iter::<Record>()
                .map(|record| record.unwrap().id)
                .sum::<u64>()
        });
    });
    group.finish();
}

criterion_group!(benches, streams);
criterion_main!(benches);
