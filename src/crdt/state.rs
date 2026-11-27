//! An owned state and the builder that produces one.

use core::cmp::Ordering;

use crate::crdt::gc::collect_garbage;
use crate::entry::Entry;
use crate::error::{BuildError, FormatError, MergeError};
use crate::format::{
    HEADER_LEN, Header, crc32c, entry_encoded_len, header_from_bytes, write_entry,
};
use crate::merge::{MergeStats, merge_into};
use crate::parser::{Decoder, validate};

/// A replica state, owned and in canonical wire form.
///
/// Construct one with [`State::parse`] from untrusted bytes or with
/// [`StateBuilder`]; the invariant is that `bytes` passed [`validate`], so reading
/// it cannot fail. Cloning a state is one allocation and one copy; merging two states
/// does not need to clone either of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    bytes: Vec<u8>,
    header: Header,
}

impl State {
    /// A state with no entries.
    pub fn empty() -> State {
        let header = Header {
            entry_count: 0,
            checksum: 0,
        };
        State {
            bytes: header.to_bytes().to_vec(),
            header,
        }
    }

    /// Validates `bytes` and copies them.
    pub fn parse(bytes: &[u8]) -> Result<State, FormatError> {
        validate(bytes)?;
        Ok(State {
            bytes: bytes.to_vec(),
            header: header_from_bytes(bytes),
        })
    }

    /// Takes ownership of `bytes` after validating them.
    pub fn from_vec(bytes: Vec<u8>) -> Result<State, FormatError> {
        validate(&bytes)?;
        let header = header_from_bytes(&bytes);
        Ok(State { bytes, header })
    }

    /// The canonical encoding.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The encoding, without copying.
    pub fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }

    /// Number of entries, live and tombstoned.
    pub fn entry_count(&self) -> u32 {
        self.header.entry_count
    }

    /// Whether the state holds no entries at all.
    pub fn is_empty(&self) -> bool {
        self.header.entry_count == 0
    }

    /// Size of the canonical encoding in bytes.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Looks up one key in `O(n)` — states carry no offset table, see
    /// docs/architecture.md for why and for what to do instead.
    pub fn get(&self, key: &[u8]) -> Result<Option<Entry<'_>>, FormatError> {
        let mut decoder = Decoder::from_verified(self.header, &self.bytes);
        while let Some(entry) = decoder.next_entry()? {
            match entry.key.cmp(key) {
                Ordering::Less => continue,
                Ordering::Equal => return Ok(Some(entry)),
                Ordering::Greater => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Iterates all entries in key order.
    pub fn entries(&self) -> Entries<'_> {
        Entries {
            decoder: Decoder::from_verified(self.header, &self.bytes),
        }
    }

    /// Merges another state into this one, allocating the result.
    pub fn merge(&self, other: &State) -> Result<State, MergeError> {
        let mut bytes = Vec::with_capacity(self.bytes.len() + other.bytes.len());
        self.merge_into(other, &mut bytes)?;
        let header = header_from_bytes(&bytes);
        Ok(State { bytes, header })
    }

    /// Merges another state into a caller supplied buffer.
    ///
    /// `output` holds the merged encoding on success and is empty on failure,
    /// matching [`merge_into`].
    pub fn merge_into(
        &self,
        other: &State,
        output: &mut Vec<u8>,
    ) -> Result<MergeStats, MergeError> {
        merge_into(&self.bytes, &other.bytes, output)
    }

    /// Drops tombstones at or below `stable_version`.
    ///
    /// Only call this with a version every replica has applied; see
    /// [`collect_garbage`] for the precondition and what a violation costs.
    pub fn gc(&self, stable_version: u64) -> Result<State, FormatError> {
        State::from_vec(collect_garbage(&self.bytes, stable_version)?)
    }
}

impl Default for State {
    fn default() -> Self {
        State::empty()
    }
}

/// Iterator over the entries of a [`State`].
#[derive(Debug)]
pub struct Entries<'a> {
    decoder: Decoder<'a>,
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>, FormatError>;

    fn next(&mut self) -> Option<Self::Item> {
        match self.decoder.next_entry() {
            Ok(Some(entry)) => Some(Ok(entry)),
            Ok(None) => None,
            Err(error) => Some(Err(error)),
        }
    }
}

#[derive(Debug)]
struct PendingEntry {
    key: Vec<u8>,
    value: Vec<u8>,
    version: u64,
    actor: u64,
    deleted: bool,
}

/// Collects entries in any order and emits one canonical state.
///
/// Duplicate keys are rejected rather than resolved: a builder that has to pick a
/// winner would hide a bug in the caller's conflict handling.
#[derive(Debug, Default)]
pub struct StateBuilder {
    entries: Vec<PendingEntry>,
}

impl StateBuilder {
    /// An empty builder.
    pub fn new() -> StateBuilder {
        StateBuilder {
            entries: Vec::new(),
        }
    }

    /// A builder that preallocates room for `capacity` entries.
    pub fn with_capacity(capacity: usize) -> StateBuilder {
        StateBuilder {
            entries: Vec::with_capacity(capacity),
        }
    }

    /// Adds a live entry. `version` is the write's Lamport timestamp, `actor` the
    /// replica id that breaks ties.
    pub fn push(
        &mut self,
        key: impl Into<Vec<u8>>,
        value: impl Into<Vec<u8>>,
        version: u64,
        actor: u64,
    ) {
        self.entries.push(PendingEntry {
            key: key.into(),
            value: value.into(),
            version,
            actor,
            deleted: false,
        });
    }

    /// Adds a deletion for `key`.
    pub fn push_tombstone(&mut self, key: impl Into<Vec<u8>>, version: u64, actor: u64) {
        self.entries.push(PendingEntry {
            key: key.into(),
            value: Vec::new(),
            version,
            actor,
            deleted: true,
        });
    }

    /// Number of entries pushed so far.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing has been pushed.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Sorts, validates and encodes into one exactly sized buffer.
    pub fn build(mut self) -> Result<State, BuildError> {
        self.entries.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        if self.entries.len() > u32::MAX as usize {
            return Err(BuildError::TooManyEntries);
        }
        let mut total = HEADER_LEN;
        for (index, entry) in self.entries.iter().enumerate() {
            if entry.key.is_empty() {
                return Err(BuildError::EmptyKey);
            }
            if entry.key.len() > u16::MAX as usize {
                return Err(BuildError::KeyTooLong {
                    len: entry.key.len(),
                });
            }
            if entry.value.len() > u32::MAX as usize {
                return Err(BuildError::ValueTooLong {
                    len: entry.value.len(),
                });
            }
            if entry.deleted && !entry.value.is_empty() {
                return Err(BuildError::TombstoneWithValue);
            }
            if index > 0 && self.entries[index - 1].key == entry.key {
                return Err(BuildError::DuplicateKey {
                    key: entry.key.clone(),
                });
            }
            total += entry_encoded_len(entry.key.len(), entry.value.len());
        }
        let mut bytes = Vec::with_capacity(total);
        bytes.resize(HEADER_LEN, 0);
        for entry in &self.entries {
            write_entry(
                &entry.key,
                entry.version,
                entry.actor,
                entry.deleted,
                &entry.value,
                &mut bytes,
            );
        }
        let header = Header {
            entry_count: self.entries.len() as u32,
            checksum: crc32c(&bytes[HEADER_LEN..]),
        };
        bytes[..HEADER_LEN].copy_from_slice(&header.to_bytes());
        Ok(State { bytes, header })
    }
}
