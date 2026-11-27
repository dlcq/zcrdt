//! Allocation counts per operation, measured with a counting global allocator.
//!
//! This is the only file in the repository that needs `unsafe`, because a
//! `GlobalAlloc` implementation cannot be written otherwise. Every unsafe block is a
//! verbatim forward to `System`, and the counters are process wide, so a benchmark
//! reads the count after the operation instead of inferring it from a duration.
//!
//! The reused-buffer merge asserts its count. If a future change allocates there,
//! `cargo bench` fails instead of quietly getting slower.

mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering};

use common::{Shape, pair};
use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};

struct Counting;

static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);
static ALLOCATED_BYTES: AtomicU64 = AtomicU64::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the layout is forwarded unchanged to the system allocator.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the layout is forwarded unchanged to the system allocator.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(layout.size() as u64, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the pointer came from this allocator, which forwarded it unchanged.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller guarantees the pointer and layout this allocator returned.
        let resized = unsafe { System.realloc(pointer, layout, new_size) };
        if !resized.is_null() {
            ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
            ALLOCATED_BYTES.fetch_add(new_size as u64, Ordering::Relaxed);
        }
        resized
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

fn counts(operation: impl FnOnce()) -> (u64, u64) {
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    let bytes = ALLOCATED_BYTES.load(Ordering::Relaxed);
    operation();
    (
        ALLOCATIONS.load(Ordering::Relaxed) - allocations,
        ALLOCATED_BYTES.load(Ordering::Relaxed) - bytes,
    )
}

fn report(label: &str, counts: (u64, u64)) {
    eprintln!(
        "{label:<44} {:>8} allocations {:>12} bytes",
        counts.0, counts.1
    );
}

fn reused_buffer_merge(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-merge-reused-buffer");
    for (size, entries) in [("medium", 10_000usize), ("large", 100_000)] {
        if !common::FULL_SCALE && entries > 10_000 {
            continue;
        }
        let (left, right) = pair(Shape::Sequential, entries);
        let mut output = Vec::new();
        zcrdt::merge_into(&left, &right, &mut output).expect("warm-up merge");

        let counts = counts(|| {
            zcrdt::merge_into(&left, &right, &mut output).expect("merge");
        });
        report(&format!("merge_into, reused buffer, {size}"), counts);
        assert_eq!(
            counts.0, 0,
            "the reused-buffer merge must not allocate ({size})"
        );

        group.bench_function(BenchmarkId::from_parameter(size), |b| {
            b.iter(|| {
                zcrdt::merge_into(black_box(&left), black_box(&right), &mut output).expect("merge")
            });
        });
    }
    group.finish();
}

fn allocating_merge(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-merge-alloc");
    for (size, entries) in [("medium", 10_000usize), ("large", 100_000)] {
        if !common::FULL_SCALE && entries > 10_000 {
            continue;
        }
        let (left, right) = pair(Shape::Sequential, entries);
        let counts = counts(|| {
            black_box(zcrdt::merge_alloc(&left, &right).expect("merge"));
        });
        report(&format!("merge_alloc, {size}"), counts);
        assert_eq!(counts.0, 1, "merge_alloc must allocate once ({size})");

        group.bench_function(BenchmarkId::from_parameter(size), |b| {
            b.iter(|| black_box(zcrdt::merge_alloc(black_box(&left), black_box(&right))));
        });
    }
    group.finish();
}

fn decode_walk(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-decode");
    for (size, entries) in [("medium", 10_000usize), ("large", 100_000)] {
        if !common::FULL_SCALE && entries > 10_000 {
            continue;
        }
        let (left, _) = pair(Shape::Sequential, entries);
        let counts = counts(|| {
            let mut decoder = zcrdt::Decoder::new(&left).expect("header");
            let mut count = 0u32;
            while let Some(entry) = decoder.next_entry().expect("entry") {
                count += entry.key.len() as u32;
            }
            decoder.finish().expect("body");
            black_box(count);
        });
        report(&format!("decoder walk, {size}"), counts);
        assert_eq!(counts.0, 0, "decoding must not allocate ({size})");

        group.bench_function(BenchmarkId::from_parameter(size), |b| {
            b.iter(|| {
                let mut decoder = zcrdt::Decoder::new(black_box(&left)).expect("header");
                let mut count = 0u32;
                while let Some(entry) = decoder.next_entry().expect("entry") {
                    count += entry.value.len() as u32;
                }
                decoder.finish().expect("body");
                count
            });
        });
    }
    group.finish();
}

fn builder(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-builder");
    let entries = 10_000usize;
    let keys = common::sequential_keys(entries);
    let counts = counts(|| {
        black_box(common::build(&keys, 16, 1, 1, 0x11));
    });
    report("builder push + build, 10k", counts);

    group.bench_function("build", |b| {
        b.iter(|| black_box(common::build(black_box(&keys), 16, 1, 1, 0x11)));
    });
    group.finish();
}

fn tombstones(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-tombstones");
    let mut set = zcrdt::TombstoneSet::new();
    for id in 0..100_000 {
        set.insert(id);
    }
    let bytes = set.to_bytes();

    let mut encoded = Vec::with_capacity(set.encoded_len());
    let encode = counts(|| {
        encoded.clear();
        set.encode(&mut encoded);
        black_box(encoded.len());
    });
    report("tombstone encode, 100k, preallocated", encode);
    assert_eq!(encode.0, 0, "a preallocated encode must not allocate");

    let decode = counts(|| {
        black_box(zcrdt::TombstoneSet::decode(&bytes).expect("decode"));
    });
    report("tombstone decode, 100k, rle", decode);

    group.bench_function("encode", |b| {
        let mut out = Vec::with_capacity(set.encoded_len());
        b.iter(|| {
            out.clear();
            black_box(&set).encode(&mut out);
            out.len()
        });
    });
    group.finish();
}

/// The conventional approach, for the allocation comparison: both sides owned,
/// then resolved into a hash map.
fn baseline(c: &mut Criterion) {
    let mut group = c.benchmark_group("allocation-baseline-deserialize");
    let (left, right) = pair(Shape::Sequential, 10_000);
    let counts = counts(|| {
        let mut merged: std::collections::HashMap<Vec<u8>, (u64, Vec<u8>)> =
            std::collections::HashMap::new();
        for state in [&left, &right] {
            let mut decoder = zcrdt::Decoder::new(state).expect("header");
            while let Some(entry) = decoder.next_entry().expect("entry") {
                let rank = (entry.version, entry.value.to_vec());
                merged
                    .entry(entry.key.to_vec())
                    .and_modify(|current| {
                        if rank > *current {
                            *current = rank.clone();
                        }
                    })
                    .or_insert(rank);
            }
            decoder.finish().expect("body");
        }
        black_box(merged.len());
    });
    report("deserialize + hash merge, medium", counts);

    group.bench_function("deserialize-and-hash-merge", |b| {
        b.iter(|| {
            let mut merged: std::collections::HashMap<Vec<u8>, (u64, Vec<u8>)> =
                std::collections::HashMap::new();
            for state in [black_box(&left), black_box(&right)] {
                let mut decoder = zcrdt::Decoder::new(state).expect("header");
                while let Some(entry) = decoder.next_entry().expect("entry") {
                    let rank = (entry.version, entry.value.to_vec());
                    merged
                        .entry(entry.key.to_vec())
                        .and_modify(|current| {
                            if rank > *current {
                                *current = rank.clone();
                            }
                        })
                        .or_insert(rank);
                }
                decoder.finish().expect("body");
            }
            merged.len()
        });
    });
    group.finish();
}

criterion_group!(
    benches,
    reused_buffer_merge,
    allocating_merge,
    decode_walk,
    builder,
    tombstones,
    baseline
);
criterion_main!(benches);
