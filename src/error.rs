//! Error types for the state format, the merge engine and state construction.

use core::fmt;

/// Why a state blob was rejected.
///
/// Every variant carries the byte offset or the concrete values needed to locate the
/// defect in a corrupted or hostile payload; no input is echoed back untruncated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormatError {
    /// The blob is shorter than the 16 byte header.
    InsufficientHeader { len: usize },
    /// First four bytes are not `ZCRD`.
    BadMagic { found: [u8; 4] },
    /// The format version is newer (or older) than this build understands.
    UnsupportedVersion { found: u16 },
    /// Reserved header bits are set.
    UnsupportedFlags { found: u16 },
    /// `entry_count` cannot fit in the remaining bytes even at the minimum entry size.
    TooManyEntries { declared: u32, max_possible: u32 },
    /// An entry started at `offset` but the body ends before it is complete.
    TruncatedEntry {
        offset: usize,
        needed: usize,
        available: usize,
    },
    /// Bytes remain after the declared number of entries.
    TrailingBytes { offset: usize, extra: usize },
    /// The body does not match the CRC-32C stored in the header.
    ChecksumMismatch { expected: u32, computed: u32 },
    /// A key of length zero carries no meaning and is rejected.
    EmptyKey { offset: usize },
    /// Keys must be strictly increasing; this one is not.
    KeyOrderViolation { offset: usize },
    /// The live/tombstone discriminator is neither 0 nor 1.
    InvalidEntryState { offset: usize, found: u8 },
    /// A tombstone carries a value body.
    TombstoneWithValue { offset: usize },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::InsufficientHeader { len } => {
                write!(f, "blob is {len} bytes, header needs 16")
            }
            FormatError::BadMagic { found } => {
                write!(f, "bad magic {found:02x?}, expected 5a 43 52 44 (\"ZCRD\")")
            }
            FormatError::UnsupportedVersion { found } => {
                write!(f, "unsupported format version {found}")
            }
            FormatError::UnsupportedFlags { found } => {
                write!(f, "unsupported header flags {found:#06x}")
            }
            FormatError::TooManyEntries {
                declared,
                max_possible,
            } => write!(
                f,
                "header declares {declared} entries but the body holds at most {max_possible}"
            ),
            FormatError::TruncatedEntry {
                offset,
                needed,
                available,
            } => write!(
                f,
                "entry at offset {offset} needs {needed} bytes, {available} available"
            ),
            FormatError::TrailingBytes { offset, extra } => {
                write!(f, "{extra} trailing bytes at offset {offset}")
            }
            FormatError::ChecksumMismatch { expected, computed } => write!(
                f,
                "checksum mismatch: header says {expected:#010x}, body hashes to {computed:#010x}"
            ),
            FormatError::EmptyKey { offset } => write!(f, "empty key at offset {offset}"),
            FormatError::KeyOrderViolation { offset } => {
                write!(
                    f,
                    "key at offset {offset} is not greater than its predecessor"
                )
            }
            FormatError::InvalidEntryState { offset, found } => write!(
                f,
                "entry at offset {offset} has state byte {found}, expected 0 or 1"
            ),
            FormatError::TombstoneWithValue { offset } => {
                write!(f, "tombstone at offset {offset} carries a value body")
            }
        }
    }
}

impl std::error::Error for FormatError {}

/// Why a merge failed. Failures are always attributable to one side.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeError {
    /// The left operand is not a valid state.
    Left(FormatError),
    /// The right operand is not a valid state.
    Right(FormatError),
    /// The two states together hold more than `u32::MAX` entries.
    EntryCountOverflow,
}

impl fmt::Display for MergeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MergeError::Left(e) => write!(f, "left operand: {e}"),
            MergeError::Right(e) => write!(f, "right operand: {e}"),
            MergeError::EntryCountOverflow => {
                write!(f, "merged entry count exceeds u32::MAX")
            }
        }
    }
}

impl std::error::Error for MergeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            MergeError::Left(e) | MergeError::Right(e) => Some(e),
            MergeError::EntryCountOverflow => None,
        }
    }
}

/// Why a [`StateBuilder`](crate::StateBuilder) could not produce a state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// The same key was supplied twice; the builder has no conflict rule.
    DuplicateKey { key: Vec<u8> },
    /// Keys must be at least one byte.
    EmptyKey,
    /// Keys are capped by the 16 bit length field.
    KeyTooLong { len: usize },
    /// Values are capped by the 32 bit length field.
    ValueTooLong { len: usize },
    /// A tombstone was pushed with a non-empty value.
    TombstoneWithValue,
    /// More than `u32::MAX` entries were pushed.
    TooManyEntries,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::DuplicateKey { key } => {
                write!(f, "duplicate key {:?}", String::from_utf8_lossy(key))
            }
            BuildError::EmptyKey => write!(f, "empty key"),
            BuildError::KeyTooLong { len } => {
                write!(f, "key is {len} bytes, maximum is 65535")
            }
            BuildError::ValueTooLong { len } => {
                write!(f, "value is {len} bytes, maximum is 4294967295")
            }
            BuildError::TombstoneWithValue => write!(f, "tombstone carries a value"),
            BuildError::TooManyEntries => write!(f, "more than 4294967295 entries"),
        }
    }
}

impl std::error::Error for BuildError {}

/// Why a compressed tombstone set was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TombstoneError {
    /// A field or payload extends past the end of the blob.
    Truncated {
        offset: usize,
        needed: usize,
        available: usize,
    },
    /// The leading codec byte is neither RLE nor bitmap.
    UnknownCodec { found: u8 },
    /// The declared run count cannot fit in the remaining bytes.
    TooManyRuns { declared: u32, max_possible: u32 },
    /// A run with `start > end`.
    InvalidRun { index: usize, start: u32, end: u32 },
    /// Runs must be sorted and separated by at least one absent id.
    RunsNotDisjoint { index: usize },
    /// The declared container count cannot fit in the remaining bytes.
    TooManyContainers { declared: u32, max_possible: u32 },
    /// A container kind byte is neither array nor bitset.
    InvalidContainerKind { index: usize, found: u8 },
    /// A container with no elements is never canonical.
    EmptyContainer { index: usize },
    /// An array container holds more than 4096 elements.
    ArrayTooLarge { index: usize, card: u32 },
    /// An array container's elements are not strictly increasing.
    ArrayNotAscending { index: usize },
    /// Container keys must be strictly increasing.
    ContainersNotAscending { index: usize },
    /// A bitset container's declared cardinality disagrees with its bits.
    CardinalityMismatch {
        index: usize,
        declared: u32,
        actual: u32,
    },
    /// Bytes remain after the declared runs or containers.
    TrailingBytes { offset: usize, extra: usize },
}

impl fmt::Display for TombstoneError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TombstoneError::Truncated {
                offset,
                needed,
                available,
            } => write!(
                f,
                "tombstone blob: {needed} bytes needed at offset {offset}, {available} available"
            ),
            TombstoneError::UnknownCodec { found } => {
                write!(
                    f,
                    "unknown tombstone codec {found}, expected 0 (RLE) or 1 (bitmap)"
                )
            }
            TombstoneError::TooManyRuns {
                declared,
                max_possible,
            } => write!(
                f,
                "declared {declared} runs but the blob holds at most {max_possible}"
            ),
            TombstoneError::InvalidRun { index, start, end } => {
                write!(f, "run {index} is empty or inverted: {start}..={end}")
            }
            TombstoneError::RunsNotDisjoint { index } => write!(
                f,
                "run {index} overlaps or touches the previous run instead of being separate"
            ),
            TombstoneError::TooManyContainers {
                declared,
                max_possible,
            } => write!(
                f,
                "declared {declared} containers but the blob holds at most {max_possible}"
            ),
            TombstoneError::InvalidContainerKind { index, found } => write!(
                f,
                "container {index} has kind {found}, expected 0 (array) or 1 (bitset)"
            ),
            TombstoneError::EmptyContainer { index } => {
                write!(
                    f,
                    "container {index} is empty, which is not a canonical encoding"
                )
            }
            TombstoneError::ArrayTooLarge { index, card } => {
                write!(
                    f,
                    "array container {index} holds {card} elements, maximum is 4096"
                )
            }
            TombstoneError::ArrayNotAscending { index } => {
                write!(f, "array container {index} is not strictly ascending")
            }
            TombstoneError::ContainersNotAscending { index } => {
                write!(f, "container {index} does not sort after its predecessor")
            }
            TombstoneError::CardinalityMismatch {
                index,
                declared,
                actual,
            } => write!(
                f,
                "bitset container {index} declares {declared} bits set but {actual} are"
            ),
            TombstoneError::TrailingBytes { offset, extra } => {
                write!(f, "{extra} trailing bytes at offset {offset}")
            }
        }
    }
}

impl std::error::Error for TombstoneError {}
