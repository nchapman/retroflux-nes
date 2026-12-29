//! iNES and NES 2.0 cartridge parsing.
//!
//! Only the header fields needed to map a board are interpreted. Unsupported
//! boards are rejected explicitly rather than guessed at.

/// Nametable mirroring arrangement requested by the header or mapper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirroring {
    /// Horizontal arrangement (vertical mirroring flag clear).
    Horizontal,
    /// Vertical arrangement (vertical mirroring flag set).
    Vertical,
    /// Four-screen nametables supplied by the cartridge.
    FourScreen,
    /// Single-screen, all nametables map to the first 1 KiB.
    SingleScreen0,
    /// Single-screen, all nametables map to the second 1 KiB.
    SingleScreen1,
}

/// A parsed cartridge image: ROM data plus the mapping facts from the header.
#[derive(Clone, Debug)]
pub struct Rom {
    /// Optional power-on data for CPU addresses `$7000-$71FF`.
    pub trainer: Option<Box<[u8; TRAINER]>>,
    /// PRG ROM bytes, normally a multiple of 16 KiB.
    pub prg: Vec<u8>,
    /// CHR ROM bytes, a multiple of 8 KiB; empty when CHR RAM is used.
    pub chr: Vec<u8>,
    /// Mapper number (12 bits across iNES / NES 2.0).
    pub mapper: u16,
    /// NES 2.0 submapper, zero for plain iNES.
    pub submapper: u8,
    /// Header mirroring request; mappers may override it at runtime.
    pub mirroring: Mirroring,
    /// Battery-backed PRG RAM present.
    pub battery: bool,
    /// Declared PRG RAM size in bytes; the board decides how much to map.
    pub prg_ram: usize,
    /// Battery-backed PRG RAM size a NES 2.0 header declares on top of
    /// `prg_ram`, in bytes; zero for plain iNES.
    pub prg_ram_save: usize,
    /// CHR RAM size in bytes when no CHR ROM is present.
    pub chr_ram: usize,
    /// Whether the header used the NES 2.0 signature.
    pub nes2: bool,
}

/// Reasons a cartridge image cannot be loaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RomError {
    /// The file is shorter than a 16-byte header.
    TooShort,
    /// The magic `NES\x1a` signature is absent.
    BadMagic,
    /// The declared PRG/CHR sizes exceed the bytes present.
    Truncated,
    /// Invalid PRG ROM or RAM size, or unsupported size encoding.
    BadPrgSize,
    /// Invalid CHR ROM or RAM size, or unsupported size encoding.
    BadChrSize,
    /// The mapper is not implemented by this machine.
    UnsupportedMapper(u16),
}

impl std::fmt::Display for RomError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort => write!(f, "file shorter than an iNES header"),
            Self::BadMagic => write!(f, "missing NES\\x1a signature"),
            Self::Truncated => write!(f, "declared ROM sizes exceed the file"),
            Self::BadPrgSize => write!(f, "invalid PRG size"),
            Self::BadChrSize => write!(f, "invalid CHR size"),
            Self::UnsupportedMapper(m) => write!(
                f,
                "mapper {m} is not supported; supported mapper IDs: {:?}",
                crate::board::SUPPORTED_MAPPERS
            ),
        }
    }
}

impl std::error::Error for RomError {}

const PRG_BANK: usize = 16 * 1024;
const CHR_BANK: usize = 8 * 1024;
const TRAINER: usize = 512;

/// Largest RAM declaration representable by a four-bit NES 2.0 shift.
pub(crate) const MAX_RAM: usize = 64 << 15;

/// Parse an iNES or NES 2.0 image. Board support is checked when loading
/// the parsed image into [`crate::board::Cartridge`].
///
/// # Errors
/// Returns [`RomError`] when the signature is missing, the file is too short,
/// a size encoding is unsupported, the declared ROM sizes exceed the bytes
/// present, or the PRG size is invalid.
pub fn parse(bytes: &[u8]) -> Result<Rom, RomError> {
    let header = bytes.get(..16).ok_or(RomError::TooShort)?;
    if &header[..4] != b"NES\x1a" {
        return Err(RomError::BadMagic);
    }
    let nes2 = header[7] & 0x0c == 0x08;
    let mapper = mapper_number(header, nes2);
    let submapper = if nes2 { header[8] >> 4 } else { 0 };
    let (prg_size, chr_size) = rom_sizes(header, nes2)?;
    let mirroring = header_mirroring(header);
    let battery = header[6] & 0x02 != 0;
    let (prg_ram, prg_ram_save, chr_ram) = ram_sizes(header, nes2, chr_size);

    let trainer = if header[6] & 0x04 != 0 {
        Some(
            bytes[16..]
                .first_chunk::<TRAINER>()
                .ok_or(RomError::Truncated)?,
        )
    } else {
        None
    };
    let offset = 16 + trainer.map_or(0, |data| data.len());
    let prg_end = offset.checked_add(prg_size).ok_or(RomError::Truncated)?;
    let chr_end = prg_end.checked_add(chr_size).ok_or(RomError::Truncated)?;
    let prg = bytes.get(offset..prg_end).ok_or(RomError::Truncated)?;
    let chr = bytes.get(prg_end..chr_end).ok_or(RomError::Truncated)?;
    // The Sunsoft-4 iNES dump can carry a ninth 16 KiB game bank.
    // Keep its real length here so CHR starts after the extra bank.
    if !prg_size.is_power_of_two() && !(mapper == 68 && prg_size == 9 * PRG_BANK) {
        return Err(RomError::BadPrgSize);
    }
    Ok(Rom {
        trainer: trainer.copied().map(Box::new),
        prg: prg.to_vec(),
        chr: chr.to_vec(),
        mapper,
        submapper,
        mirroring,
        battery,
        prg_ram,
        prg_ram_save,
        chr_ram,
        nes2,
    })
}

fn mapper_number(header: &[u8], nes2: bool) -> u16 {
    let low = (header[6] >> 4) as u16;
    let high = (header[7] & 0xf0) as u16;
    let mut mapper = low | high;
    if nes2 {
        mapper |= ((header[8] & 0x0f) as u16) << 8;
    }
    mapper
}

/// PRG and CHR sizes in bytes. A high nibble of `$F` selects the
/// exponent/multiplier encoding, not a large linear bank count.
/// Support the 8 KiB NROM form (2^13 bytes, multiplier one).
fn rom_sizes(header: &[u8], nes2: bool) -> Result<(usize, usize), RomError> {
    if nes2 {
        let prg_msb = (header[9] & 0x0f) as usize;
        let chr_msb = ((header[9] >> 4) & 0x0f) as usize;
        let prg = match prg_msb {
            15 if header[4] == 13 << 2 => 8192,
            15 => return Err(RomError::BadPrgSize),
            _ => (prg_msb << 8 | header[4] as usize) * PRG_BANK,
        };
        if chr_msb == 0x0f {
            return Err(RomError::BadChrSize);
        }
        let chr = (chr_msb << 8 | header[5] as usize) * CHR_BANK;
        Ok((prg, chr))
    } else {
        let prg = header[4] as usize * PRG_BANK;
        let chr = header[5] as usize * CHR_BANK;
        Ok((prg, chr))
    }
}

fn header_mirroring(header: &[u8]) -> Mirroring {
    if header[6] & 0x08 != 0 {
        Mirroring::FourScreen
    } else if header[6] & 0x01 != 0 {
        Mirroring::Vertical
    } else {
        Mirroring::Horizontal
    }
}

fn ram_sizes(header: &[u8], nes2: bool, chr_size: usize) -> (usize, usize, usize) {
    let (prg_ram, prg_ram_save) = if nes2 {
        let shift = header[10] & 0x0f;
        let save_shift = header[10] >> 4;
        (
            if shift == 0 { 0 } else { 64 << shift },
            if save_shift == 0 { 0 } else { 64 << save_shift },
        )
    } else {
        (header[8].max(1) as usize * 8 * 1024, 0)
    };
    let chr_ram = if chr_size == 0 {
        if nes2 {
            let shift = header[11] & 0x0f;
            if shift == 0 { 0 } else { 64 << shift }
        } else {
            8 * 1024
        }
    } else {
        0
    };
    (prg_ram, prg_ram_save, chr_ram)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(prg_banks: u8, chr_banks: u8, flags6: u8, flags7: u8) -> Vec<u8> {
        let mut h = vec![0u8; 16];
        h[..4].copy_from_slice(b"NES\x1a");
        h[4] = prg_banks;
        h[5] = chr_banks;
        h[6] = flags6;
        h[7] = flags7;
        h
    }

    fn image(prg_banks: u8, chr_banks: u8, flags6: u8) -> Vec<u8> {
        let mut v = header(prg_banks, chr_banks, flags6, 0);
        v.resize(
            16 + prg_banks as usize * PRG_BANK + chr_banks as usize * CHR_BANK,
            0,
        );
        v
    }

    #[test]
    fn parses_nrom_with_vertical_mirroring() {
        let rom = parse(&image(2, 1, 0x01)).unwrap();
        assert_eq!(rom.mapper, 0);
        assert_eq!(rom.prg.len(), 32 * 1024);
        assert_eq!(rom.chr.len(), 8 * 1024);
        assert_eq!(rom.mirroring, Mirroring::Vertical);
        assert_eq!(rom.chr_ram, 0);
        assert!(!rom.nes2);
    }

    #[test]
    fn chr_rom_absent_means_chr_ram() {
        let rom = parse(&image(1, 0, 0)).unwrap();
        assert!(rom.chr.is_empty());
        assert_eq!(rom.chr_ram, 8 * 1024);
        assert_eq!(rom.mirroring, Mirroring::Horizontal);
    }

    #[test]
    fn trainer_precedes_prg_rom() {
        let mut v = image(1, 1, 0x04);
        v.splice(16..16, std::iter::repeat_n(0xab, TRAINER));
        v[16 + TRAINER] = 0x42;
        let rom = parse(&v).unwrap();
        assert_eq!(rom.trainer.as_deref(), Some(&[0xab; TRAINER]));
        assert_eq!(rom.prg[0], 0x42);
    }

    #[test]
    fn rejects_bad_magic_and_short_files() {
        assert_eq!(parse(&[0; 16]).unwrap_err(), RomError::BadMagic);
        assert_eq!(parse(&[0; 4]).unwrap_err(), RomError::TooShort);
    }

    #[test]
    fn rejects_truncated_rom() {
        let mut v = image(2, 1, 0);
        v.truncate(20);
        assert_eq!(parse(&v).unwrap_err(), RomError::Truncated);
    }

    #[test]
    fn nes2_sizes_and_mapper() {
        let mut h = header(1, 1, 0x00, 0x08);
        h[8] = 0x20; // submapper 2, mapper bits 8-11 = 0
        h[9] = 0x10; // PRG msb 0, CHR msb 1
        h[10] = 0x07; // 8 KiB PRG RAM
        h[11] = 0x07; // 8 KiB CHR RAM
        let mut v = h;
        v.resize(16 + PRG_BANK + (1 << 8 | 1) * CHR_BANK, 0);
        let rom = parse(&v).unwrap();
        assert!(rom.nes2);
        assert_eq!(rom.submapper, 2);
        assert_eq!(rom.chr.len(), (256 + 1) * CHR_BANK);
        assert_eq!(rom.prg_ram, 8 * 1024);
    }

    #[test]
    fn four_screen_flag() {
        let rom = parse(&image(1, 1, 0x08)).unwrap();
        assert_eq!(rom.mirroring, Mirroring::FourScreen);
    }

    #[test]
    fn rejects_unsupported_exponent_sizes_instead_of_treating_them_as_bank_counts() {
        for (msb, err) in [(0x0f, RomError::BadPrgSize), (0xf0, RomError::BadChrSize)] {
            let mut v = header(1, 1, 0, 8);
            v[9] = msb;
            assert_eq!(parse(&v).unwrap_err(), err);
        }
    }

    #[test]
    fn every_declared_region_must_fit_including_the_trainer() {
        let mut v = image(1, 1, 4);
        v.resize(v.len() + TRAINER, 0);
        for end in [
            16,
            16 + TRAINER - 1,
            16 + TRAINER + PRG_BANK - 1,
            v.len() - 1,
        ] {
            assert_eq!(parse(&v[..end]).unwrap_err(), RomError::Truncated);
        }
        for banks in [0, 3] {
            assert_eq!(
                parse(&image(banks, 0, 0)).unwrap_err(),
                RomError::BadPrgSize
            );
        }
    }
}
