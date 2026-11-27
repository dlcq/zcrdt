//! The CRDT layer: what the state means and how it converges.
//!
//! # Model
//!
//! `zcrdt` implements a **last-writer-wins element map with tombstones** (an LWW-Map
//! in the Shapiro et al. taxonomy). A state is a function from key to the entry with
//! the highest rank among all entries ever written for that key, where rank is
//! `(version, actor, value bytes, deleted)` compared lexicographically.
//!
//! - `version` is a Lamport timestamp. It encodes causality: a write that observed
//!   version `v` is stamped `v + 1` or higher.
//! - `actor` is a replica id. It breaks ties between concurrent writes, so both
//!   replicas pick the same winner without coordination.
//! - `value` and the tombstone flag are the payload. They appear in the order only to
//!   make the relation total for entries that carry the same dot, which a correct
//!   replica never emits with two different payloads.
//!
//! A deletion is an entry, so "delete then update" and "update then delete" resolve
//! by exactly the same rule as two updates: the greater rank survives.
//!
//! # Why it converges
//!
//! Merging picks the greater entry per key under a total order, i.e. it is a
//! pointwise maximum over a totally ordered set:
//!
//! - commutative — `max(a, b) == max(b, a)`;
//! - associative — `max(max(a, b), c) == max(a, max(b, c))`;
//! - idempotent — `max(a, a) == a`.
//!
//! The key space is the semilattice product, so the whole state is a join-semilattice
//! and any two replicas that have merged the same set of states are byte-identical,
//! in any merge order, with any duplicates. tests/crdt_properties.rs checks all four
//! laws over generated states.
//!
//! # What it is not
//!
//! This is not a sequence CRDT: there is no ordering of concurrent inserts within a
//! key. It is also not a counter, a set with add/remove semantics, or anything else
//! that needs per-element causal context beyond the version. Choosing it means
//! choosing last-writer-wins conflict resolution for every key.

pub mod gc;
pub mod state;

pub use gc::collect_garbage;
pub use state::{Entries, State, StateBuilder};
