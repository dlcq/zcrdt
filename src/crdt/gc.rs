//! Tombstone pruning behind a causal stability floor.
//!
//! A tombstone may only be dropped once every replica has applied it. Otherwise a
//! peer's stale live entry can be merged back and resurrect the value, so the floor
//! is the caller's to compute, and it requires writers to stamp `max_seen + 1`.
//!
//! Leaving a tombstone in place costs space; removing one too early costs data.

use crate::error::FormatError;
use crate::format::{HEADER_LEN, Header, crc32c_append};
use crate::parser::Decoder;

/// Returns `state` with tombstones at or below `stable_version` removed.
///
/// Live entries are untouched and keep their order. The input is fully validated, so
/// a corrupt state is rejected rather than partially rewritten.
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
