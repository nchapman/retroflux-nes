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

use retroflux_state::{Kind, State};
pub(crate) use retroflux_state::{Reader, Writer};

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

impl From<retroflux_state::Error> for SnapshotError {
    fn from(error: retroflux_state::Error) -> Self {
        match error.kind {
            Kind::Invalid { field: "bool", .. } => Self::Value("flag"),
            Kind::Invalid { field, .. } => Self::Value(field),
            _ => Self::Length,
        }
    }
}

/// Widths depend only on loaded storage and the v1 optional slots. Decode
/// into a disposable candidate: a failure can leave earlier fields changed.
pub(crate) trait Pack {
    fn size(&self) -> usize;
    fn put(&self, w: &mut Writer) -> Result<()>;
    fn get(&mut self, r: &mut Reader) -> Result<()>;

    #[cfg(test)]
    fn record(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.size()];
        let mut writer = Writer::new(&mut bytes);
        self.put(&mut writer).unwrap();
        writer.finish().unwrap();
        bytes
    }
}

macro_rules! snapshot_record {
    ($($layout:tt)*) => {
        retroflux_state::state_record!($crate::snapshot::Pack, $crate::snapshot::SnapshotError,
            fn size, put, get; $($layout)*);
    };
}
pub(crate) use snapshot_record;

macro_rules! pack_primitive {
    ($($t:ty),*) => {
        $( impl Pack for $t {
            fn size(&self) -> usize { Self::SIZE }
            fn put(&self, w: &mut Writer) -> Result<()> {
                Ok(w.write(self)?)
            }
            fn get(&mut self, r: &mut Reader) -> Result<()> {
                *self = r.read()?;
                Ok(())
            }
        } )*
    };
}
pack_primitive!(u8, u16, u32, u64, i32, i64, bool);

impl Pack for usize {
    fn size(&self) -> usize {
        u64::SIZE
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        Ok(w.write(&(*self as u64))?)
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = usize::try_from(r.read::<u64>()?).map_err(|_| SnapshotError::Value("size"))?;
        Ok(())
    }
}

impl Pack for Vec<u8> {
    fn size(&self) -> usize {
        self.len()
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        Ok(w.bytes(self)?)
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        Ok(r.bytes_into(self)?)
    }
}

impl Pack for Vec<i64> {
    fn size(&self) -> usize {
        self.len() * i64::SIZE
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        for v in self {
            w.write(v)?;
        }
        Ok(())
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        for v in self {
            *v = r.read()?;
        }
        Ok(())
    }
}

impl<T: Pack, const N: usize> Pack for [T; N] {
    fn size(&self) -> usize {
        self.iter().map(Pack::size).sum()
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        for item in self {
            item.put(w)?;
        }
        Ok(())
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        for item in self {
            item.get(r)?;
        }
        Ok(())
    }
}

impl<A: Pack, B: Pack, C: Pack, D: Pack> Pack for (A, B, C, D) {
    fn size(&self) -> usize {
        self.0.size() + self.1.size() + self.2.size() + self.3.size()
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        self.0.put(w)?;
        self.1.put(w)?;
        self.2.put(w)?;
        self.3.put(w)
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
    fn size(&self) -> usize {
        1 + usize::from(self.is_some())
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        w.write(&self.is_some())?;
        if let Some(v) = self {
            w.write(v)?;
        }
        Ok(())
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        *self = if r.read()? { Some(r.read()?) } else { None };
        Ok(())
    }
}

retroflux_state::state_tags!(Pack, SnapshotError, fn size, put, get;
    Mirroring { Horizontal = 0, Vertical = 1, FourScreen = 2, SingleScreen0 = 3, SingleScreen1 = 4 }
    invalid SnapshotError::Value("mirroring"));

impl Pack for Mmc5Slot {
    fn size(&self) -> usize {
        if matches!(self, Self::Open) { 1 } else { 9 }
    }
    fn put(&self, w: &mut Writer) -> Result<()> {
        match self {
            Self::Open => w.write(&0u8)?,
            Self::Rom(bank) | Self::Wram(bank) => {
                w.write(&if matches!(self, Self::Rom(_)) { 1u8 } else { 2 })?;
                bank.put(w)?;
            }
        }
        Ok(())
    }
    fn get(&mut self, r: &mut Reader) -> Result<()> {
        let tag = r.read::<u8>()?;
        let mut bank = || -> Result<usize> {
            usize::try_from(r.read::<u64>()?).map_err(|_| SnapshotError::Value("bank"))
        };
        *self = match tag {
            0 => Self::Open,
            1 => Self::Rom(bank()?),
            2 => Self::Wram(bank()?),
            _ => return Err(SnapshotError::Value("slot")),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_reports_length_and_value_problems() {
        let mut out = vec![0; 14];
        {
            let mut w = Writer::new(&mut out);
            w.bytes(&[1, 2, 3, 4, 5]).unwrap();
            w.write(&0xbeefu16).unwrap();
            w.write(&-2i32).unwrap();
            w.bytes(&[9, 9, 0x2a]).unwrap();
            w.finish().unwrap();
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
        assert_eq!(false.get(&mut r), Err(SnapshotError::Value("flag")));
        assert_eq!(r.read::<u8>(), Ok(7));
        assert_eq!(
            Mmc5Slot::Open.get(&mut r),
            Err(SnapshotError::Value("slot"))
        );
    }

    #[test]
    fn slots_round_trip() {
        let slots = [Mmc5Slot::Open, Mmc5Slot::Rom(3), Mmc5Slot::Wram(1)];
        let out = slots.record();
        assert_eq!(
            out,
            [0, 1, 3, 0, 0, 0, 0, 0, 0, 0, 2, 1, 0, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(0x1234usize.record(), [0x34, 0x12, 0, 0, 0, 0, 0, 0]);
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
        let out = mirrors.record();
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
