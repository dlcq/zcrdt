//! Zero-copy decoding of a state blob.
//!
//! [`Decoder`] walks entries in place: keys, values and the encoded entry itself are
//! slices borrowed from the input. It never allocates, never copies and never casts
//! a pointer, so unaligned or foreign buffers are safe by construction.

use crate::entry::Entry;
use crate::error::FormatError;
use crate::format::{ENTRY_FIXED_LEN, HEADER_LEN, Header, MIN_ENTRY_LEN, crc32c_append};

/// Sequential reader over the entries of one state.
///
/// A decoder enforces, as it goes: every length fits in the body, keys are
/// non-empty and strictly increasing, a tombstone has no value, the entry count
/// is honoured exactly, no bytes are left over, and the body matches its CRC-32C.
/// Those checks make [`Decoder::finish`] a complete validation of the blob.
#[derive(Debug)]
pub struct Decoder<'a> {
    header: Header,
    body: &'a [u8],
    read: u32,
    pos: usize,
    prev_key: Option<&'a [u8]>,
    crc: u32,
}

impl<'a> Decoder<'a> {
    /// Parses the header and prepares to walk the body.
    pub fn new(bytes: &'a [u8]) -> Result<Self, FormatError> {
        let header = Header::parse(bytes)?;
        Ok(Decoder {
            header,
            body: &bytes[HEADER_LEN..],
            read: 0,
            pos: 0,
            prev_key: None,
            crc: 0,
        })
    }

    /// Builds a decoder over a blob whose header has already been validated and
    /// whose body has already been accepted by [`validate`].
    pub(crate) fn from_verified(header: Header, bytes: &'a [u8]) -> Decoder<'a> {
        Decoder {
            header,
            body: &bytes[HEADER_LEN..],
            read: 0,
            pos: 0,
            prev_key: None,
            crc: 0,
        }
    }

    /// The header this decoder was built from.
    pub fn header(&self) -> Header {
        self.header
    }

    /// Entries not yet returned by [`Decoder::next_entry`].
    pub fn remaining(&self) -> u32 {
        self.header.entry_count - self.read
    }

    /// Returns the next entry, or `None` once the declared count is reached.
    pub fn next_entry(&mut self) -> Result<Option<Entry<'a>>, FormatError> {
        if self.read == self.header.entry_count {
            return Ok(None);
        }
        let start = self.pos;
        let key_len = self.read_u16(start)? as usize;
        if key_len == 0 {
            return Err(FormatError::EmptyKey { offset: start });
        }
        let key = self.take(key_len, start)?;
        let fixed = self.take(ENTRY_FIXED_LEN - 2, start)?;
        let version = u64::from_le_bytes([
            fixed[0], fixed[1], fixed[2], fixed[3], fixed[4], fixed[5], fixed[6], fixed[7],
        ]);
        let actor = u64::from_le_bytes([
            fixed[8], fixed[9], fixed[10], fixed[11], fixed[12], fixed[13], fixed[14], fixed[15],
        ]);
        let deleted = match fixed[16] {
            0 => false,
            1 => true,
            found => {
                return Err(FormatError::InvalidEntryState {
                    offset: start,
                    found,
                });
            }
        };
        let value_len = u32::from_le_bytes([fixed[17], fixed[18], fixed[19], fixed[20]]) as usize;
        if deleted && value_len != 0 {
            return Err(FormatError::TombstoneWithValue { offset: start });
        }
        let value = self.take(value_len, start)?;
        if let Some(prev) = self.prev_key {
            if key <= prev {
                return Err(FormatError::KeyOrderViolation { offset: start });
            }
        }
        self.prev_key = Some(key);
        self.read += 1;
        let encoded = &self.body[start..self.pos];
        self.crc = crc32c_append(self.crc, encoded);
        Ok(Some(Entry {
            key,
            version,
            actor,
            deleted,
            value,
            encoded,
        }))
    }

    /// Verifies that the body was consumed exactly and matches its checksum.
    ///
    /// Must be called after the last entry: a decoder stopped early only reports
    /// the entries it happened to read.
    pub fn finish(self) -> Result<(), FormatError> {
        if self.read != self.header.entry_count {
            return Err(FormatError::TruncatedEntry {
                offset: self.pos,
                needed: MIN_ENTRY_LEN,
                available: 0,
            });
        }
        if self.pos != self.body.len() {
            return Err(FormatError::TrailingBytes {
                offset: self.pos,
                extra: self.body.len() - self.pos,
            });
        }
        if self.crc != self.header.checksum {
            return Err(FormatError::ChecksumMismatch {
                expected: self.header.checksum,
                computed: self.crc,
            });
        }
        Ok(())
    }

    fn take(&mut self, len: usize, offset: usize) -> Result<&'a [u8], FormatError> {
        let available = self.body.len() - self.pos;
        if len > available {
            return Err(FormatError::TruncatedEntry {
                offset,
                needed: len,
                available,
            });
        }
        let slice = &self.body[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    fn read_u16(&mut self, offset: usize) -> Result<u16, FormatError> {
        let s = self.take(2, offset)?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }
}

/// Fully validates a state blob and returns its header.
///
/// This is the only check a caller needs before trusting a blob from the network:
/// it covers the header, every length field, key ordering and the checksum.
pub fn validate(bytes: &[u8]) -> Result<Header, FormatError> {
    let mut decoder = Decoder::new(bytes)?;
    while decoder.next_entry()?.is_some() {}
    decoder.finish()?;
    Header::parse(bytes)
}
