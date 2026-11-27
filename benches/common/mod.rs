//! Workload generation shared by the benchmark binaries.
//!
//! Keys are generated so that the two sides of a merge exercise one access pattern
//! each: interleaved keys, disjoint random keys, or every key in conflict.

#![allow(dead_code)] // each bench binary uses a different subset of these helpers

use std::collections::HashSet;

use zcrdt::StateBuilder;

#[derive(Clone, Copy, Debug)]
pub enum Shape {
    /// Disjoint keys in sequential order, so the merge walks both sides in lockstep.
    Sequential,
    /// Disjoint keys in hash order, so the comparison prefix differs early.
    Random,
    /// Identical key sets on both sides, so every comparison ends in a conflict.
    Conflict,
    /// Few keys with kilobyte values: large blobs, cheap per-entry work.
    Sparse,
    /// Many keys with tiny values: the per-entry cost dominates.
    Dense,
}

/// `cargo test --all-targets` builds and runs these binaries unoptimized, where a
/// million entry workload takes minutes; the bench files keep their full sizes only
/// in the optimized bench profile.
pub const FULL_SCALE: bool = !cfg!(debug_assertions);

pub fn pair(shape: Shape, entries: usize) -> (Vec<u8>, Vec<u8>) {
    match shape {
        Shape::Sequential => disjoint(sequential_keys(entries * 2), 16, 0x11, 0x22),
        Shape::Random => disjoint(hashed_keys(entries * 2), 16, 0x11, 0x22),
        Shape::Conflict => {
            let keys = sequential_keys(entries);
            (build(&keys, 16, 1, 1, 0x11), build(&keys, 16, 2, 1, 0x22))
        }
        Shape::Sparse => {
            let keys: Vec<Vec<u8>> = sequential_keys(entries * 2)
                .into_iter()
                .map(|key| {
                    let mut wide = Vec::with_capacity(36);
                    wide.extend_from_slice(&key);
                    wide.resize(36, b'x');
                    wide
                })
                .collect();
            disjoint(keys, 1024, 0x11, 0x22)
        }
        Shape::Dense => disjoint(sequential_keys(entries * 2), 8, 0x11, 0x22),
    }
}

fn disjoint(
    mut keys: Vec<Vec<u8>>,
    value_len: usize,
    left_fill: u8,
    right_fill: u8,
) -> (Vec<u8>, Vec<u8>) {
    let right_keys = keys.split_off(keys.len() / 2);
    (
        build(&keys, value_len, 1, 1, left_fill),
        build(&right_keys, value_len, 1, 1, right_fill),
    )
}

pub fn build(keys: &[Vec<u8>], value_len: usize, version: u64, actor: u64, fill: u8) -> Vec<u8> {
    let mut builder = StateBuilder::with_capacity(keys.len());
    let value = vec![fill; value_len];
    for key in keys {
        builder.push(key.clone(), value.clone(), version, actor);
    }
    builder
        .build()
        .expect("benchmark state builds")
        .into_bytes()
}

pub fn sequential_keys(count: usize) -> Vec<Vec<u8>> {
    (0..count)
        .map(|index| format!("k{index:012}").into_bytes())
        .collect()
}

pub fn hashed_keys(count: usize) -> Vec<Vec<u8>> {
    let mut keys = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    while keys.len() < count {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let key = format!("{state:012x}").into_bytes();
        if seen.insert(key.clone()) {
            keys.push(key);
        }
    }
    keys
}

pub fn total_bytes(left: &[u8], right: &[u8]) -> u64 {
    (left.len() + right.len()) as u64
}
