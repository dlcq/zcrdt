# Performance

Numbers live in `docs/benchmark-results.md`. This document explains what the
measurements are, what dominates the time, and which knobs were turned.

## Method

- Criterion 0.8.2, bench profile: `opt-level = 3` by default, `lto = "thin"`,
  `codegen-units = 1`. The default 100 samples, 3 s measurement time, 3 s warm-up.
- Five access patterns at three sizes (100 / 10k / 100k entries per side), plus a
  1M-entry group with 10 samples because one merge takes a fifth of a second.
- Throughput is reported over input bytes (`left + right`), which is what a
  replication link delivers; the output is roughly the same size.
- The conventional baseline deserializes both sides into owned `HashMap` entries
  and resolves them by rank. It stops at the resolved map, so it does not pay for
  re-serialization: the comparison flatters the baseline.
- Allocation counts come from a counting `GlobalAlloc` in
  `benches/allocation_bench.rs`; the counts are asserted for the paths that must
  not allocate, so a regression fails `cargo bench` instead of only slowing down.
- Tail latency comes from `benches/tail_latency_bench.rs`, which times each
  operation individually and reports nearest-rank percentiles. It does not use
  Criterion, because Criterion reports an aggregate mean and the tails are the
  point. The `Instant::now()` pair costs a few tens of nanoseconds and is inside
  every sample.

## Where the time goes

A merge touches each input entry once and writes each output entry once. Per
entry that is:

1. one parse of the fixed 23 byte prefix and the key and value lengths, with
   bounds checks but no copy;
2. a CRC-32C update over the entry bytes as part of input validation;
3. a CRC-32C update over the same bytes as they are appended to the output;
4. one `memcpy` of the encoded entry into the output.

Steps 2 and 3 hash three bodies per merge (left, right, output). That is inherent
to the contract: inputs must be verified and the output must carry a checksum, and
a CRC of a merge result cannot be derived from the input CRCs. On this machine the
checksum is the largest single term, which is why the CRC implementation, not the
merge loop, was the thing to optimize.

Measured split, 100k entries per side (median of the criterion runs): walking one
10.4 MB input with checksum verification takes 5.0 ms, which is 2.1 GiB/s and
therefore the rate the CRC sustains. The whole merge of two such inputs takes
19.2 ms, and it hashes three bodies of that size plus copies the winners, so the
checksum accounts for most of the running time and the copy for the rest.

## What was optimized

- CRC-32C slicing-by-8 to slicing-by-16, with 16 tables of 256 `u32` entries (16
  KiB, L1 resident). Both consume 16 bytes per iteration; slicing-by-16 retires
  eight more table lookups before the next update of `crc`, which is what the
  gain comes from. On `merge/sequential/large` the median went from 23.11 ms to
  20.19 ms (429 to 491 MiB/s), a criterion change report of -12.6 percent with
  p = 0.00.
  Correctness is pinned by a reference bit-at-a-time CRC over every length from 0
  to 200, the CRC-32C check value for `123456789`, and an append-equals-concatenate
  test.
- The decoder now reads the 21 byte fixed block (version, actor, state, value
  length) with one bounds check instead of five: 20.19 ms to 19.54 ms on the same
  bench, which criterion reports as p = 0.20, that is inside the noise. It is kept
  because it is less code and removes four checks from the hottest loop rather
  than for a time it does not demonstrably save.
- The output buffer is reserved to `left.len() + right.len()` after clearing, so a
  reused buffer never grows mid-merge and never copies what it already holds. This
  is what turns the warm merge into zero allocations in the allocation benchmark.
- `TombstoneSet::to_bytes` now prices the runs once and encodes from that decision,
  instead of calling `encoded_len` and `encode`, which priced them twice. No
  number is claimed for it: the tombstone benchmarks time `encode`, not `to_bytes`.

## What was deliberately not done

- No hardware CRC32C (`SSE4.2`/`PCLMULQDQ`) and no SIMD: both need `unsafe`, and
  `#![forbid(unsafe_code)]` is a crate invariant. The only `unsafe` in the
  repository is the counting allocator in the allocation benchmark, which is a
  separate binary. The software table above is what the merge pays for that
  invariant, and it is the reason the merge runs at about 500 MiB/s instead of
  multiple GiB/s.
- No multi-threading inside the engine. Merges are independent, states are `Sync`,
  and the caller schedules; a thread pool here would add latency and a dependency
  for throughput that a replication pipeline gets from sharding anyway.
- No prefix compression of keys or values: the win on short keys is small and the
  reconstruction cost lands on the hot path of both decode and merge.
- No in-place garbage collection: it would rewrite the tail of the blob while
  risking a torn result. Rebuilding produces a complete blob or an error.

## Reading the tail numbers

The tail harness runs 2000 samples per 100k-entry workload and 200 for 1M. The
machine is a shared 8-vCPU virtual machine, so the p99.9 and max columns include
scheduler and hypervisor noise that no code change explains; compare p50 against
p99 within a row, and compare medians between runs, not maxima.

The engine holds one output buffer per merging thread, so a steady-state merge is
allocation free and the tail is dominated by memory traffic and by the checksum,
not by the allocator.
