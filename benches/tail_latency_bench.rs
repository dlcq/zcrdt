//! Tail latency harness: per-operation timings, percentiles, and the machine they
//! were taken on.
//!
//! `cargo bench` runs this file first with Criterion everywhere else; here the
//! measurement is a plain loop because percentiles need the individual samples, and
//! Criterion only reports an aggregate mean. The timestamp read costs a few tens of
//! nanoseconds, which is included in every sample and is below one percent of the
//! smallest workload.

mod common;

use std::hint::black_box;
use std::time::Instant;

use common::{Shape, pair};

struct Workload {
    label: &'static str,
    shape: Shape,
    entries: usize,
    samples: usize,
}

const WORKLOADS: &[Workload] = &[
    Workload {
        label: "sequential-100k",
        shape: Shape::Sequential,
        entries: 100_000,
        samples: 2_000,
    },
    Workload {
        label: "conflict-100k",
        shape: Shape::Conflict,
        entries: 100_000,
        samples: 2_000,
    },
    Workload {
        label: "dense-100k",
        shape: Shape::Dense,
        entries: 100_000,
        samples: 2_000,
    },
    Workload {
        label: "sparse-2k",
        shape: Shape::Sparse,
        entries: 2_000,
        samples: 2_000,
    },
    Workload {
        label: "sequential-1m",
        shape: Shape::Sequential,
        entries: 1_000_000,
        samples: 200,
    },
];

fn main() {
    println!("zcrdt tail latency");
    println!(
        "  os:            {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!(
        "  logical cpus:  {}",
        std::thread::available_parallelism().map_or(0, |count| count.get())
    );
    println!(
        "  processor:     {}",
        std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "not reported".to_string())
    );
    println!(
        "  profile:       {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    println!();
    println!(
        "{:<18} {:>7} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>10} {:>9}",
        "workload",
        "samples",
        "p50 us",
        "p90 us",
        "p95 us",
        "p99 us",
        "p999 us",
        "max us",
        "mean us",
        "MiB/s"
    );

    for workload in WORKLOADS {
        let (left, right) = pair(workload.shape, workload.entries);
        let warmup = if common::FULL_SCALE { 50 } else { 1 };
        let samples_wanted = if common::FULL_SCALE {
            workload.samples
        } else {
            3
        };
        if !common::FULL_SCALE && workload.entries > 100_000 {
            continue;
        }
        let mut output = Vec::with_capacity(left.len() + right.len());
        for _ in 0..warmup {
            zcrdt::merge_into(&left, &right, &mut output).expect("warm-up merge");
        }

        let mut samples = Vec::with_capacity(samples_wanted);
        let mut checksum = 0u64;
        for _ in 0..samples_wanted {
            let start = Instant::now();
            let stats =
                zcrdt::merge_into(black_box(&left), black_box(&right), &mut output).expect("merge");
            let elapsed = start.elapsed();
            checksum = checksum.wrapping_add(u64::from(stats.entries));
            samples.push(elapsed.as_nanos() as u64);
        }
        black_box(checksum);
        samples.sort_unstable();

        let mean = samples.iter().sum::<u64>() as f64 / samples.len() as f64;
        let bytes = (left.len() + right.len()) as f64;
        let throughput = bytes / (mean / 1_000_000_000.0) / (1024.0 * 1024.0);
        println!(
            "{:<18} {:>7} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>10.1} {:>9.0}",
            workload.label,
            samples.len(),
            percentile(&samples, 0.50) as f64 / 1_000.0,
            percentile(&samples, 0.90) as f64 / 1_000.0,
            percentile(&samples, 0.95) as f64 / 1_000.0,
            percentile(&samples, 0.99) as f64 / 1_000.0,
            percentile(&samples, 0.999) as f64 / 1_000.0,
            samples[samples.len() - 1] as f64 / 1_000.0,
            mean / 1_000.0,
            throughput
        );
    }
}

/// Nearest-rank percentile over sorted samples.
fn percentile(sorted: &[u64], fraction: f64) -> u64 {
    let rank = (fraction * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}
