//! Tombstone compression: insert, encode, decode and union for both codecs.

use std::collections::HashSet;
use std::hint::black_box;

mod common;

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use zcrdt::{Codec, RleSet, RoaringBitmap, TombstoneSet};

const SIZES: &[(&str, usize)] = &[("small", 1_000), ("medium", 10_000), ("large", 100_000)];

/// One contiguous id range: a single run, so the RLE form wins by construction.
fn contiguous(count: usize) -> TombstoneSet {
    let mut set = TombstoneSet::new();
    for id in 0..count as u32 {
        set.insert(id);
    }
    assert_eq!(set.codec(), Codec::Rle, "contiguous ids must pick RLE");
    set
}

/// Every eighth id: one run per id, so RLE pays 8 bytes per id while the bitmap
/// pays about one bit per id. Above 4096 ids per container this also crosses the
/// array to bitset conversion.
fn spread(count: usize) -> TombstoneSet {
    let mut bitmap = RoaringBitmap::new();
    for index in 0..count as u32 {
        bitmap.insert(index * 8);
    }
    let set = TombstoneSet::from_bitmap(&bitmap);
    assert_eq!(
        set.codec(),
        Codec::Bitmap,
        "spread ids must pick the bitmap"
    );
    set
}

/// Distinct ids in random order: the worst case for both container lookup and run
/// insertion, because neither can append at the end.
fn random_ids(count: usize) -> Vec<u32> {
    let mut ids = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    while ids.len() < count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let id = state as u32;
        if seen.insert(id) {
            ids.push(id);
        }
    }
    ids
}

fn insert(c: &mut Criterion) {
    let mut group = c.benchmark_group("tombstone-insert");
    for (size, count) in SIZES {
        if !common::FULL_SCALE && *count > 10_000 {
            continue;
        }
        group.throughput(Throughput::Elements(*count as u64));
        group.bench_function(BenchmarkId::new("ascending-runs", size), |b| {
            b.iter(|| {
                let mut set = black_box(RleSet::new());
                for id in 0..*count as u32 {
                    set.insert(id);
                }
                black_box(set.len())
            });
        });
        group.bench_function(BenchmarkId::new("random-bitmap", size), |b| {
            let ids = random_ids(*count);
            b.iter(|| {
                let mut bitmap = black_box(RoaringBitmap::new());
                for id in &ids {
                    bitmap.insert(*id);
                }
                black_box(bitmap.len())
            });
        });
    }
    group.finish();
}

fn encode(c: &mut Criterion) {
    let mut group = c.benchmark_group("tombstone-encode");
    for (size, count) in SIZES {
        if !common::FULL_SCALE && *count > 10_000 {
            continue;
        }
        for (name, set) in [("rle", contiguous(*count)), ("bitmap", spread(*count))] {
            group.throughput(Throughput::Bytes(set.encoded_len() as u64));
            group.bench_function(BenchmarkId::new(name, size), |b| {
                let mut out = Vec::with_capacity(set.encoded_len());
                b.iter(|| {
                    out.clear();
                    black_box(&set).encode(&mut out);
                    black_box(out.len())
                });
            });
        }
    }
    group.finish();
}

fn decode(c: &mut Criterion) {
    let mut group = c.benchmark_group("tombstone-decode");
    for (size, count) in SIZES {
        if !common::FULL_SCALE && *count > 10_000 {
            continue;
        }
        for (name, set) in [("rle", contiguous(*count)), ("bitmap", spread(*count))] {
            let bytes = set.to_bytes();
            group.throughput(Throughput::Bytes(bytes.len() as u64));
            group.bench_function(BenchmarkId::new(name, size), |b| {
                b.iter(|| black_box(TombstoneSet::decode(black_box(&bytes)).expect("decode")));
            });
        }
    }
    group.finish();
}

fn union(c: &mut Criterion) {
    let mut group = c.benchmark_group("tombstone-union");
    for (size, count) in SIZES {
        if !common::FULL_SCALE && *count > 10_000 {
            continue;
        }
        let left = contiguous(*count);
        let right: TombstoneSet = {
            let mut set = TombstoneSet::new();
            for id in 0..*count as u32 {
                set.insert(id * 2 + 1);
            }
            set
        };
        group.throughput(Throughput::Elements(left.len() + right.len()));
        group.bench_function(BenchmarkId::new("interleaved", size), |b| {
            b.iter(|| black_box(black_box(&left).union(black_box(&right)).len()));
        });
    }
    group.finish();
}

/// The cost of the adaptive decision itself: pricing both encodings from the runs.
fn codec_choice(c: &mut Criterion) {
    let mut group = c.benchmark_group("tombstone-codec-choice");
    for (size, count) in SIZES {
        if !common::FULL_SCALE && *count > 10_000 {
            continue;
        }
        for (name, set) in [("rle", contiguous(*count)), ("bitmap", spread(*count))] {
            group.bench_function(BenchmarkId::new(name, size), |b| {
                b.iter(|| black_box(black_box(&set).encoded_len()));
            });
        }
    }
    group.finish();
}

criterion_group!(benches, insert, encode, decode, union, codec_choice);
criterion_main!(benches);
