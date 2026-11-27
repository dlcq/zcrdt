//! The CRDT layer: last-writer-wins per key, and tombstone pruning.
//!
//! A state maps each key to the highest-ranked entry ever written for it, ordered by
//! `(version, actor, value, deleted)`. A merge takes the pointwise maximum of two such
//! maps, which is commutative, associative and idempotent, so any two replicas that
//! have seen the same writes are byte-identical. `tests/crdt_properties.rs` checks the
//! laws over generated states.
//!
//! Concurrent writes to one key are ordered by the rank, not by position: this is not
//! a sequence CRDT.

pub mod gc;
pub mod state;

pub use gc::collect_garbage;
pub use state::{Entries, State, StateBuilder};
