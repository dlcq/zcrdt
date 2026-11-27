//! A CRDT engine for distributed databases: the state of a replica is a single
//! sorted byte blob, and merging two replicas walks both blobs once and writes the
//! winners into a caller supplied buffer.

#![forbid(unsafe_code)]

pub mod crdt;
pub mod entry;
pub mod error;
pub mod format;
pub mod merge;
pub mod parser;
pub mod tombstone;

pub use crdt::{Entries, State, StateBuilder, collect_garbage};
pub use entry::Entry;
pub use error::{BuildError, FormatError, MergeError, TombstoneError};
pub use format::{FORMAT_VERSION, HEADER_LEN, Header, MAGIC};
pub use merge::{MergeStats, merge_alloc, merge_into};
pub use parser::{Decoder, validate};
pub use tombstone::{CODEC_BITMAP, CODEC_RLE, Codec, RleSet, RoaringBitmap, Run, TombstoneSet};
