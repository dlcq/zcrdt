//! A single decoded entry, borrowed from the encoded state it was parsed from.

use core::cmp::Ordering;

/// One entry of a state, borrowing its key and value bytes from the input.
///
/// Conflict resolution is a wait-free join: for the same key the entry with the
/// greatest *rank* wins, where rank is the total order
/// `(version, actor, value bytes, deleted)` compared lexicographically.
/// `version` is a Lamport timestamp, `actor` a replica id that breaks ties between
/// concurrent writes, and the remaining fields only separate entries that carry the
/// same dot (which a correct replica never emits twice with different payloads).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry<'a> {
    /// Key bytes, non-empty and strictly increasing within a state.
    pub key: &'a [u8],
    /// Lamport timestamp of the write.
    pub version: u64,
    /// Replica id, used to break version ties deterministically.
    pub actor: u64,
    /// `true` when this entry records a deletion.
    pub deleted: bool,
    /// Value bytes; always empty for a tombstone.
    pub value: &'a [u8],
    /// The entry exactly as encoded, for verbatim copying during a merge.
    pub encoded: &'a [u8],
}

impl Entry<'_> {
    /// Total order used to resolve two entries that share a key.
    ///
    /// The winning side is the greater one. Because this is a total order, the
    /// induced join is commutative, associative and idempotent.
    pub fn rank_cmp(&self, other: &Entry<'_>) -> Ordering {
        self.version
            .cmp(&other.version)
            .then_with(|| self.actor.cmp(&other.actor))
            .then_with(|| self.value.cmp(other.value))
            .then_with(|| (self.deleted as u8).cmp(&(other.deleted as u8)))
    }
}
