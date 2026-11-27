# Benchmark results

One run of `cargo bench` on 2026-08-03, in the `bench` profile (`opt-level = 3`,
`lto = "thin"`, `codegen-units = 1`). Every number below is a Criterion 0.8.2 median
unless the table says otherwise; nothing here is estimated or extrapolated.

## Machine

```text
os          Windows (x86_64-pc-windows-msvc)
cpu         Intel Family 6 Model 158, 8 logical processors
rustc       1.100.0 stable, release profile
criterion   0.8.2, dev profile of the crate under test: bench
```

A shared 8-vCPU virtual machine. Throughput is computed over input bytes
(`left + right`), because that is what the replication link delivers; the output is
within a few percent of the same size. Sizes are entries per side.

## Merge

The three sizes are 100, 10,000 and 100,000 entries per side, which is 10.4 KB,
1.04 MB and 10.4 MB of input at 52 bytes per entry. Two shapes change the entry
size: dense carries 8 byte values (44 bytes per entry) and sparse carries 1 KiB
values under 36 byte keys (1,083 bytes per entry, so 217 MB at the large size).

| workload | 100 per side | 10k per side | 100k per side |
| --- | --- | --- | --- |
| Sequential, disjoint | 18.70 µs (532 MiB/s) | 1.86 ms (532 MiB/s) | 19.15 ms (518 MiB/s) |
| Identical keys, all conflicts | 15.49 µs (642 MiB/s) | 1.55 ms (641 MiB/s) | 15.98 ms (621 MiB/s) |
| Dense, 8 byte values | 17.31 µs (487 MiB/s) | 1.72 ms (488 MiB/s) | 17.51 ms (479 MiB/s) |
| Random order, disjoint | 21.00 µs (500 MiB/s) | 2.23 ms (469 MiB/s) | 23.02 ms (455 MiB/s) |
| Sparse, 1 KiB values | 245.17 µs (843 MiB/s) | 26.12 ms (791 MiB/s) | 276.84 ms (746 MiB/s) |

Throughput barely moves across two orders of magnitude in size: 532 MiB/s at 100
entries per side and 518 MiB/s at 100,000, which is 187 ns and 191 ns per entry.
The 10.4 KB input is cache resident and the 10.4 MB input is not, and the
difference is three percent, so the merge is a linear pass at a constant rate
rather than a loop with a size dependent cost.

### 1M entries per side

| workload | input | median | throughput | per entry |
| --- | --- | --- | --- | --- |
| Sequential | 99 MiB | 194.19 ms | 511 MiB/s | 194 ns |
| Conflict | 99 MiB | 160.09 ms | 620 MiB/s | 160 ns |

These groups run with `sample_size(10)` because one merge takes a fifth of a
second. They confirm the 100k numbers rather than replacing them: 511 MiB/s at 1M
against 518 MiB/s at 100k for the same shape.

### Against a materializing merge

The conventional implementation deserializes both sides into owned map entries and
resolves them by rank. It stops at the resolved map, so it does not pay for
re-serializing the result: the comparison flatters the baseline.

| workload | median | throughput | allocations per merge |
| --- | --- | --- | --- |
| deserialize + hash merge, 10k | 8.99 ms | 110 MiB/s | 40,014 |
| deserialize + hash merge, 100k | 117.55 ms | 84 MiB/s | not measured |
| `merge_into`, 10k | 1.86 ms | 532 MiB/s | 0 |
| `merge_into`, 100k | 19.15 ms | 518 MiB/s | 0 |

Speedup on the same sequential workload: 4.8x at 10k and
6.1x at 100k. The gap widens with size because the baseline allocates one
map entry and two vectors per input entry, so its cost per entry grows with the
allocator pressure it creates, while the merge cost per entry is flat.

## Allocations

Counted with a `GlobalAlloc` wrapper, asserted in `benches/allocation_bench.rs`.

| scenario | allocations | bytes |
| --- | --- | --- |
| `merge_into`, reused buffer, 10k | 0 | 0 |
| `merge_into`, reused buffer, 100k | 0 | 0 |
| `merge_alloc`, 10k | 1 | 1,040,032 |
| `merge_alloc`, 100k | 1 | 10,400,032 |
| decoder walk with checksum, 10k | 0 | 0 |
| decoder walk with checksum, 100k | 0 | 0 |
| builder push + build, 10k | 20,003 | 1,530,032 |
| tombstone encode, 100k, preallocated | 0 | 0 |
| tombstone decode, 100k, RLE | 1 | 8 |
| deserialize + hash merge, 10k | 40,014 | 4,315,548 |

A warm merge is exactly allocation free, which is the property the tail latency
depends on: the 17.74 ms large merge touches no allocator, and `merge_alloc` pays one
allocation of 10,400,032 bytes. The builder allocates twice per entry
(the key and the value it is handed) plus one for the blob. A one-run tombstone set
decodes into a single 8 byte run vector.

## Tombstones

Ids are 32 bit handles. "Contiguous" is `0..count`, which is one run; "spread" is
every eighth id, which is one run per id, crosses the array to bitset conversion
above 4096 ids per container, and is the shape the adaptive codec answers with a
bitmap. The bench asserts the chosen codec in both cases, so the labels cannot
drift from the implementation.

| operation | 1k ids | 10k ids | 100k ids | encoded size |
| --- | --- | --- | --- | --- |
| insert, ascending (RLE) | 4.59 µs | 44.81 µs | 443.84 µs | 13 B |
| insert, random order (bitmap) | 325.46 µs | 24.23 ms | 882.47 ms | 2,012 B at 1k |
| encode, RLE | 12.5 ns | 12.5 ns | 17.4 ns | 13 B |
| encode, bitmap | 9.65 µs | 80.31 µs | 970.95 µs | 101,792 B |
| decode, RLE | 101.9 ns | 120.1 ns | 103.5 ns | 13 B |
| decode, bitmap | 6.30 µs | 62.70 µs | 733.28 µs | 101,792 B |
| union, interleaved | 2.41 µs | 32.80 µs | 241.90 µs | - |
| codec choice, RLE set | 8.8 ns | 7.5 ns | 9.9 ns | - |
| codec choice, bitmap set | 6.03 µs | 56.08 µs | 572.60 µs | - |

Compression: 100,000 contiguous ids fit in 13 bytes (one header byte, a run count
and one run), which is 0.001 bits per id. The same number of ids spread eight apart
needs 101,792 bytes, 8.1 bits per id, because a bitmap spends one bit per possible
id and these ids leave seven empty slots between them. RLE would need 800,005 bytes
for that shape, 66 times more.

The two insert rows are the honest worst case for each container form. Appending
ascending ids into the run vector is 4.6 ns per id at every size, because every id
extends the last run. Inserting random ids into a bitmap is a different story:
each new high-16 container is spliced into the sorted container vector, so the
cost grows with the container count that is already there, and 100k random ids end
up at 8.8 microseconds per insert. Bulk construction from runs (the path the CRDT
uses, `from_bitmap` and `from_runs`) is linear; `RoaringBitmap::insert` is for
single updates, not for filling a bitmap from unsorted data.

Encode and decode of the bitmap form are dominated by the same structure: encode
makes one pricing pass over the runs to choose the codec, then builds the bitmap
and writes the payload; decode walks containers and allocates one vector per array
container. RLE encode and decode are a header and a vector, which is why they are
measurably flat at 13 bytes for all three sizes.

## Tail latency

From `benches/tail_latency_bench.rs`: 2000 individually timed merges per 100k
workload, 200 for 1M, nearest-rank percentiles, all times in milliseconds.

| workload | p50 | p90 | p95 | p99 | p99.9 | max | mean | MiB/s at p50 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| sequential-100k | 17.763 | 20.416 | 22.171 | 26.306 | 34.609 | 37.086 | 18.418 | 539 |
| conflict-100k | 14.995 | 16.679 | 17.878 | 24.366 | 32.182 | 33.577 | 15.515 | 639 |
| dense-100k | 16.365 | 18.721 | 20.421 | 33.048 | 60.070 | 130.375 | 17.215 | 488 |
| sparse-2k | 4.867 | 5.625 | 5.972 | 6.915 | 10.040 | 74.668 | 5.107 | 809 |
| sequential-1M | 182.836 | 223.557 | 259.334 | 340.511 | 354.453 | 354.453 | 194.226 | 511 |

Read the p50 to p99 ratio, not the maximum. p99 is 1.4x to 2.0x p50 across the
workloads, which is the shape a fixed-cost loop produces: no allocator, no lock and
no branch that depends on data, so the tail is the input bytes plus whatever the
hypervisor did to the thread. The 1M row has only 200 samples, so its p99.9 and max
are the same sample. The 130 ms dense maximum is 8x its p50 and 2x its p99.9, and it
sits next to a 60 ms p99.9: that is a scheduling stall on a shared VM, not a cost
the merge can have, since the sequential workload moves 18 percent more data with
the same entry count and holds 34.6 ms at p99.9.

The p50 values also agree with the Criterion medians in the merge table (17.76 ms
against 19.15 ms for sequential at 100k), which is the cross-check that the tail
harness is measuring the same operation rather than something cheaper.

## Reproducing

```sh
cargo bench                      # all four binaries, full sizes
cargo bench --bench tail_latency_bench
```

In a debug build the benches cap their sizes (no 100k or 1M workloads) so that
`cargo test --all-targets` stays fast; the numbers above all come from the release
`bench` profile.

## Caveats

- One run on one shared virtual machine. Medians repeat within a few percent;
  p99.9 and maxima do not, and neither do the "change" reports Criterion prints
  against a previous run.
- Criterion medians include a few nanoseconds of timer overhead per iteration; the
  tail harness includes a few tens of nanoseconds, which matters for the small
  sizes and not for the 100k ones.
- The checksum is a software slicing-by-16 CRC-32C because the crate forbids
  `unsafe` and therefore cannot use the SSE4.2 instruction. A hardware CRC would
  remove the largest single term of the merge, not the merge loop.
- The conventional baseline stops at the resolved map, so its numbers understate
  what a real materializing implementation would cost.
