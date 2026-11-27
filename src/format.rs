//! Binary format constants, the 16 byte header and the CRC-32C used to detect corruption.
//!
//! Layout (little endian throughout, no padding, no pointer casts):
//!
//! ```text
//! offset  size  field
//! 0       4     magic "ZCRD"
//! 4       2     format version (u16)
//! 6       2     flags (u16, must be 0)
//! 8       4     entry count (u32)
//! 12      4     CRC-32C of the body (u32)
//! 16      ...   body: `entry count` entries, keys strictly increasing
//! ```

use crate::error::FormatError;

/// Magic number, ASCII `ZCRD`.
pub const MAGIC: [u8; 4] = *b"ZCRD";
/// Only this version is accepted.
pub const FORMAT_VERSION: u16 = 1;
/// Bytes before the first entry.
pub const HEADER_LEN: usize = 16;
/// Bytes of an entry that are independent of key and value length.
pub const ENTRY_FIXED_LEN: usize = 23;
/// Smallest legal entry: fixed part plus a one byte key.
pub const MIN_ENTRY_LEN: usize = ENTRY_FIXED_LEN + 1;
/// Entry discriminator for a live value.
pub const STATE_LIVE: u8 = 0;
/// Entry discriminator for a tombstone.
pub const STATE_TOMBSTONE: u8 = 1;

/// The 16 byte header. `checksum` covers the body only, never the header itself,
/// so a header can be validated structurally before the body is hashed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// Number of entries in the body.
    pub entry_count: u32,
    /// CRC-32C of the body bytes.
    pub checksum: u32,
}

impl Header {
    /// Parses and validates the header, including the bound on `entry_count`.
    ///
    /// The bound rejects a header that claims more entries than the body could
    /// possibly hold, so callers never loop `u32::MAX` times over a 20 byte blob.
    pub fn parse(bytes: &[u8]) -> Result<Header, FormatError> {
        if bytes.len() < HEADER_LEN {
            return Err(FormatError::InsufficientHeader { len: bytes.len() });
        }
        let found = [bytes[0], bytes[1], bytes[2], bytes[3]];
        if found != MAGIC {
            return Err(FormatError::BadMagic { found });
        }
        let version = u16::from_le_bytes([bytes[4], bytes[5]]);
        if version != FORMAT_VERSION {
            return Err(FormatError::UnsupportedVersion { found: version });
        }
        let flags = u16::from_le_bytes([bytes[6], bytes[7]]);
        if flags != 0 {
            return Err(FormatError::UnsupportedFlags { found: flags });
        }
        let entry_count = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
        let checksum = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]);
        let body_len = bytes.len() - HEADER_LEN;
        let max_possible = (body_len / MIN_ENTRY_LEN) as u32;
        if entry_count > max_possible {
            return Err(FormatError::TooManyEntries {
                declared: entry_count,
                max_possible,
            });
        }
        Ok(Header {
            entry_count,
            checksum,
        })
    }

    /// Encodes the header into its 16 byte wire form.
    pub fn to_bytes(self) -> [u8; HEADER_LEN] {
        let mut out = [0u8; HEADER_LEN];
        out[0..4].copy_from_slice(&MAGIC);
        out[4..6].copy_from_slice(&FORMAT_VERSION.to_le_bytes());
        out[6..8].copy_from_slice(&0u16.to_le_bytes());
        out[8..12].copy_from_slice(&self.entry_count.to_le_bytes());
        out[12..16].copy_from_slice(&self.checksum.to_le_bytes());
        out
    }
}

/// Reads the header fields without validating them.
///
/// Only for buffers this crate produced; a blob from anywhere else must go through
/// [`Header::parse`].
pub(crate) fn header_from_bytes(bytes: &[u8]) -> Header {
    Header {
        entry_count: u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]),
        checksum: u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]),
    }
}

/// Encoded size of one entry. Saturates only for inputs that are themselves
/// rejected, so callers can size a buffer without a second bounds check.
pub fn entry_encoded_len(key_len: usize, value_len: usize) -> usize {
    ENTRY_FIXED_LEN + key_len + value_len
}

/// Appends an entry without validating it; every caller in this crate validates
/// first (see [`StateBuilder`](crate::StateBuilder)) so the hot path stays branch-free.
pub(crate) fn write_entry(
    key: &[u8],
    version: u64,
    actor: u64,
    deleted: bool,
    value: &[u8],
    out: &mut Vec<u8>,
) {
    out.extend_from_slice(&(key.len() as u16).to_le_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&actor.to_le_bytes());
    out.push(if deleted { STATE_TOMBSTONE } else { STATE_LIVE });
    out.extend_from_slice(&(value.len() as u32).to_le_bytes());
    out.extend_from_slice(value);
}

/// Reflected Castagnoli polynomial.
const POLY: u32 = 0x82F6_3B78;

/// Number of table slices: one 16 byte block per iteration, one table per byte.
const SLICES: usize = 16;

const fn build_tables() -> [[u32; 256]; SLICES] {
    let mut tables = [[0u32; 256]; SLICES];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ POLY
            } else {
                crc >> 1
            };
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut k = 1;
    while k < SLICES {
        let mut i = 0;
        while i < 256 {
            let prev = tables[k - 1][i];
            tables[k][i] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            i += 1;
        }
        k += 1;
    }
    tables
}

static TABLES: [[u32; 256]; SLICES] = build_tables();

/// CRC-32C (Castagnoli) of `data`.
pub fn crc32c(data: &[u8]) -> u32 {
    crc32c_append(0, data)
}

/// Continues a CRC-32C over `data`, where `prev` is a previously finalized value
/// (0 for the empty prefix). Slicing-by-16 is the fastest software formulation that
/// needs no `unsafe` or hardware intrinsic; see docs/performance.md for the measured
/// difference against slicing-by-8 on this machine.
pub fn crc32c_append(prev: u32, data: &[u8]) -> u32 {
    let t = &TABLES;
    let mut crc = !prev;
    let mut chunks = data.chunks_exact(16);
    for c in &mut chunks {
        let a = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
        let b = u32::from_le_bytes([c[4], c[5], c[6], c[7]]);
        let d = u32::from_le_bytes([c[8], c[9], c[10], c[11]]);
        let e = u32::from_le_bytes([c[12], c[13], c[14], c[15]]);
        crc = t[15][(a & 0xFF) as usize]
            ^ t[14][((a >> 8) & 0xFF) as usize]
            ^ t[13][((a >> 16) & 0xFF) as usize]
            ^ t[12][(a >> 24) as usize]
            ^ t[11][(b & 0xFF) as usize]
            ^ t[10][((b >> 8) & 0xFF) as usize]
            ^ t[9][((b >> 16) & 0xFF) as usize]
            ^ t[8][(b >> 24) as usize]
            ^ t[7][(d & 0xFF) as usize]
            ^ t[6][((d >> 8) & 0xFF) as usize]
            ^ t[5][((d >> 16) & 0xFF) as usize]
            ^ t[4][(d >> 24) as usize]
            ^ t[3][(e & 0xFF) as usize]
            ^ t[2][((e >> 8) & 0xFF) as usize]
            ^ t[1][((e >> 16) & 0xFF) as usize]
            ^ t[0][(e >> 24) as usize];
    }
    let remainder = chunks.remainder();
    let (words, tail) = remainder.split_at(remainder.len() - remainder.len() % 8);
    let mut words = words.chunks_exact(8);
    for c in &mut words {
        let lo = u32::from_le_bytes([c[0], c[1], c[2], c[3]]) ^ crc;
        crc = t[7][(lo & 0xFF) as usize]
            ^ t[6][((lo >> 8) & 0xFF) as usize]
            ^ t[5][((lo >> 16) & 0xFF) as usize]
            ^ t[4][(lo >> 24) as usize]
            ^ t[3][c[4] as usize]
            ^ t[2][c[5] as usize]
            ^ t[1][c[6] as usize]
            ^ t[0][c[7] as usize];
    }
    for &byte in tail {
        crc = (crc >> 8) ^ t[0][((crc ^ byte as u32) & 0xFF) as usize];
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bit-at-a-time reference, straight from the CRC-32C definition.
    fn crc32c_bitwise(data: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ POLY
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    #[test]
    fn the_slicing_implementation_matches_the_reference_for_every_tail_length() {
        let data: Vec<u8> = (0..200u8)
            .map(|i| i.wrapping_mul(37).wrapping_add(11))
            .collect();
        for len in 0..=data.len() {
            assert_eq!(
                crc32c(&data[..len]),
                crc32c_bitwise(&data[..len]),
                "length {len}"
            );
        }
    }

    #[test]
    fn known_crc32c_check_value() {
        // The CRC-32C check value every implementation is published against.
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
    }

    #[test]
    fn appending_matches_hashing_the_concatenation() {
        let left = b"zero-copy merge engine";
        let right = b"crc32c slicing-by-eight";
        let mut whole = left.to_vec();
        whole.extend_from_slice(right);
        assert_eq!(crc32c_append(crc32c(left), right), crc32c(&whole));
    }

    #[test]
    fn a_header_round_trips_through_bytes() {
        let header = Header {
            entry_count: 4,
            checksum: 0xDEAD_BEEF,
        };
        let mut blob = header.to_bytes().to_vec();
        blob.resize(HEADER_LEN + 4 * MIN_ENTRY_LEN, 0);
        assert_eq!(Header::parse(&blob), Ok(header));
    }

    #[test]
    fn a_header_reserves_no_room_for_a_count_it_cannot_hold() {
        let header = Header {
            entry_count: 4,
            checksum: 0,
        };
        assert!(matches!(
            Header::parse(&header.to_bytes()),
            Err(crate::error::FormatError::TooManyEntries { declared: 4, .. })
        ));
    }
}
