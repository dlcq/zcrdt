//! Tombstone pruning.
//!
//! # When a tombstone may be dropped
//!
//! A tombstone at version `v` is only removable once **every** replica has applied
//! `v` — causal stability. If instead one replica still holds a live entry for the
//! same key at version `u < v`, dropping the tombstone on a peer and then merging
//! that stale entry back would resurrect the value. That is data loss, so this
//! module will not guess: the caller passes a floor, and only tombstones with
//! `version <= floor` are removed.
//!
//! Writing a safe floor requires that every replica stamps writes with a Lamport
//! timestamp greater than any version it has observed (`version = max_seen + 1`).
//! Then `floor = min over replicas of max_seen` is stable: any write that has not
//! been applied everywhere yet carries a version above `floor`, so it cannot be
//! silently suppressed by a tombstone that was pruned, and any entry it could
//! still conflict with was already seen by everyone.
//!
//! A replica that cannot compute that floor must not call this. Leaving tombstones
//! in place costs space; removing them too early costs data.

use crate::error::FormatError;
use crate::format::{HEADER_LEN, Header, crc32c_append};
use crate::parser::Decoder;

/// Returns `state` with tombstones at or below `stable_version` removed.
///
/// Live entries are never touched and their relative order is preserved. The input
/// is fully validated, including its checksum, so a corrupt state is rejected rather
/// than partially rewritten.
pub fn collect_garbage(state: &[u8], stable_version: u64) -> Result<Vec<u8>, FormatError> {
    let mut decoder = Decoder::new(state)?;
    let mut out = Vec::with_capacity(state.len());
    out.resize(HEADER_LEN, 0);
    let mut checksum = 0u32;
    let mut entry_count = 0u32;
    while let Some(entry) = decoder.next_entry()? {
        if entry.deleted && entry.version <= stable_version {
            continue;
        }
        checksum = crc32c_append(checksum, entry.encoded);
        out.extend_from_slice(entry.encoded);
        entry_count += 1;
    }
    decoder.finish()?;
    let header = Header {
        entry_count,
        checksum,
    };
    out[..HEADER_LEN].copy_from_slice(&header.to_bytes());
    Ok(out)
}
