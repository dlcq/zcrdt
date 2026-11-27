//! Adaptive tombstone storage: canonical runs in memory, RLE or Roaring on the wire.
//!
//! RLE costs `8 * runs + 4` bytes and wins when ids cluster; the Roaring layout wins
//! when they are scattered. Both prices are computed from the runs before writing, so
//! choosing costs one walk and no trial encode.

use super::{Cursor, RleSet, RoaringBitmap};
use crate::error::TombstoneError;

/// Leading byte of an encoded set.
pub const CODEC_RLE: u8 = 0;
/// Leading byte of an encoded set.
pub const CODEC_BITMAP: u8 = 1;

/// Which compression a tombstone set is stored with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    /// Fixed width runs.
    Rle,
    /// Roaring containers.
    Bitmap,
}

/// A set of deleted-key handles, compressed adaptively.
///
/// Ids are 32 bit handles assigned by the caller, such as a dictionary index or a
/// truncated key hash. This is the compact delete index shipped with a checkpoint; the
/// CRDT tombstones with Lamport timestamps live in the state blob.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TombstoneSet {
    runs: RleSet,
}

impl TombstoneSet {
    /// An empty set.
    pub fn new() -> Self {
        TombstoneSet {
            runs: RleSet::new(),
        }
    }

    /// Adds `id`, returning `true` if it was not present.
    pub fn insert(&mut self, id: u32) -> bool {
        self.runs.insert(id)
    }

    /// Whether `id` is present.
    pub fn contains(&self, id: u32) -> bool {
        self.runs.contains(id)
    }

    /// Number of ids in the set.
    pub fn len(&self) -> u64 {
        self.runs.len()
    }

    /// Whether the set is empty.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Number of runs.
    pub fn run_count(&self) -> usize {
        self.runs.run_count()
    }

    /// Union of two sets.
    pub fn union(&self, other: &TombstoneSet) -> TombstoneSet {
        TombstoneSet {
            runs: self.runs.union(&other.runs),
        }
    }

    /// Iterates the ids in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.runs.iter()
    }

    /// The Roaring view of this set.
    pub fn to_bitmap(&self) -> RoaringBitmap {
        RoaringBitmap::from_runs(self.runs.runs())
    }

    /// Adopts a Roaring bitmap as a run set.
    pub fn from_bitmap(bitmap: &RoaringBitmap) -> TombstoneSet {
        TombstoneSet {
            runs: RleSet::from_sorted_ids(bitmap.iter()),
        }
    }

    /// The smaller of the two encodings for this set.
    pub fn codec(&self) -> Codec {
        if self.rle_encoded_len() <= self.bitmap_encoded_len() {
            Codec::Rle
        } else {
            Codec::Bitmap
        }
    }

    /// Bytes [`TombstoneSet::encode`] appends.
    pub fn encoded_len(&self) -> usize {
        self.chosen_len(self.codec())
    }

    fn chosen_len(&self, codec: Codec) -> usize {
        1 + match codec {
            Codec::Rle => self.rle_encoded_len(),
            Codec::Bitmap => self.bitmap_encoded_len(),
        }
    }

    /// Bytes the RLE form needs, including its run count.
    pub fn rle_encoded_len(&self) -> usize {
        self.runs.encoded_len()
    }

    /// Bytes the Roaring form would need, computed from the runs without building it.
    pub fn bitmap_encoded_len(&self) -> usize {
        let mut total = 4usize;
        let mut current_high: Option<u32> = None;
        let mut cardinality = 0u64;
        let flush = |high: Option<u32>, cardinality: u64, total: &mut usize| {
            if high.is_some() {
                *total += 7 + payload_len(cardinality);
            }
        };
        for run in self.runs.runs() {
            let mut start = run.start;
            loop {
                let high = start >> 16;
                if current_high != Some(high) {
                    flush(current_high, cardinality, &mut total);
                    current_high = Some(high);
                    cardinality = 0;
                }
                let block_end = (((u64::from(high) + 1) << 16) - 1) as u32;
                let segment_end = run.end.min(block_end);
                cardinality += u64::from(segment_end - start) + 1;
                if segment_end >= run.end {
                    break;
                }
                start = segment_end + 1;
            }
        }
        flush(current_high, cardinality, &mut total);
        total
    }

    /// Appends the codec byte and the chosen payload.
    pub fn encode(&self, out: &mut Vec<u8>) {
        self.encode_as(self.codec(), out);
    }

    fn encode_as(&self, codec: Codec, out: &mut Vec<u8>) {
        match codec {
            Codec::Rle => {
                out.push(CODEC_RLE);
                self.runs.encode(out);
            }
            Codec::Bitmap => {
                out.push(CODEC_BITMAP);
                self.to_bitmap().encode(out);
            }
        }
    }

    /// Appends the set to a fresh buffer sized exactly.
    ///
    /// Prices the runs once; [`TombstoneSet::encoded_len`] followed by
    /// [`TombstoneSet::encode`] would price them twice.
    pub fn to_bytes(&self) -> Vec<u8> {
        let codec = self.codec();
        let mut out = Vec::with_capacity(self.chosen_len(codec));
        self.encode_as(codec, &mut out);
        out
    }

    /// Decodes a blob produced by [`TombstoneSet::encode`].
    ///
    /// The payload is materialized as runs.
    pub fn decode(bytes: &[u8]) -> Result<TombstoneSet, TombstoneError> {
        let mut cursor = Cursor::new(bytes);
        let codec = cursor.read_u8()?;
        let payload = cursor.take(cursor.remaining())?;
        let runs = match codec {
            CODEC_RLE => RleSet::decode(payload)?,
            CODEC_BITMAP => RleSet::from_sorted_ids(RoaringBitmap::decode(payload)?.iter()),
            found => return Err(TombstoneError::UnknownCodec { found }),
        };
        Ok(TombstoneSet { runs })
    }
}

fn payload_len(cardinality: u64) -> usize {
    if cardinality <= 4096 {
        2 * cardinality as usize
    } else {
        8192
    }
}
