//! Compressed delete indexes.
//!
//! Three types, one job each:
//!
//! - [`RoaringBitmap`] — 16 bit containers, array or bitset, for scattered ids.
//! - [`RleSet`] — inclusive runs, for clustered ids.
//! - [`TombstoneSet`] — canonical runs in memory, whichever codec is smaller on the wire.

mod adaptive;
mod bitmap;
mod rle;

pub use adaptive::{CODEC_BITMAP, CODEC_RLE, Codec, TombstoneSet};
pub use bitmap::{Iter as BitmapIter, RoaringBitmap};
pub use rle::{RleSet, Run};

use crate::error::TombstoneError;

/// Bounds-checked reader shared by the two decoders.
#[derive(Debug)]
pub(crate) struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Cursor { bytes, pos: 0 }
    }

    pub(crate) fn remaining(&self) -> usize {
        self.bytes.len() - self.pos
    }

    pub(crate) fn take(&mut self, len: usize) -> Result<&'a [u8], TombstoneError> {
        let available = self.remaining();
        if len > available {
            return Err(TombstoneError::Truncated {
                offset: self.pos,
                needed: len,
                available,
            });
        }
        let slice = &self.bytes[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, TombstoneError> {
        let slice = self.take(1)?;
        Ok(slice[0])
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, TombstoneError> {
        let slice = self.take(2)?;
        Ok(u16::from_le_bytes([slice[0], slice[1]]))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, TombstoneError> {
        let slice = self.take(4)?;
        Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
    }

    pub(crate) fn finish(self) -> Result<(), TombstoneError> {
        if self.remaining() != 0 {
            return Err(TombstoneError::TrailingBytes {
                offset: self.pos,
                extra: self.remaining(),
            });
        }
        Ok(())
    }
}
