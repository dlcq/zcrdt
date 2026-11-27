# CRDT correctness

This document states the model, the order the merge relies on, and the proof that
the merge is a join. It also states what the engine does not guarantee, because
most CRDT bugs are really contract bugs.

## State model

A state is a finite map from a non-empty byte key to a register rank

```text
rank(key) = (version: u64, actor: u64, value: bytes, deleted: bool)
```

`version` is the writer's Lamport timestamp, `actor` identifies the replica,
`value` is the payload and `deleted` marks a deletion. The encoding is a function
of the map: entries sorted by key, keys strictly increasing, one entry per key.
So two states with the same map have the same bytes, and vice versa.

## The rank order

Ranks are compared lexicographically on `(version, actor, value, deleted)` with
`bytes` compared byte by byte and `false < true`. For bytes, the standard slice
order applies: a proper prefix sorts before its extensions.

1. The order is total. For any two ranks, either they are equal in all four
   components or one is greater. There is no pair of incomparable ranks.
2. The order is a total order in the mathematical sense: irreflexive,
   antisymmetric, transitive. Componentwise lexicographic order of totally
   ordered components has these properties.
3. Two distinct entries for one key never compare equal, and two entries that
   compare equal are byte-identical. The maximum of a non-empty set of ranks is
   therefore unique, which is what makes the choice of winner deterministic.

Why each component is there:

- `version` first: a write that has observed another write wins over it. This is
  the causal part of last-writer-wins; the crate does not check that the writer
  obeyed it.
- `actor` second: breaks ties between concurrent writes, so every replica picks
  the same winner without coordination. The price is that one actor always beats
  another at the same version.
- `value` third: two ranks that agree on version and actor but differ in value
  cannot come from a correct writer (one actor cannot write twice at one
  version), but the order still has to be total, so the payload decides.
- `deleted` last: with equal version, actor and value (both empty), the deletion
  outranks the live write. Without that, a delete could lose to an identical
  resurrection attempt at the same rank.

## Merge is a join

Treat a missing key as bottom (the empty rank). Define, for every key,

```text
(s join t)(k) = max(s(k), t(k))
```

This is `merge_into`. Because `max` on a total order is commutative, associative
and idempotent, and the definition is pointwise, `join` is commutative,
associative and idempotent on states. Hence:

- `merge(a, b) = merge(b, a)`, byte for byte.
- `merge(merge(a, b), c) = merge(a, merge(b, c))`, byte for byte.
- `merge(a, a) = a`, byte for byte.
- `merge` is the least upper bound: it keeps exactly the winning writes, adds no
  write that was not in an input, and loses none that a later merge needs.

Because the encoding is canonical, convergence needs no comparison logic at the
application layer: replicas that have applied the same writes hold identical
bytes. Convergence in the sense of a state-based CRDT (a CvRDT) follows from the
join being a semilattice operation plus eventual delivery of every write.

## Deletion and tombstones

A deletion is a write: `(version, actor, empty, true)`. It therefore

- beats any live write with a lower version;
- loses to any write with a higher version, so a delete is not final: writing the
  key again after the delete resurrects it, which is the intended
  last-writer-wins behaviour;
- beats an otherwise identical live write, so an update cannot sneak in at the
  delete's own rank.

Keeping the tombstone is what makes the deletion durable: dropping it would let a
replica that never saw the delete win the next merge with its older live value.

## Garbage collection safety

Let `W` be a watermark such that (a) every replica has applied every write with
version at or below `W`, and (b) no future write will carry a version at or below
`W`. Then removing tombstones with version at or below `W` preserves convergence.

Sketch: take a key whose tombstone is dropped on some replica `R`, and suppose a
later merge brings back a live value for it. A live value with a version above
`W` is not a resurrection: it would have outranked the tombstone before the sweep
as well. So the value that comes back has a version at or below `W`, and by (a)
every replica, including the one that still held it, had already applied the
tombstone that outranks it. Contradiction. Condition (b) closes the remaining
gap: a writer that had not yet observed `W` could otherwise still produce a
competing write below it.

The crate cannot verify either condition; `collect_garbage` documents the
obligation, and a test reproduces what a premature sweep costs: the deleted value
comes back from a replica that never applied the delete. Watermarks usually come
from the replication layer (a stable prefix of a replicated log), not from this
crate.

## What is not guaranteed

- No automatic version assignment. The caller must stamp writes with a version
  larger than any version it has observed for that key; the crate never invents
  one, because doing so requires the causality the format does not carry.
- No causal consistency, no read-your-writes across replicas, no conflict
  resolution beyond last-writer-wins. Convergence is a property of delivered
  states, not of the network.
- No cross-key atomicity: a batch of writes is a batch of independent registers.
- No multi-value registers, no operation log, no history: the engine keeps the
  current winner per key and nothing else.

## Test evidence

| property | test |
| --- | --- |
| commutativity | `crdt_properties::merge_is_commutative` |
| associativity | `crdt_properties::merge_is_associative` |
| idempotence | `crdt_properties::merge_is_idempotent` |
| canonical output, strict key order | `crdt_properties::merged_states_are_canonical` |
| rank implemented as specified | `crdt_properties::merge_picks_the_highest_rank_for_every_key` |
| order independence | `crdt_properties::every_merge_order_converges` |
| keys are never dropped | `crdt_properties::every_key_of_every_input_survives` |
| replicas converge | `convergence_tests` (11 tests, including causal delete) |
| concurrent delete versus update | `convergence_tests::concurrent_delete_and_update_resolve_by_actor_without_coordination` |
| GC hazard is real | `convergence_tests::pruning_below_the_watermark_is_what_resurrects_a_value` |
| corrupt input is rejected, never applied | `malformed_input_tests` (19 tests, one of which mutates 3000 blobs) |
| merge result is validated | `merge_tests` (17 tests, including byte-for-byte idempotence) |
