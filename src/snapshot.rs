//! Fixed-width machine snapshots.
//!
//! Every byte of guest state except the ROM images and the frame output goes
//! into one little-endian record behind a header naming the format version,
//! the mode and the loaded content, so a snapshot is rejected before any
//! live state changes when it was not made by this format for this content.
//! Each device lists its fields once with [`snapshot_record`]; a snapshot
//! test compares the debug images of a restored machine with the original to
//! catch a field that is missed.
//!
//! The SDK accepts exactly the power-on record size for this cartridge.
//! v1 open MMC5 slots omit their offset; only those missing offsets may
//! contribute zero padding at the end. Vector lengths come from the loaded
//! cartridge, never the record. Decoding targets a disposable machine copy:
//! validate mapper slots before rebuilding bus pages, consume the entire
//! record, then validate clocks, raster and audio phases before swapping.
//! The identity distinguishes content; it is not a checksum of mutable RAM.

use std::fmt;

use crate::board::Mmc5Slot;
use crate::rom::Mirroring;

/// Appends bytes to a snapshot.
pub(crate) struct Writer<'a> {
    out: &'a mut Vec<u8>,
}

impl<'a> Writer<'a> {
    pub(crate) fn new(out: &'a mut Vec<u8>) -> Self {
        Self { out }
    }

    pub(crate) fn u8(&mut self, v: u8) {
        self.out.push(v);
    }

    pub(crate) fn u16(&mut self, v: u16) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u32(&mut self, v: u32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn u64(&mut self, v: u64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn i32(&mut self, v: i32) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn i64(&mut self, v: i64) {
        self.out.extend_from_slice(&v.to_le_bytes());
    }

    pub(crate) fn bytes(&mut self, v: &[u8]) {
        self.out.extend_from_slice(v);
    }
}

/// Why a snapshot could not be restored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SnapshotError {
    /// The header does not name this format and version.
    Format,
    /// The snapshot was made for other content or mode.
    Content,
    /// The record is shorter or longer than the layout needs.
    Length,
    /// A field holds a value outside its range.
    Value(&'static str),
}

impl std::error::Error for SnapshotError {}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Format => write!(f, "not a Retroflux NES snapshot of this version"),
            Self::Content => write!(f, "the snapshot was made for other content or mode"),
            Self::Length => write!(f, "the snapshot has the wrong length"),
            Self::Value(field) => write!(f, "invalid snapshot field: {field}"),
        }
    }
}

/// The result of restoring a record.
pub(crate) type Result<T> = std::result::Result<T, SnapshotError>;

/// Reads bytes back from a snapshot.
pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(SnapshotError::Length)?;
        let slice = self.bytes.get(self.pos..end).ok_or(SnapshotError::Length)?;
        self.pos = end;
        Ok(slice)
    }

    pub(crate) fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(
            self.take(2)?
                .try_into()
                .map_err(|_| SnapshotError::Length)?,
        ))
    }

    pub(crate) fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(
            self.take(4)?
                .try_into()
                .map_err(|_| SnapshotError::Length)?,
        ))
    }

    pub(crate) fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_le_bytes(
            self.take(8)?
                .try_into()
                .map_err(|_| SnapshotError::Length)?,
        ))
    }

    pub(crate) fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(
            self.take(4)?
                .try_into()
                .map_err(|_| SnapshotError::Length)?,
        ))
    }

    pub(crate) fn i64(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(
            self.take(8)?
                .try_into()
                .map_err(|_| SnapshotError::Length)?,
        ))
    }

    /// A flag the writer stored as 0 or 1.
    pub(crate) fn flag(&mut self) -> Result<bool> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(SnapshotError::Value("flag")),
        }
    }

    /// One of `n` tags starting at zero.
    pub(crate) fn tag(&mut self, n: u8, field: &'static str) -> Result<u8> {
        let v = self.u8()?;
        if v < n {
            Ok(v)
        } else {
            Err(SnapshotError::Value(field))
        }
    }

    /// Copy `bytes.len()` bytes into `bytes`.
    pub(crate) fn bytes_into(&mut self, bytes: &mut [u8]) -> Result<()> {
        bytes.copy_from_slice(self.take(bytes.len())?);
        Ok(())
    }

    /// Fail unless every byte has been read.
    pub(crate) fn finish(self) -> Result<()> {
        if self.pos == self.bytes.len() {
            Ok(())
        } else {
            Err(SnapshotError::Length)
        }
    }
}

/// One value in a snapshot record. `get` fills existing storage and can
/// partially modify it on failure; only decode into a disposable copy.
pub(crate) trait Pack {
    /// Append the value.
    fn put(&self, w: &mut Writer);
    /// Read the value back into `self`.
    fn get(&mut self, r: &mut Reader) -> Result<()>;
}

/// Implement [`Pack`] for a device over the listed fields, in order.
/// Only the device's own module can list private fields.
macro_rules! snapshot_record {
    ($ty:ty { $($field:ident),* $(,)? }) => {
        impl $crate::snapshot::Pack for $ty {
            fn put(&self, w: &mut $crate::snapshot::Writer) {
                $( $crate::snapshot::Pack::put(&self.$field, w); )*
            }
            fn get(&mut self, r: &mut $crate::snapshot::Reader) -> $crate::snapshot::Result<()> {
                $( $crate::snapshot::Pack::get(&mut self.$field, r)?; )*
                Ok(())
            }
        }
    };
}
pub(crate) use snapshot_record;

macro_rules! pack_primitive {
    ($($t:ty => $put:ident, $get:ident;)*) => {
        $( impl Pack for $t {
            fn put(&self, w: &mut Writer) {
                w.$put(*self);
            }
            fn get(&mut self, r: &mut Reader) -> Result<()> {
                *self = r.$get()?;
                Ok(())
            }
        } )*
    };
}

pack_primitive!(u8 => u8, u8; u16 => u16, u16; u32 => u32, u32; u64 => u64, u64;
    i32 => i32, i32; i64 => i64, i64;);

impl Pack for usize {
    fn put(&self, w: &mut Writer) {
        w.u64(*self as u64);
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = usize::try_from(r.u64()?).map_err(|_| SnapshotError::Value("size"))?;
        Ok(())
    }
}

impl Pack for bool {
    fn put(&self, w: &mut Writer) {
        w.u8(u8::from(*self));
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = r.flag()?;
        Ok(())
    }
}

impl Pack for Vec<u8> {
    fn put(&self, w: &mut Writer) {
        w.bytes(self);
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        r.bytes_into(self)
    }
}

impl Pack for Vec<i64> {
    fn put(&self, w: &mut Writer) {
        for v in self {
            w.i64(*v);
        }
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        for v in self {
            *v = r.i64()?;
        }
        Ok(())
    }
}

impl<T: Pack, const N: usize> Pack for [T; N] {
    fn put(&self, w: &mut Writer) {
        for item in self {
            item.put(w);
        }
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        for item in self {
            item.get(r)?;
        }
        Ok(())
    }
}

impl<A: Pack, B: Pack, C: Pack, D: Pack> Pack for (A, B, C, D) {
    fn put(&self, w: &mut Writer) {
        self.0.put(w);
        self.1.put(w);
        self.2.put(w);
        self.3.put(w);
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        self.0.get(r)?;
        self.1.get(r)?;
        self.2.get(r)?;
        self.3.get(r)?;
        Ok(())
    }
}

impl Pack for Option<u8> {
    fn put(&self, w: &mut Writer) {
        w.u8(u8::from(self.is_some()));
        if let Some(v) = self {
            w.u8(*v);
        }
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = if r.flag()? { Some(r.u8()?) } else { None };
        Ok(())
    }
}

impl Pack for Mirroring {
    fn put(&self, w: &mut Writer) {
        w.u8(match self {
            Self::Horizontal => 0,
            Self::Vertical => 1,
            Self::FourScreen => 2,
            Self::SingleScreen0 => 3,
            Self::SingleScreen1 => 4,
        });
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = match r.tag(5, "mirroring")? {
            0 => Self::Horizontal,
            1 => Self::Vertical,
            2 => Self::FourScreen,
            3 => Self::SingleScreen0,
            _ => Self::SingleScreen1,
        };
        Ok(())
    }
}

impl Pack for Mmc5Slot {
    fn put(&self, w: &mut Writer) {
        match self {
            Self::Open => w.u8(0),
            Self::Rom(bank) => {
                w.u8(1);
                w.u64(*bank as u64);
            }
            Self::Wram(bank) => {
                w.u8(2);
                w.u64(*bank as u64);
            }
        }
    }

    fn get(&mut self, r: &mut Reader) -> Result<()> {
        let tag = r.tag(3, "slot")?;
        let mut bank = || -> Result<usize> {
            usize::try_from(r.u64()?).map_err(|_| SnapshotError::Value("bank"))
        };
        *self = match tag {
            0 => Self::Open,
            1 => Self::Rom(bank()?),
            _ => Self::Wram(bank()?),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_reports_length_and_value_problems() {
        let mut out = vec![1, 2, 3, 4, 5];
        {
            let mut w = Writer::new(&mut out);
            w.u16(0xbeef);
            w.i32(-2);
            w.bytes(&[9, 9, 0x2a]);
        }
        let mut r = Reader::new(&out);
        let mut five = [0u8; 5];
        five.get(&mut r).unwrap();
        assert_eq!(five, [1, 2, 3, 4, 5]);
        let mut pad = [7u8; 2];
        pad.get(&mut r).unwrap();
        assert_eq!(pad, [0xef, 0xbe]);
        let mut quad = (0i32, 0u8, 0u8, 0u8);
        quad.get(&mut r).unwrap();
        assert_eq!(quad, (-2, 9, 9, 0x2a));
        assert_eq!(r.finish(), Ok(()));

        let mut short = Reader::new(&out[..out.len() - 1]);
        let mut bytes = vec![0u8; out.len()];
        assert_eq!(bytes.get(&mut short), Err(SnapshotError::Length));

        let mut r = Reader::new(&[2, 7, 0xff]);
        assert_eq!(r.flag(), Err(SnapshotError::Value("flag")));
        assert_eq!(r.tag(8, "tag"), Ok(7));
        assert_eq!(r.tag(8, "tag"), Err(SnapshotError::Value("tag")));
    }

    #[test]
    fn slots_round_trip() {
        let slots = [Mmc5Slot::Open, Mmc5Slot::Rom(3), Mmc5Slot::Wram(1)];
        let mut out = Vec::new();
        slots.put(&mut Writer::new(&mut out));
        let mut back = [Mmc5Slot::Wram(0), Mmc5Slot::Open, Mmc5Slot::Open];
        back.get(&mut Reader::new(&out)).unwrap();
        assert_eq!(back, slots);

        let mirrors = [
            Mirroring::Horizontal,
            Mirroring::Vertical,
            Mirroring::FourScreen,
            Mirroring::SingleScreen0,
            Mirroring::SingleScreen1,
        ];
        let mut out = Vec::new();
        mirrors.put(&mut Writer::new(&mut out));
        let mut back = [Mirroring::Vertical; 5];
        back.get(&mut Reader::new(&out)).unwrap();
        assert_eq!(back, mirrors);

        let out = vec![5];
        assert_eq!(
            Mirroring::Horizontal.get(&mut Reader::new(&out)),
            Err(SnapshotError::Value("mirroring"))
        );
    }
}
