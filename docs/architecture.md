# Architecture

## Layers

```text
State / StateBuilder        owns a canonical blob, offers merge and gc
  merge_into                lockstep walk over two blobs, one output buffer
  Decoder                   zero-copy entry reader over one blob
  format                    header layout, entry framing, CRC-32C
  tombstone                 separate compressed delete index (RLE / Roaring)
```

Each layer is usable on its own. `merge_into` works on `&[u8]` and does not know
what a `State` is, which is why the benchmark and the network path exercise the
same code.

## Why flat sorted bytes

A merge is the operation on the hot path of a replicated store, and every
object-graph representation pays for it twice: once to build the graph from the
wire and once to walk it. A flat blob is already in the shape the merge needs, so
both costs disappear:

- Keys are contiguous and sorted, so the merge is a two-way merge of sorted runs
  with no hashing, no tree descent and no allocator traffic.
- An entry the winner keeps verbatim is copied out of the input with one `memcpy`
  of its encoded bytes, including its header, so the output does not need a
  re-encode pass.
- A state is a `&[u8]`, so it can be sent, checksummed, compared, cached or memory
  mapped without a translation layer.

The price is that updates rebuild the blob instead of mutating a node, and that
point lookups are scans. Both are deliberate: the engine is a merge engine. A
replica holds its mutable index elsewhere and ships this blob to peers.

## The merge walk

```text
left, right := decoders over the two inputs
output      := header placeholder
l, r        := next(left), next(right)
while either side has an entry:
    emit the side with the smaller key and advance it
    on equal keys: emit max(l, r) by rank, advance both, count a conflict
finish(left), finish(right)   // exact entry count, no trailing bytes, checksum
patch the output header with the entry count and the CRC-32C
```

The CRC of the output is accumulated while entries are copied out, so the merged
body is hashed exactly once and never re-read. Inputs are verified as they are
walked: framing and key order per entry, then the declared entry count, trailing
bytes and the body checksum in `finish`. A failed merge empties the output and
retains its capacity, so a caller never publishes a half-written blob and never
pays for the buffer twice.

## Why no offset index

A block index or a skip list would make `State::get` logarithmic and would add
bytes per state, a rebuild cost on every write and a second thing to keep
consistent with the body. The merge never needs it. Callers that need point
lookups keep a key index beside the state, and the engine stays one format, one
checksum, one validity rule.

## Validation strategy

Validation is streaming and allocation free: the `Decoder` borrows the input and
checks each entry as it is produced, so a corrupt blob is rejected at the entry
that is corrupt rather than after a full parse. `finish` then proves three global
properties: the entry count is exactly the declared one, no bytes are left over,
and the body CRC-32C matches. `validate` runs the same walk and is the single
entry point a network path needs.

The checksum covers the body only. That lets a header be validated structurally
(including the bound on the entry count) before the body is hashed, and makes the
checksum independent of the entry count so a merge can patch the count and the
CRC into the header at the end without a second body pass.

## Error model

Errors are typed and carry the offset or the pair of values that disagreed
(`TruncatedEntry { offset, needed, available }`, `KeyOrderViolation { offset }`,
`ChecksumMismatch { expected, computed }`, `MergeError::Left(..)` / `Right(..)` to
say which operand failed). No error type erases the cause into a string, and no
path panics on input.

## Garbage collection

`collect_garbage(state, stable_version)` rebuilds the blob without tombstones at
or below the watermark. It rebuilds instead of editing in place because removing
an entry shifts every later offset, so an in-place variant would still rewrite
the tail while risking a torn state if it failed; a rebuild either produces a
complete new blob or returns an error and leaves the input untouched.

The watermark is the whole safety argument: a tombstone may only be dropped once
every replica has applied every write with a version at or below it. Drop it
earlier and a replica that still holds the older value for that key wins the next
merge, resurrecting the value. This is a caller obligation, documented on the
function and pinned by a test that reproduces the resurrection.

## Tombstones

A tombstone entry in the state blob is a last-writer-wins entry with no value. It
carries the version and actor of the deletion, so it competes with later updates
exactly like any other write and can be compared in the merge without extra
metadata.

The compressed delete index (`TombstoneSet`) is a separate structure for a
separate job: shipping a compact set of deleted handles (dictionary indices or
truncated key hashes) next to a checkpoint. It stores runs in memory and picks
between RLE and Roaring per set, pricing both exactly before encoding. Keeping it
out of the state blob is what keeps the merge a pure byte walk: no entry in the
hot path needs to query the index.

## Concurrency

A `State` is immutable once built, and `Send + Sync`. Sharing it across threads
needs no lock; each merging thread owns its output buffer. The crate has no
global mutable state, no interior mutability and no thread pool: parallel merges
are the caller's to schedule, and the cost model (one buffer, no allocation
after warm-up) makes per-thread buffers the natural unit of reuse.

## Rejected alternatives

- In-memory tree or hash map as the primary form: allocates per entry, needs a
  second representation for the wire, and makes every merge an object walk.
- Delta CRDTs with operation logs: smaller updates, but merge requires a causal
  delivery layer and history retention, which is a different product.
- Prefix compression of keys: keys are short in the target workload, so the win
  is small, while reconstruction adds a branch and a byte per entry to the hot
  path of both decode and merge.
- Hardware CRC32C and SIMD: both need `unsafe` intrinsics, and the crate forbids
  `unsafe`. The software slicing-by-16 table is the fastest safe alternative and
  is measured against slicing-by-8 in `docs/benchmark-results.md`.
