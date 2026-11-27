# zcrdt

Zero-copy CRDT merge for distributed databases. A replica state is one sorted byte
blob, and merging two replicas is a single ordered walk over their bytes: no
deserialization, no intermediate objects, no per-entry allocation.

## What it guarantees

- Merge is the least upper bound of a join semilattice, so it is commutative,
  associative and idempotent. Replicas that have applied the same writes hold
  byte-identical states, whatever order the writes arrived in.
- The encoding is canonical: one byte string per logical state, so states can be
  compared, hashed or deduplicated by bytes alone.
- Every blob is verified on the way in: magic, version, flags, entry count, key
  order, entry framing and a CRC-32C over the body. Corrupt input is rejected with
  a typed error and never partially applied.
- `#![forbid(unsafe_code)]`, no runtime dependencies, `Send + Sync`.

## Model

Each key holds a last-writer-wins register. A write carries a Lamport `version`
and an `actor` id; the pair orders writes, with the actor breaking ties between
concurrent writes to the same key. A deletion is a write with an empty value and
the `deleted` flag set, so it competes with concurrent updates on the same terms.
Merge keeps, for every key, the entry with the highest rank
`(version, actor, value, deleted)`. See `docs/crdt-correctness.md` for the ordering
proof and its preconditions.

## Usage

```rust
use zcrdt::{StateBuilder, merge_into};

let mut a = StateBuilder::new();
a.push(b"user:1".to_vec(), b"alice".to_vec(), 7, 1);
a.push_tombstone(b"user:2".to_vec(), 9, 1);
let a = a.build().expect("valid state");

let mut b = StateBuilder::new();
b.push(b"user:1".to_vec(), b"bob".to_vec(), 8, 2);
let b = b.build().expect("valid state");

// The output buffer is caller owned and is reused across merges.
let mut buffer = Vec::new();
merge_into(a.as_bytes(), b.as_bytes(), &mut buffer).expect("valid inputs");

// One live entry (user:1 -> bob, version 8 beats version 7) and the tombstone
// for user:2, which only a garbage collection below version 9 may drop.
let merged = zcrdt::State::from_vec(buffer).expect("merge output is canonical");
assert_eq!(merged.entry_count(), 2);
```

Reading a blob from the network costs one pass:

```rust
# let bytes = zcrdt::State::empty().into_bytes();
let header = zcrdt::validate(&bytes).expect("blob is well formed");
let state = zcrdt::State::from_vec(bytes).expect("validated");
assert_eq!(header.entry_count as usize, state.entry_count() as usize);
```

## Wire format at a glance

```text
offset  size  field
0       4     magic "ZCRD"
4       2     format version (1)
6       2     flags (0)
8       4     entry count
12      4     CRC-32C of the body (offset 16 onwards)
16      ...   entries, keys strictly increasing

entry:
0       2     key length
2       ..    key
..      8     version
..      8     actor
..      1     state: 0 live, 1 tombstone
..      4     value length (0 for tombstones)
..      ..    value
```

`docs/memory-layout.md` has the byte-exact tombstone encodings and the per-entry
overhead arithmetic.

## Complexity

| operation | time | extra memory |
| --- | --- | --- |
| `merge_into` | O(N + M) comparisons, one pass over both inputs | caller buffer, `left.len() + right.len()` capacity |
| `merge_alloc` | same | one exact allocation |
| `validate`, `Decoder` walk | O(body) | O(1) |
| `State::parse`, `from_vec` | O(bytes) copy after validation | one owned copy |
| `State::get` | O(N) scan | O(1) |
| `State::entries` iteration | O(1) per entry | O(1) |
| `collect_garbage` | O(N) | one new blob |
| tombstone `insert` | O(log runs) search plus a run-vector shift | amortized 8 bytes per run |
| tombstone `encode` | O(runs) | exact sized output |

`State::get` is a scan on purpose: states carry no offset table (see
`docs/architecture.md`), so point lookups belong in the caller cache, not here.

## Limits

- Last-writer-wins registers only. No multi-value registers, no causal
  dependency tracking, no automatic version assignment: the caller stamps
  `version` and is responsible for making it larger than every version it has
  observed for that key.
- Garbage collection is only safe with a watermark every replica has applied. A
  premature sweep resurrects deleted values; the precondition and its cost are
  documented on `collect_garbage`.
- The Roaring bitmap wire format is this crate's own, chosen so the encoder can
  price both encodings exactly before writing. It is not interchangeable with
  other Roaring implementations.
- No cross-key atomicity and no transactions: one key, one register.

## Repository layout

```text
src/format.rs        header, byte layout, CRC-32C
src/parser.rs        zero-copy decoder and full-blob validation
src/entry.rs         borrowed entry and its rank order
src/merge.rs         lockstep merge into a caller buffer
src/crdt/state.rs    owned canonical state and builder
src/crdt/gc.rs       watermark garbage collection
src/tombstone/       RLE set, Roaring bitmap, adaptive codec
benches/             throughput, allocation count, tail latency
docs/                architecture, layout, correctness, performance, results
tests/               behaviour, properties, malformed input, convergence
```

## Commands

```sh
cargo test --all-targets --all-features
cargo clippy --all-targets --all-features -- -D warnings
cargo fmt --all -- --check
cargo bench
```
