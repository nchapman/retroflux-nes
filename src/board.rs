//! Cartridge mapping for the CPU and PPU buses.
//!
//! Four boards are supported. NROM (mapper 0) is fixed: PRG ROM at `$8000-$FFFF`
//! (16 KiB images mirror), optional PRG RAM at `$6000-$7FFF`, and CHR ROM or
//! CHR RAM at PPU `$0000-$1FFF`. Three latch boards take the last byte written
//! through them as a bank latch (reset keeps it; only a power cycle clears it):
//! UxROM (mapper 2) switches 16 KiB at `$8000-$BFFF` from writes to
//! `$8000-$FFFF` and fixes the last bank at `$C000-$FFFF`; CNROM (mapper 3)
//! switches the 8 KiB CHR bank from the same range and maps its PRG like NROM;
//! AxROM (mapper 7) switches 32 KiB at `$8000-$FFFF` and the single-screen
//! nametable (latch bit 4) from any write to `$4020-$FFFF`. UxROM and CNROM
//! always carry 8 KiB of PRG RAM, AxROM 8 KiB of CHR RAM; NES 2.0 submapper 2
//! on UxROM and CNROM makes the latch the written value ANDed with the ROM byte
//! it lands on.

use crate::rom::{Mirroring, Rom};

/// A loaded cartridge with its runtime mapper state.
#[derive(Clone, Debug)]
pub struct Cartridge {
    prg: Vec<u8>,
    chr: Vec<u8>,
    prg_ram: Vec<u8>,
    chr_ram: Vec<u8>,
    mapper: u16,
    /// Mirroring fixed by the header; AxROM replaces it with its latched single screen.
    header_mirroring: Mirroring,
    /// Bank latch written through UxROM, CNROM and AxROM.
    latch: usize,
    /// ROM and the CPU drive the bus together, so a latch write is the written
    /// value ANDed with the ROM byte it lands on (UxROM and CNROM, submapper 2).
    bus_conflicts: bool,
}

impl Cartridge {
    /// Build the mapper state for a parsed ROM, rejecting unsupported boards.
    ///
    /// # Errors
    /// Returns [`crate::rom::RomError::UnsupportedMapper`] for any mapper other
    /// than NROM (0), UxROM (2), CNROM (3) and AxROM (7),
    /// [`crate::rom::RomError::BadPrgSize`] for a `Rom` built by hand with
    /// empty or non-power-of-two PRG, and [`crate::rom::RomError::BadChrSize`]
    /// for CHR ROM that is not a multiple of 8 KiB.
    pub fn new(rom: &Rom) -> Result<Self, crate::rom::RomError> {
        if !matches!(rom.mapper, 0 | 2 | 3 | 7) {
            return Err(crate::rom::RomError::UnsupportedMapper(rom.mapper));
        }
        if rom.prg.len() < 0x4000 || !rom.prg.len().is_power_of_two() {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        if !rom.chr.is_empty() && !rom.chr.len().is_multiple_of(0x2000) {
            return Err(crate::rom::RomError::BadChrSize);
        }
        // UxROM and CNROM always carry 8 KiB of work RAM; NROM only when the
        // header says so, and AxROM has none.
        let prg_ram = match rom.mapper {
            2 | 3 => 8 * 1024,
            7 => 0,
            _ => rom.prg_ram,
        };
        let chr_ram = if rom.chr.is_empty() {
            // The reference fills CHR RAM like system RAM, with `$FF`.
            vec![0xff; rom.chr_ram.max(8 * 1024)]
        } else {
            Vec::new()
        };
        Ok(Self {
            prg: rom.prg.clone(),
            chr: rom.chr.clone(),
            prg_ram: vec![0u8; prg_ram],
            chr_ram,
            mapper: rom.mapper,
            header_mirroring: rom.mirroring,
            latch: 0,
            bus_conflicts: matches!(rom.mapper, 2 | 3) && rom.nes2 && rom.submapper == 2,
        })
    }

    /// Reset the mapper state. No latch board has any: the reference only
    /// re-latches the bank select on a power cycle, so it persists across reset.
    pub fn reset(&mut self) {}

    /// Whether a CPU write to `addr` changes the mapping. The reference's board
    /// sync flushes the current scanline before applying it, so the tiles
    /// already reached keep the old mapping.
    pub fn write_catches_up(&self, addr: u16) -> bool {
        match self.mapper {
            2 | 3 => addr >= 0x8000,
            7 => addr >= 0x4020,
            _ => false,
        }
    }

    /// Whether a CPU read of `addr` reaches cartridge memory (unmapped reads are open bus).
    pub fn cpu_mapped(&self, addr: u16) -> bool {
        addr >= 0x8000 || (0x6000..0x8000).contains(&addr) && !self.prg_ram.is_empty()
    }

    /// The mapper number this cartridge implements.
    pub fn mapper(&self) -> u16 {
        self.mapper
    }

    /// Current nametable mirroring (mappers may change it at runtime).
    pub fn mirroring(&self) -> Mirroring {
        match self.mapper {
            7 if self.latch & 0x10 != 0 => Mirroring::SingleScreen1,
            7 => Mirroring::SingleScreen0,
            _ => self.header_mirroring,
        }
    }

    /// Whether the cartridge supplies battery-backed PRG RAM.
    pub fn has_prg_ram(&self) -> bool {
        !self.prg_ram.is_empty()
    }

    /// Read a byte from the PRG RAM window, if present.
    pub fn prg_ram_read(&self, addr: u16) -> u8 {
        let index = (addr as usize) & 0x1fff;
        self.prg_ram.get(index).copied().unwrap_or(0)
    }

    /// Write a byte to the PRG RAM window, if present.
    pub fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let index = (addr as usize) & 0x1fff;
        if let Some(slot) = self.prg_ram.get_mut(index) {
            *slot = value;
        }
    }

    /// Read from the CPU bus at `$6000-$FFFF`. Bank numbers wrap to the image
    /// size, so 16 KiB NROM and CNROM images mirror and AxROM banks mask to the
    /// latch bits that exist.
    pub fn cpu_read(&self, addr: u16) -> u8 {
        if addr < 0x8000 {
            return self.prg_ram_read(addr);
        }
        let half = (addr & 0x3fff) as usize;
        let index = match self.mapper {
            2 if addr < 0xc000 => self.latch * 0x4000 + half,
            2 => self.prg.len() - 0x4000 + half,
            7 => (self.latch & 0x0f) * 0x8000 + (addr & 0x7fff) as usize,
            _ => (addr & 0x7fff) as usize,
        } & (self.prg.len() - 1);
        self.prg.get(index).copied().unwrap_or(0)
    }

    /// Write to the CPU bus at `$6000-$FFFF`: PRG RAM accepts writes where
    /// present, and the latch boards take writes in their range as the bank latch.
    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        if (0x6000..0x8000).contains(&addr) {
            self.prg_ram_write(addr, value);
        }
        if self.write_catches_up(addr) {
            self.latch = if self.bus_conflicts {
                (value & self.cpu_read(addr)) as usize
            } else {
                value as usize
            };
        }
    }

    /// Read from the PPU bus at `$0000-$1FFF` (pattern tables): the CHR ROM
    /// bank CNROM selected, otherwise the first bank or CHR RAM. Bank numbers
    /// mask to the image like the reference's.
    pub fn ppu_read(&self, addr: u16) -> u8 {
        let bank = self.chr_bank();
        if self.chr.is_empty() {
            self.chr_ram[chr_index(bank, addr, self.chr_ram.len())]
        } else {
            self.chr[chr_index(bank, addr, self.chr.len())]
        }
    }

    /// Write to the PPU bus at `$0000-$1FFF` (only CHR RAM accepts writes).
    pub fn ppu_write(&mut self, addr: u16, value: u8) {
        if self.chr.is_empty() {
            let index = chr_index(self.chr_bank(), addr, self.chr_ram.len());
            if let Some(slot) = self.chr_ram.get_mut(index) {
                *slot = value;
            }
        }
    }

    /// The 8 KiB CHR bank CNROM selected; every other board shows the first.
    fn chr_bank(&self) -> usize {
        if self.mapper == 3 { self.latch } else { 0 }
    }

    /// Map a PPU nametable address (`$2000-$3EFF`) to a 2 KiB VRAM offset.
    pub fn nametable_offset(&self, addr: u16, vram: usize) -> usize {
        let index = (addr as usize) & 0x0fff;
        let table = index / 0x400;
        let within = index & 0x3ff;
        let bank = match self.mirroring() {
            Mirroring::Horizontal => match table {
                0 | 1 => 0,
                _ => 1,
            },
            Mirroring::Vertical => match table {
                0 | 2 => 0,
                _ => 1,
            },
            Mirroring::SingleScreen0 => 0,
            Mirroring::SingleScreen1 => 1,
            Mirroring::FourScreen => table & 3,
        };
        let bank = bank % vram.max(1);
        bank * 0x400 + within
    }
}

/// Offset of PPU `addr` within a CHR image of `len` bytes showing 8 KiB `bank`;
/// the bank masks to the image like the reference.
fn chr_index(bank: usize, addr: u16, len: usize) -> usize {
    ((bank & ((len >> 13) - 1)) << 13) | (addr as usize & 0x1fff)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::parse;

    fn nrom(prg_banks: u8, chr_banks: u8, flags6: u8) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks;
        v[5] = chr_banks;
        v[6] = flags6;
        let total = 16 + prg_banks as usize * 16 * 1024 + chr_banks as usize * 8 * 1024;
        v.resize(total, 0);
        // Mark the first and last PRG bytes to observe mapping.
        v[16] = 0xaa;
        let last = 16 + prg_banks as usize * 16 * 1024 - 1;
        v[last] = 0xbb;
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    #[test]
    fn prg_32k_maps_directly() {
        let cart = nrom(2, 1, 0);
        assert_eq!(cart.cpu_read(0x8000), 0xaa);
        assert_eq!(cart.cpu_read(0xffff), 0xbb);
    }

    #[test]
    fn prg_16k_mirrors() {
        let cart = nrom(1, 1, 0);
        assert_eq!(cart.cpu_read(0x8000), 0xaa);
        assert_eq!(cart.cpu_read(0xc000), 0xaa);
        assert_eq!(cart.cpu_read(0xbfff), 0xbb);
        assert_eq!(cart.cpu_read(0xffff), 0xbb);
    }

    #[test]
    fn horizontal_mirroring_pairs_tables() {
        let cart = nrom(1, 1, 0x00);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x000);
        assert_eq!(cart.nametable_offset(0x2400, 2), 0x000);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x400);
        assert_eq!(cart.nametable_offset(0x2c00, 2), 0x400);
    }

    #[test]
    fn vertical_mirroring_pairs_tables() {
        let cart = nrom(1, 1, 0x01);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x000);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x000);
        assert_eq!(cart.nametable_offset(0x2400, 2), 0x400);
        assert_eq!(cart.nametable_offset(0x2c00, 2), 0x400);
    }

    #[test]
    fn chr_ram_accepts_writes() {
        let mut cart = nrom(1, 0, 0);
        cart.ppu_write(0x0000, 0x5a);
        assert_eq!(cart.ppu_read(0x0000), 0x5a);
    }

    #[test]
    fn hand_built_rom_without_prg_rejected() {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v.resize(16 + 16 * 1024, 0);
        let mut rom = parse(&v).unwrap();
        rom.prg.clear();
        assert!(matches!(
            Cartridge::new(&rom),
            Err(crate::rom::RomError::BadPrgSize)
        ));
        rom.prg = vec![0; 3 * 16 * 1024];
        assert!(matches!(
            Cartridge::new(&rom),
            Err(crate::rom::RomError::BadPrgSize)
        ));
        rom.prg = vec![0; 1024];
        assert!(matches!(
            Cartridge::new(&rom),
            Err(crate::rom::RomError::BadPrgSize)
        ));
    }

    #[test]
    fn hand_built_rom_with_odd_chr_rejected() {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v.resize(16 + 16 * 1024, 0);
        let mut rom = parse(&v).unwrap();
        rom.chr = vec![0; 4 * 1024];
        assert!(matches!(
            Cartridge::new(&rom),
            Err(crate::rom::RomError::BadChrSize)
        ));
        rom.chr = vec![0; 8 * 1024];
        assert!(Cartridge::new(&rom).is_ok(), "whole 8 KiB banks are fine");
    }

    #[test]
    fn writes_outside_prg_ram_window_are_dropped() {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v[9] = 1; // 1 KiB PRG RAM
        v.resize(16 + 16 * 1024, 0);
        let mut cart = Cartridge::new(&parse(&v).unwrap()).unwrap();
        cart.cpu_write(0x5000, 0x5a);
        cart.cpu_write(0x6000, 0x33);
        assert_eq!(cart.cpu_read(0x6000), 0x33);
        assert_eq!(
            cart.prg_ram_read(0x7000),
            0,
            "$5000 must not alias into PRG RAM"
        );
    }

    #[test]
    fn unsupported_mapper_rejected() {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v[6] = 0x10; // mapper 1
        v.resize(16 + 16 * 1024, 0);
        let rom = parse(&v).unwrap();
        assert!(Cartridge::new(&rom).is_err());
    }

    /// Latch-board image whose 16 KiB PRG bank `b` reads back as `b * 0x11`
    /// and 8 KiB CHR bank `b` as `b * 0x22`; no CHR banks means CHR RAM.
    /// `submapper` set means an NES 2.0 header (submapper 2: bus conflicts).
    fn board(mapper: u8, prg_banks: u8, chr_banks: u8, submapper: Option<u8>) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks;
        v[5] = chr_banks;
        v[6] = mapper << 4;
        if let Some(sub) = submapper {
            v[7] = 0x08; // NES 2.0
            v[8] = sub << 4;
        }
        let prg = prg_banks as usize * 0x4000;
        v.resize(16 + prg + chr_banks as usize * 0x2000, 0);
        for b in 0..prg_banks as usize {
            v[16 + b * 0x4000..16 + (b + 1) * 0x4000].fill(b as u8 * 0x11);
        }
        for b in 0..chr_banks as usize {
            let base = 16 + prg + b * 0x2000;
            v[base..base + 0x2000].fill(b as u8 * 0x22);
        }
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    /// UxROM image with CHR RAM whose bank `b` reads back as `b * 0x11`.
    fn uxrom(prg_banks: u8, submapper: Option<u8>) -> Cartridge {
        board(2, prg_banks, 0, submapper)
    }

    #[test]
    fn uxrom_switches_lower_bank_and_fixes_the_last() {
        let mut cart = uxrom(8, None);
        assert_eq!(cart.cpu_read(0x8000), 0x00, "bank 0 at power-on");
        assert_eq!(cart.cpu_read(0xc000), 0x77, "last bank is fixed");
        cart.cpu_write(0x8000, 5);
        assert_eq!(cart.cpu_read(0x8000), 0x55);
        assert_eq!(cart.cpu_read(0xbfff), 0x55);
        assert_eq!(cart.cpu_read(0xc000), 0x77);
        // Bank numbers wrap to the image size.
        cart.cpu_write(0xffff, 0x0b);
        assert_eq!(cart.cpu_read(0x8000), 0x33);
    }

    #[test]
    fn uxrom_submapper_2_ands_bank_writes_with_rom() {
        let mut cart = uxrom(8, Some(2));
        // Bank 0 reads `$00` at `$8000`, so a write there selects nothing...
        cart.cpu_write(0x8000, 5);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        // ...while the fixed bank reads `$77` at `$C000`: `5 & $77` is bank 5.
        cart.cpu_write(0xc000, 5);
        assert_eq!(cart.cpu_read(0x8000), 0x55);
        // Writing through bank 5 (`$55`): `3 & $55` selects bank 1, not 3.
        cart.cpu_write(0x8000, 3);
        assert_eq!(cart.cpu_read(0x8000), 0x11);
    }

    #[test]
    fn uxrom_always_carries_work_ram_and_chr_ram() {
        let mut cart = uxrom(2, Some(2));
        assert!(cart.cpu_mapped(0x6000));
        assert!(!cart.cpu_mapped(0x5000));
        assert_eq!(cart.cpu_read(0x6000), 0, "work RAM starts clear");
        cart.cpu_write(0x6000, 0x33);
        cart.cpu_write(0x5000, 0x5a);
        assert_eq!(cart.cpu_read(0x6000), 0x33);
        assert_eq!(
            cart.ppu_read(0x1fff),
            0xff,
            "CHR RAM starts like the reference's"
        );
        cart.ppu_write(0x1fff, 0x5a);
        assert_eq!(cart.ppu_read(0x1fff), 0x5a);
    }

    #[test]
    fn uxrom_bank_select_survives_reset() {
        let mut cart = uxrom(8, None);
        cart.cpu_write(0x8000, 5);
        cart.reset();
        assert_eq!(cart.cpu_read(0x8000), 0x55);
    }

    #[test]
    fn bank_write_range_flushes_the_scanline() {
        let cart = uxrom(8, Some(2));
        assert!(!cart.write_catches_up(0x7fff), "work RAM writes do not");
        assert!(cart.write_catches_up(0x8000));
        assert!(cart.write_catches_up(0xffff));
        assert!(board(3, 2, 4, None).write_catches_up(0x8000), "CNROM syncs");
        assert!(!board(3, 2, 4, None).write_catches_up(0x7fff));
        assert!(!nrom(1, 1, 0).write_catches_up(0xffff), "NROM has no sync");
    }

    #[test]
    fn cnrom_switches_the_chr_bank_and_masks_to_the_image() {
        let mut cart = board(3, 2, 4, None);
        assert_eq!(cart.ppu_read(0x0000), 0x00, "bank 0 at power-on");
        cart.cpu_write(0x8000, 3);
        assert_eq!(cart.ppu_read(0x1fff), 0x66);
        cart.cpu_write(0xffff, 5);
        assert_eq!(cart.ppu_read(0x0000), 0x22, "bank 5 wraps to bank 1");
        // PRG stays fixed, and the latch survives a reset.
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xc000), 0x11);
        cart.reset();
        assert_eq!(cart.ppu_read(0x1000), 0x22);
    }

    #[test]
    fn cnrom_bank_mask_is_a_bitmask_like_the_reference() {
        // Three banks mask with `$2`, so odd latches show bank 0 rather than
        // wrapping by modulo: the reference's `CHRmask8` behaviour.
        let mut cart = board(3, 2, 3, None);
        cart.cpu_write(0x8000, 1);
        assert_eq!(cart.ppu_read(0x0000), 0x00);
        cart.cpu_write(0x8000, 2);
        assert_eq!(cart.ppu_read(0x0000), 0x44);
        cart.cpu_write(0x8000, 3);
        assert_eq!(cart.ppu_read(0x0000), 0x44);
    }

    #[test]
    fn cnrom_16k_prg_mirrors_and_work_ram_is_always_present() {
        let mut cart = board(3, 1, 2, None);
        assert_eq!(cart.cpu_read(0x8000), cart.cpu_read(0xc000));
        assert!(cart.cpu_mapped(0x6000));
        cart.cpu_write(0x7000, 0x33);
        assert_eq!(cart.cpu_read(0x6000), 0x00, "no aliasing within the window");
        assert_eq!(cart.cpu_read(0x7000), 0x33);
        // CHR ROM is not writable.
        cart.ppu_write(0x0000, 0x5a);
        assert_eq!(cart.ppu_read(0x0000), 0x00);
    }

    #[test]
    fn cnrom_submapper_2_ands_writes_with_rom() {
        let mut cart = board(3, 2, 4, Some(2));
        // Bank 1 (`$11`) is fixed at `$C000`: `3 & $11` selects CHR bank 1.
        cart.cpu_write(0xc000, 3);
        assert_eq!(cart.ppu_read(0x0000), 0x22);
        cart.cpu_write(0xc000, 6);
        assert_eq!(cart.ppu_read(0x0000), 0x00, "`6 & $11` selects nothing");
    }

    #[test]
    fn axrom_switches_prg_bank_and_single_screen_nametable() {
        let mut cart = board(7, 8, 0, Some(2));
        assert_eq!(cart.cpu_read(0x8000), 0x00, "bank 0 at power-on");
        assert_eq!(cart.cpu_read(0xc000), 0x11);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x000, "single screen 0");
        // Each 32 KiB bank is two 16 KiB halves: bank 2 reads `$44` then `$55`.
        cart.cpu_write(0x8000, 2);
        assert_eq!(cart.cpu_read(0x8000), 0x44);
        assert_eq!(cart.cpu_read(0xffff), 0x55);
        // Latch bit 4 picks the other nametable for every address.
        cart.cpu_write(0x8000, 0x12);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x400);
        assert_eq!(cart.nametable_offset(0x2c00, 2), 0x400, "single screen 1");
        // Banks wrap to the image: `$0B` is bank 3 of four.
        cart.cpu_write(0x8000, 0x0b);
        assert_eq!(cart.cpu_read(0x8000), 0x66);
        assert_eq!(cart.cpu_read(0xc000), 0x77);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x000, "bit 4 clear again");
        cart.reset();
        assert_eq!(cart.cpu_read(0x8000), 0x66);
    }

    #[test]
    fn axrom_latches_from_4020_without_work_ram() {
        let mut cart = board(7, 8, 0, None);
        assert!(!cart.cpu_mapped(0x6000), "no work RAM on AxROM");
        assert!(cart.write_catches_up(0x4020));
        assert!(!cart.write_catches_up(0x401f));
        assert!(
            cart.write_catches_up(0x6000),
            "work RAM addresses latch too"
        );
        cart.cpu_write(0x401f, 1);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        cart.cpu_write(0x4020, 1);
        assert_eq!(cart.cpu_read(0x8000), 0x22);
        cart.cpu_write(0x6000, 3);
        assert_eq!(cart.cpu_read(0x8000), 0x66);
    }

    #[test]
    fn axrom_keeps_chr_ram_on_bank_0() {
        let mut cart = board(7, 8, 0, None);
        assert_eq!(
            cart.ppu_read(0x1fff),
            0xff,
            "CHR RAM starts like the reference's"
        );
        cart.cpu_write(0x8000, 1);
        cart.ppu_write(0x1fff, 0x5a);
        assert_eq!(cart.ppu_read(0x1fff), 0x5a, "the latch never moves CHR");
    }
}
