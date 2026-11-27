//! Run-length encoded set of `u32` ids: sorted, disjoint, non-touching fixed width
//! runs, so a dense cluster costs eight bytes regardless of its length.

use super::Cursor;
use crate::error::TombstoneError;

/// An inclusive run of ids.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// First id of the run.
    pub start: u32,
    /// Last id of the run, inclusive.
    pub end: u32,
}

impl Run {
    /// Number of ids in the run.
    pub fn cardinality(self) -> u64 {
        u64::from(self.end - self.start) + 1
    }
}

/// A set of `u32` ids stored as canonical runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RleSet {
    runs: Vec<Run>,
}

impl RleSet {
    /// An empty set.
    pub fn new() -> Self {
        RleSet { runs: Vec::new() }
    }

    /// Adds `value`, returning `true` if it was not present.
    pub fn insert(&mut self, value: u32) -> bool {
        let index = self.runs.partition_point(|run| run.start <= value);
        if index > 0 && value <= self.runs[index - 1].end {
            return false;
        }
        let joins_previous = index > 0 && self.runs[index - 1].end.checked_add(1) == Some(value);
        let joins_next =
            index < self.runs.len() && value.checked_add(1) == Some(self.runs[index].start);
        match (joins_previous, joins_next) {
            (false, false) => self.runs.insert(
                index,
                Run {
                    start: value,
                    end: value,
                },
            ),
            (true, false) => self.runs[index - 1].end = value,
            (false, true) => self.runs[index].start = value,
            (true, true) => {
                let next = self.runs.remove(index);
                self.runs[index - 1].end = next.end;
            }
        }
        true
    }

    /// Whether `value` is present.
    pub fn contains(&self, value: u32) -> bool {
        let index = self.runs.partition_point(|run| run.start <= value);
        index > 0 && value <= self.runs[index - 1].end
    }

    /// Number of ids in the set.
    pub fn len(&self) -> u64 {
        self.runs.iter().map(|run| run.cardinality()).sum()
    }

    /// Whether the set holds no ids.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Number of runs.
    pub fn run_count(&self) -> usize {
        self.runs.len()
    }

    /// The runs, in ascending order.
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    /// Union of two sets.
    pub fn union(&self, other: &RleSet) -> RleSet {
        let mut runs: Vec<Run> = Vec::with_capacity(self.runs.len() + other.runs.len());
        let (mut i, mut j) = (0, 0);
        while i < self.runs.len() || j < other.runs.len() {
            let next = match (self.runs.get(i), other.runs.get(j)) {
                (Some(a), Some(b)) => {
                    if a.start <= b.start {
                        i += 1;
                        *a
                    } else {
                        j += 1;
                        *b
                    }
                }
                (Some(a), None) => {
                    i += 1;
                    *a
                }
                (None, Some(b)) => {
                    j += 1;
                    *b
                }
                (None, None) => break,
            };
            match runs.last_mut() {
                Some(last) if next.start <= last.end.saturating_add(1) => {
                    if next.end > last.end {
                        last.end = next.end;
                    }
                }
                _ => runs.push(next),
            }
        }
        RleSet { runs }
    }

    /// Iterates the ids in ascending order.
    pub fn iter(&self) -> impl Iterator<Item = u32> + '_ {
        self.runs.iter().flat_map(|run| run.start..=run.end)
    }

    /// Builds a set from ascending, distinct ids. Not validating: the caller is
    /// always a decoder that produced sorted output.
    pub(crate) fn from_sorted_ids(ids: impl Iterator<Item = u32>) -> RleSet {
        let mut runs: Vec<Run> = Vec::new();
        for id in ids {
            match runs.last_mut() {
                Some(last) if last.end.checked_add(1) == Some(id) => last.end = id,
                Some(last) if last.end >= id => {}
                _ => runs.push(Run { start: id, end: id }),
            }
        }
        RleSet { runs }
    }

    /// Bytes [`RleSet::encode`] appends.
    pub fn encoded_len(&self) -> usize {
        4 + self.runs.len() * 8
    }

    /// Appends `run_count` followed by the runs, little endian.
    pub fn encode(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&(self.runs.len() as u32).to_le_bytes());
        out.extend(self.runs.iter().flat_map(|run| {
            let mut bytes = [0u8; 8];
            bytes[..4].copy_from_slice(&run.start.to_le_bytes());
            bytes[4..].copy_from_slice(&run.end.to_le_bytes());
            bytes
        }));
    }

    /// Decodes a blob produced by [`RleSet::encode`].
    pub fn decode(bytes: &[u8]) -> Result<RleSet, TombstoneError> {
        let mut cursor = Cursor::new(bytes);
        let run_count = cursor.read_u32()?;
        let max_possible = (cursor.remaining() / 8) as u32;
        if run_count > max_possible {
            return Err(TombstoneError::TooManyRuns {
                declared: run_count,
                max_possible,
            });
        }
        let mut runs = Vec::with_capacity(run_count as usize);
        let mut previous_end: Option<u32> = None;
        for index in 0..run_count as usize {
            let start = cursor.read_u32()?;
            let end = cursor.read_u32()?;
            if start > end {
                return Err(TombstoneError::InvalidRun { index, start, end });
            }
            if let Some(previous) = previous_end {
                if start <= previous.saturating_add(1) {
                    return Err(TombstoneError::RunsNotDisjoint { index });
                }
            }
            previous_end = Some(end);
            runs.push(Run { start, end });
        }
        cursor.finish()?;
        Ok(RleSet { runs })
    }
}
