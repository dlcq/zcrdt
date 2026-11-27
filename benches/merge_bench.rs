//! Merge throughput over five access patterns, plus a materializing baseline.

mod common;

use std::collections::HashMap;
use std::hint::black_box;

use common::{Shape, pair, total_bytes};
use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};

const SIZES: &[(&str, usize)] = &[("small", 100), ("medium", 10_000), ("large", 100_000)];

const SHAPES: &[(&str, Shape)] = &[
    ("sequential", Shape::Sequential),
    ("random", Shape::Random),
    ("conflict", Shape::Conflict),
    ("sparse", Shape::Sparse),
    ("dense", Shape::Dense),
];

fn merge_throughput(c: &mut Criterion) {
    let mut group = c.benchmark_group("merge");
    for (size, entries) in SIZES {
        if !common::FULL_SCALE && *entries > 10_000 {
            continue;
        }
        for (name, shape) in SHAPES {
            let (left, right) = pair(*shape, *entries);
            group.throughput(Throughput::Bytes(total_bytes(&left, &right)));
            group.bench_with_input(
                BenchmarkId::new(*name, size),
                &(&left, &right),
                |b, (left, right)| {
                    let mut output = Vec::with_capacity(left.len() + right.len());
                    b.iter(|| {
                        zcrdt::merge_into(black_box(left), black_box(right), &mut output)
                            .expect("merge")
                    });
                },
            );
        }
    }
    group.finish();
}

/// One million entries on each side, the size at which the constant factor of the
/// per-entry comparison starts to matter more than the walk itself.
fn merge_at_scale(c: &mut Criterion) {
    if !common::FULL_SCALE {
        return;
    }
    let mut group = c.benchmark_group("merge-scale");
    group.sample_size(10);
    for (name, shape) in [
        ("sequential", Shape::Sequential),
        ("conflict", Shape::Conflict),
    ] {
        let (left, right) = pair(shape, 1_000_000);
        group.throughput(Throughput::Bytes(total_bytes(&left, &right)));
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            let mut output = Vec::with_capacity(left.len() + right.len());
            b.iter(|| {
                zcrdt::merge_into(black_box(&left), black_box(&right), &mut output).expect("merge")
            });
        });
    }
    group.finish();
}

struct OwnedEntry {
    version: u64,
    actor: u64,
    deleted: bool,
    value: Vec<u8>,
}

impl OwnedEntry {
    fn outranks(&self, other: &OwnedEntry) -> bool {
        (self.version, self.actor, &self.value, self.deleted)
            > (other.version, other.actor, &other.value, other.deleted)
    }
}

/// The conventional implementation: materialize both sides into owned maps, then
/// resolve key by key. It stops at the resolved map, so it does not even pay for
/// re-serializing — the comparison therefore favours the baseline.
fn deserialize_merge(left: &[u8], right: &[u8]) -> HashMap<Vec<u8>, OwnedEntry> {
    let mut merged: HashMap<Vec<u8>, OwnedEntry> = HashMap::new();
    for state in [left, right] {
        let mut decoder = zcrdt::Decoder::new(state).expect("valid state");
        while let Some(entry) = decoder.next_entry().expect("valid entry") {
            let candidate = OwnedEntry {
                version: entry.version,
                actor: entry.actor,
                deleted: entry.deleted,
                value: entry.value.to_vec(),
            };
            match merged.get(entry.key) {
                Some(current) if !candidate.outranks(current) => {}
                _ => {
                    merged.insert(entry.key.to_vec(), candidate);
                }
            }
        }
        decoder.finish().expect("valid state");
    }
    merged
}

fn materializing_baseline(c: &mut Criterion) {
    let mut group = c.benchmark_group("baseline");
    for (size, entries) in [("medium", 10_000usize), ("large", 100_000)] {
        if !common::FULL_SCALE && entries > 10_000 {
            continue;
        }
        let (left, right) = pair(Shape::Sequential, entries);
        group.throughput(Throughput::Bytes(total_bytes(&left, &right)));
        group.bench_function(BenchmarkId::new("deserialize-and-hash-merge", size), |b| {
            b.iter(|| black_box(deserialize_merge(black_box(&left), black_box(&right)).len()));
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    merge_throughput,
    merge_at_scale,
    materializing_baseline
);
criterion_main!(benches);
