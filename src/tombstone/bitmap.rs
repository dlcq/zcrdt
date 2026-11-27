//! A Roaring bitmap: sorted 16 bit containers, each an array below 4096 elements
//! and a `65536` bit bitset above it.
//!
//! The container layout follows the Roaring paper. The wire format is this crate's
//! own (see docs/memory-layout.md); it is deliberately not the official
//! `RoaringArray` byte layout, so blobs are not interchangeable with other Roaring
//! implementations.

use super::Cursor;
use crate::error::TombstoneError;
use crate::tombstone::Run;

const ARRAY_MAX: usize = 4096;
const BITSET_WORDS: usize = 1024;
const BITSET_BYTES: usize = BITSET_WORDS * 8;
const CONTAINER_HEADER_LEN: usize = 7;
const KIND_ARRAY: u8 = 0;
const KIND_BITSET: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Values {
    Array(Vec<u16>),
    Bitset(Box<[u64; BITSET_WORDS]>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Container {
    high: u16,
    values: Values,
}

impl Container {
    fn insert(&mut self, low: u16) -> bool {
        let needs_conversion = match &mut self.values {
            Values::Array(values) => {
                let Err(position) = values.binary_search(&low) else {
                    return false;
                };
                values.insert(position, low);
                values.len() > ARRAY_MAX
            }
            Values::Bitset(bits) => {
                let word = usize::from(low / 64);
                let bit = 1u64 << (low % 64);
                let had = bits[word] & bit != 0;
                bits[word] |= bit;
                return !had;
            }
        };
        if needs_conversion {
            let grown = core::mem::replace(&mut self.values, Values::Array(Vec::new()));
            self.values = to_bitset(grown);
        }
        true
    }

    fn contains(&self, low: u16) -> bool {
        match &self.values {
            Values::Array(values) => values.binary_search(&low).is_ok(),
            Values::Bitset(bits) => bits[usize::from(low / 64)] & (1u64 << (low % 64)) != 0,
        }
    }

    fn cardinality(&self) -> u64 {
        match &self.values {
            Values::Array(values) => values.len() as u64,
            Values::Bitset(bits) => bits.iter().map(|w| u64::from(w.count_ones())).sum(),
        }
    }

    fn encoded_len(&self) -> usize {
        CONTAINER_HEADER_LEN
            + match &self.values {
                Values::Array(values) => values.len() * 2,
                Values::Bitset(_) => BITSET_BYTES,
            }
    }

    fn union(&self, other: &Container) -> Container {
        let values = match (&self.values, &other.values) {
            (Values::Array(a), Values::Array(b)) => {
                let mut merged: Vec<u16> = Vec::with_capacity(a.len() + b.len());
                let (mut i, mut j) = (0, 0);
                while i < a.len() && j < b.len() {
                    match a[i].cmp(&b[j]) {
                        core::cmp::Ordering::Less => {
                            merged.push(a[i]);
                            i += 1;
                        }
                        core::cmp::Ordering::Greater => {
                            merged.push(b[j]);
                            j += 1;
                        }
                        core::cmp::Ordering::Equal => {
                            merged.push(a[i]);
                            i += 1;
                            j += 1;
                        }
                    }
                }
                merged.extend_from_slice(&a[i..]);
                merged.extend_from_slice(&b[j..]);
                if merged.len() > ARRAY_MAX {
                    to_bitset(Values::Array(merged))
                } else {
                    Values::Array(merged)
                }
            }
            (Values::Bitset(a), Values::Bitset(b)) => {
                let mut bits = Box::new([0u64; BITSET_WORDS]);
                for i in 0..BITSET_WORDS {
                    bits[i] = a[i] | b[i];
                }
                Values::Bitset(bits)
            }
            (Values::Bitset(bits), Values::Array(values))
            | (Values::Array(values), Values::Bitset(bits)) => {
                let mut merged = bits.clone();
                for &low in values {
                    merged[usize::from(low / 64)] |= 1u64 << (low % 64);
                }
                Values::Bitset(merged)
            }
        };
        Container {
            high: self.high,
            values,
        }
    }
}

fn to_bitset(values: Values) -> Values {
    let Values::Array(array) = values else {
        return values;
    };
    let mut bits = Box::new([0u64; BITSET_WORDS]);
    for low in array {
        bits[usize::from(low / 64)] |= 1u64 << (low % 64);
    }
    Values::Bitset(bits)
}

/// A set of `u32` ids compressed as Roaring containers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoaringBitmap {
    containers: Vec<Container>,
}

impl RoaringBitmap {
    /// An empty set.
    pub fn new() -> Self {
        RoaringBitmap {
            containers: Vec::new(),
        }
    }

    /// Adds `value`, returning `true` if it was not present.
    pub fn insert(&mut self, value: u32) -> bool {
        let high = (value >> 16) as u16;
        let low = value as u16;
        match self.containers.binary_search_by_key(&high, |c| c.high) {
            Ok(index) => self.containers[index].insert(low),
            Err(index) => {
                self.containers.insert(
                    index,
                    Container {
                        high,
                        values: Values::Array(vec![low]),
                    },
                );
                true
            }
        }
    }

    /// Whether `value` is present.
    pub fn contains(&self, value: u32) -> bool {
        let high = (value >> 16) as u16;
        match self.containers.binary_search_by_key(&high, |c| c.high) {
            Ok(index) => self.containers[index].contains(value as u16),
            Err(_) => false,
        }
    }

    /// Number of ids in the set.
    pub fn len(&self) -> u64 {
        self.containers.iter().map(Container::cardinality).sum()
    }

    /// Whether the set holds no ids.
    pub fn is_empty(&self) -> bool {
        self.containers.is_empty()
    }

    /// Number of 16 bit containers.
    pub fn container_count(&self) -> usize {
        self.containers.len()
    }

    /// Union of two sets.
    pub fn union(&self, other: &RoaringBitmap) -> RoaringBitmap {
        let mut containers = Vec::with_capacity(self.containers.len() + other.containers.len());
        let (mut i, mut j) = (0, 0);
        while i < self.containers.len() && j < other.containers.len() {
            let a = &self.containers[i];
            let b = &other.containers[j];
            match a.high.cmp(&b.high) {
                core::cmp::Ordering::Less => {
                    containers.push(a.clone());
                    i += 1;
                }
                core::cmp::Ordering::Greater => {
                    containers.push(b.clone());
                    j += 1;
                }
                core::cmp::Ordering::Equal => {
                    containers.push(a.union(b));
                    i += 1;
                    j += 1;
                }
            }
        }
        containers.extend_from_slice(&self.containers[i..]);
        containers.extend_from_slice(&other.containers[j..]);
        RoaringBitmap { containers }
    }

    /// Iterates the ids in ascending order.
    pub fn iter(&self) -> Iter<'_> {
        Iter {
            containers: &self.containers,
            container_index: 0,
            array_index: 0,
            word_index: 0,
            word_bits: 0,
        }
    }

    /// Builds the canonical container form of a sorted, disjoint run list.
    pub(crate) fn from_runs(runs: &[Run]) -> RoaringBitmap {
        let mut containers = Vec::new();
        let mut index = 0;
        if runs.is_empty() {
            return RoaringBitmap { containers };
        }
        let mut pending_start = runs[0].start;
        while index < runs.len() {
            let high = (pending_start >> 16) as u16;
            let block_end = (u32::from(high) << 16) | 0xFFFF;
            let mut segments: Vec<(u16, u16)> = Vec::new();
            let mut cardinality = 0u64;
            loop {
                let run = runs[index];
                let segment_end = run.end.min(block_end);
                segments.push((
                    (pending_start & 0xFFFF) as u16,
                    (segment_end & 0xFFFF) as u16,
                ));
                cardinality += u64::from(segment_end - pending_start) + 1;
                if run.end <= block_end {
                    index += 1;
                    if index == runs.len() {
                        break;
                    }
                    pending_start = runs[index].start;
                    if (pending_start >> 16) as u16 != high {
                        break;
                    }
                } else {
                    pending_start = segment_end + 1;
                    break;
                }
            }
            let values = if cardinality <= ARRAY_MAX as u64 {
                let mut array = Vec::with_capacity(cardinality as usize);
                for &(start, end) in &segments {
                    for low in start..=end {
                        array.push(low);
                    }
                }
                Values::Array(array)
            } else {
                let mut bits = Box::new([0u64; BITSET_WORDS]);
                for &(start, end) in &segments {
                    for low in start..=end {
                        bits[usize::from(low / 64)] |= 1u64 << (low % 64);
                    }
                }
                Values::Bitset(bits)
            };
            containers.push(Container { high, values });
        }
        RoaringBitmap { containers }
    }

    /// Bytes [`RoaringBitmap::encode`] appends.
    pub fn encoded_len(&self) -> usize {
        4 + self
            .containers
            .iter()
            .map(Container::encoded_len)
            .sum::<usize>()
    }

    /// Appends the container table in little endian form.
    pub fn encode(&self, out: &mut Vec<u8>) {
        let container_count = self.containers.len() as u32;
        out.extend_from_slice(&container_count.to_le_bytes());
        for container in &self.containers {
            out.extend_from_slice(&container.high.to_le_bytes());
            match &container.values {
                Values::Array(values) => {
                    out.push(KIND_ARRAY);
                    out.extend_from_slice(&(values.len() as u32).to_le_bytes());
                    extend_u16(out, values);
                }
                Values::Bitset(bits) => {
                    out.push(KIND_BITSET);
                    let cardinality: u32 = bits.iter().map(|w| w.count_ones()).sum();
                    out.extend_from_slice(&cardinality.to_le_bytes());
                    extend_u64(out, &bits[..]);
                }
            }
        }
    }

    /// Decodes a blob produced by [`RoaringBitmap::encode`], rejecting anything that
    /// is not in canonical form.
    pub fn decode(bytes: &[u8]) -> Result<RoaringBitmap, TombstoneError> {
        let mut cursor = Cursor::new(bytes);
        let container_count = cursor.read_u32()?;
        let max_possible = (cursor.remaining() / CONTAINER_HEADER_LEN) as u32;
        if container_count > max_possible {
            return Err(TombstoneError::TooManyContainers {
                declared: container_count,
                max_possible,
            });
        }
        let mut containers = Vec::with_capacity(container_count as usize);
        let mut previous_high = None;
        for index in 0..container_count as usize {
            let high = cursor.read_u16()?;
            if previous_high.is_some_and(|previous| high <= previous) {
                return Err(TombstoneError::ContainersNotAscending { index });
            }
            previous_high = Some(high);
            let kind = cursor.read_u8()?;
            let cardinality = cursor.read_u32()?;
            if cardinality == 0 {
                return Err(TombstoneError::EmptyContainer { index });
            }
            let values = match kind {
                KIND_ARRAY => {
                    if cardinality as usize > ARRAY_MAX {
                        return Err(TombstoneError::ArrayTooLarge {
                            index,
                            card: cardinality,
                        });
                    }
                    let payload = cursor.take(cardinality as usize * 2)?;
                    let mut array = Vec::with_capacity(cardinality as usize);
                    let mut previous = None;
                    for pair in payload.chunks_exact(2) {
                        let low = u16::from_le_bytes([pair[0], pair[1]]);
                        if previous.is_some_and(|previous| low <= previous) {
                            return Err(TombstoneError::ArrayNotAscending { index });
                        }
                        previous = Some(low);
                        array.push(low);
                    }
                    Values::Array(array)
                }
                KIND_BITSET => {
                    let payload = cursor.take(BITSET_BYTES)?;
                    let mut bits = Box::new([0u64; BITSET_WORDS]);
                    let mut actual = 0u32;
                    for (word_index, chunk) in payload.chunks_exact(8).enumerate() {
                        let word = u64::from_le_bytes([
                            chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6],
                            chunk[7],
                        ]);
                        actual += word.count_ones();
                        bits[word_index] = word;
                    }
                    if actual != cardinality {
                        return Err(TombstoneError::CardinalityMismatch {
                            index,
                            declared: cardinality,
                            actual,
                        });
                    }
                    Values::Bitset(bits)
                }
                found => return Err(TombstoneError::InvalidContainerKind { index, found }),
            };
            containers.push(Container { high, values });
        }
        cursor.finish()?;
        Ok(RoaringBitmap { containers })
    }
}

/// Appends 16 bit values as little endian bytes, one batch per 64 bytes.
///
/// Pushing element by element costs a capacity check and a `memcpy` per value, which
/// is what the payload writers used to do; a batch makes the vector see one of each
/// per 64 bytes instead.
fn extend_u16(out: &mut Vec<u8>, values: &[u16]) {
    let mut batch = [0u8; 64];
    for chunk in values.chunks(32) {
        let mut len = 0;
        for value in chunk {
            batch[len..len + 2].copy_from_slice(&value.to_le_bytes());
            len += 2;
        }
        out.extend_from_slice(&batch[..len]);
    }
}

/// Appends 64 bit words as little endian bytes, one batch per 64 bytes.
fn extend_u64(out: &mut Vec<u8>, words: &[u64]) {
    let mut batch = [0u8; 64];
    for chunk in words.chunks(8) {
        let mut len = 0;
        for word in chunk {
            batch[len..len + 8].copy_from_slice(&word.to_le_bytes());
            len += 8;
        }
        out.extend_from_slice(&batch[..len]);
    }
}

impl FromIterator<u32> for RoaringBitmap {
    fn from_iter<T: IntoIterator<Item = u32>>(iter: T) -> Self {
        let mut set = RoaringBitmap::new();
        for value in iter {
            set.insert(value);
        }
        set
    }
}

/// Ascending iterator over a [`RoaringBitmap`].
#[derive(Debug)]
pub struct Iter<'a> {
    containers: &'a [Container],
    container_index: usize,
    array_index: usize,
    word_index: usize,
    word_bits: u64,
}

impl Iterator for Iter<'_> {
    type Item = u32;

    fn next(&mut self) -> Option<u32> {
        while let Some(container) = self.containers.get(self.container_index) {
            let base = u32::from(container.high) << 16;
            match &container.values {
                Values::Array(values) => {
                    if let Some(&low) = values.get(self.array_index) {
                        self.array_index += 1;
                        return Some(base | u32::from(low));
                    }
                }
                Values::Bitset(bits) => loop {
                    if self.word_bits != 0 {
                        let bit = self.word_bits.trailing_zeros();
                        self.word_bits &= self.word_bits - 1;
                        let low = (self.word_index - 1) * 64 + bit as usize;
                        return Some(base | low as u32);
                    }
                    if self.word_index == BITSET_WORDS {
                        break;
                    }
                    self.word_bits = bits[self.word_index];
                    self.word_index += 1;
                },
            }
            self.container_index += 1;
            self.array_index = 0;
            self.word_index = 0;
            self.word_bits = 0;
        }
        None
    }
}
