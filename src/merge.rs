//! Linear merge of two canonical states over `&'[u8]`.
//!
//! Both inputs are walked once, in lockstep, by key order. The result is written
//! into a caller supplied buffer; no intermediate objects, no per-entry
//! allocation and no copy the caller did not ask for.

use core::cmp::Ordering;

use crate::entry::Entry;
use crate::error::MergeError;
use crate::format::{HEADER_LEN, Header, crc32c_append};
use crate::parser::Decoder;

/// What a merge produced.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MergeStats {
    /// Entries in the merged state.
    pub entries: u32,
    /// Keys present in both operands.
    pub conflicts: u32,
}

/// Merges `left` and `right` into `output`.
///
/// On success `output` holds the canonical merged state and its previous contents
/// are gone. On error `output` is emptied: a failed merge never leaves a
/// half-written state behind for a caller to publish. Capacity is retained across
/// calls, so a reused buffer allocates at most once.
///
/// The merge is `O(N + M)` key comparisons and a single pass over the bytes of
/// both inputs plus the bytes written. Entries the winner keeps verbatim are
/// copied with one `memcpy` of their encoded form.
#[must_use = "the merge result must be checked"]
pub fn merge_into(
    left: &[u8],
    right: &[u8],
    output: &mut Vec<u8>,
) -> Result<MergeStats, MergeError> {
    output.clear();
    match merge_inner(left, right, output) {
        Ok(stats) => Ok(stats),
        Err(err) => {
            output.clear();
            Err(err)
        }
    }
}

/// Merges two states into a freshly allocated buffer.
pub fn merge_alloc(left: &[u8], right: &[u8]) -> Result<Vec<u8>, MergeError> {
    let mut output = Vec::with_capacity(left.len() + right.len());
    merge_into(left, right, &mut output)?;
    Ok(output)
}

fn merge_inner(left: &[u8], right: &[u8], output: &mut Vec<u8>) -> Result<MergeStats, MergeError> {
    let mut left_decoder = Decoder::new(left).map_err(MergeError::Left)?;
    let mut right_decoder = Decoder::new(right).map_err(MergeError::Right)?;
    output.reserve(left.len().saturating_add(right.len()));
    output.resize(HEADER_LEN, 0);

    let mut crc = 0u32;
    let mut entries = 0u32;
    let mut conflicts = 0u32;
    let mut left_entry = left_decoder.next_entry().map_err(MergeError::Left)?;
    let mut right_entry = right_decoder.next_entry().map_err(MergeError::Right)?;

    loop {
        match (left_entry, right_entry) {
            (None, None) => break,
            (Some(entry), None) => {
                emit(entry, output, &mut crc, &mut entries)?;
                left_entry = left_decoder.next_entry().map_err(MergeError::Left)?;
            }
            (None, Some(entry)) => {
                emit(entry, output, &mut crc, &mut entries)?;
                right_entry = right_decoder.next_entry().map_err(MergeError::Right)?;
            }
            (Some(l), Some(r)) => match l.key.cmp(r.key) {
                Ordering::Less => {
                    emit(l, output, &mut crc, &mut entries)?;
                    left_entry = left_decoder.next_entry().map_err(MergeError::Left)?;
                }
                Ordering::Greater => {
                    emit(r, output, &mut crc, &mut entries)?;
                    right_entry = right_decoder.next_entry().map_err(MergeError::Right)?;
                }
                Ordering::Equal => {
                    conflicts = conflicts.saturating_add(1);
                    let winner = if l.rank_cmp(&r) == Ordering::Less {
                        r
                    } else {
                        l
                    };
                    emit(winner, output, &mut crc, &mut entries)?;
                    left_entry = left_decoder.next_entry().map_err(MergeError::Left)?;
                    right_entry = right_decoder.next_entry().map_err(MergeError::Right)?;
                }
            },
        }
    }

    left_decoder.finish().map_err(MergeError::Left)?;
    right_decoder.finish().map_err(MergeError::Right)?;
    let header = Header {
        entry_count: entries,
        checksum: crc,
    };
    output[..HEADER_LEN].copy_from_slice(&header.to_bytes());
    Ok(MergeStats { entries, conflicts })
}

#[inline]
fn emit(
    entry: Entry<'_>,
    output: &mut Vec<u8>,
    crc: &mut u32,
    entries: &mut u32,
) -> Result<(), MergeError> {
    *entries = entries
        .checked_add(1)
        .ok_or(MergeError::EntryCountOverflow)?;
    *crc = crc32c_append(*crc, entry.encoded);
    output.extend_from_slice(entry.encoded);
    Ok(())
}
