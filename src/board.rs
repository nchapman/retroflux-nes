//! Cartridge mapping for the CPU and PPU buses.
//!
//! Two boards are supported. NROM (mapper 0) is fixed: PRG ROM at `$8000-$FFFF`
//! (16 KiB images mirror), optional PRG RAM at `$6000-$7FFF`. UxROM (mapper 2)
//! switches 16 KiB at `$8000-$BFFF` from writes to `$8000-$FFFF`, fixes the
//! last bank at `$C000-$FFFF`, and always carries 8 KiB of PRG RAM. Both use
//! CHR ROM or CHR RAM at PPU `$0000-$1FFF`.

use crate::rom::{Mirroring, Rom};

/// A loaded cartridge with its runtime mapper state.
#[derive(Clone, Debug)]
pub struct Cartridge {
    prg: Vec<u8>,
    chr: Vec<u8>,
    prg_ram: Vec<u8>,
    chr_ram: Vec<u8>,
    mapper: u16,
    mirroring: Mirroring,
    /// Bank select mask: the number of 16 KiB PRG banks less one.
    prg_mask: usize,
    /// Switchable 16 KiB bank mapped at `$8000-$BFFF` (UxROM).
    bank: usize,
    /// UxROM submapper 2: ROM and the CPU drive the bus together, so a bank
    /// write is the written value ANDed with the ROM byte it lands on.
    bus_conflicts: bool,
}

impl Cartridge {
    /// Build the mapper state for a parsed ROM, rejecting unsupported boards.
    ///
    /// # Errors
    /// Returns [`crate::rom::RomError::UnsupportedMapper`] for any mapper other
    /// than NROM (0) and UxROM (2), and [`crate::rom::RomError::BadPrgSize`] for
    /// a `Rom` built by hand with empty or non-power-of-two PRG.
    pub fn new(rom: &Rom) -> Result<Self, crate::rom::RomError> {
        if rom.mapper != 0 && rom.mapper != 2 {
            return Err(crate::rom::RomError::UnsupportedMapper(rom.mapper));
        }
        if rom.prg.len() < 0x4000 || !rom.prg.len().is_power_of_two() {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        let prg_mask = rom.prg.len() / 0x4000 - 1;
        // UxROM always carries 8 KiB of work RAM; NROM only when the header says so.
        let prg_ram = if rom.mapper == 2 {
            8 * 1024
        } else {
            rom.prg_ram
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
            mirroring: rom.mirroring,
            prg_mask,
            bank: 0,
            bus_conflicts: rom.mapper == 2 && rom.nes2 && rom.submapper == 2,
        })
    }

    /// Reset the mapper state. Neither board has any: the reference only
    /// re-latches the bank select on a power cycle, so it persists across reset.
    pub fn reset(&mut self) {}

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
        self.mirroring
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

    /// Read from the CPU bus at `$6000-$FFFF`.
    pub fn cpu_read(&self, addr: u16) -> u8 {
        if addr < 0x8000 {
            return self.prg_ram_read(addr);
        }
        // NROM keeps bank 1 (the only bank, mirrored, on 16 KiB images) fixed at
        // `$C000`; UxROM fixes its last bank there instead.
        let bank = if addr < 0xc000 {
            self.bank
        } else if self.mapper == 2 {
            self.prg_mask
        } else {
            1
        };
        let index = ((bank & self.prg_mask) * 0x4000) | (addr as usize & 0x3fff);
        self.prg.get(index).copied().unwrap_or(0)
    }

    /// Write to the CPU bus at `$6000-$FFFF`: PRG RAM accepts writes where
    /// present, and UxROM latches `$8000-$FFFF` writes into the bank select.
    pub fn cpu_write(&mut self, addr: u16, value: u8) {
        if addr < 0x8000 {
            if (0x6000..0x8000).contains(&addr) {
                self.prg_ram_write(addr, value);
            }
            return;
        }
        if self.mapper == 2 {
            self.bank = if self.bus_conflicts {
                (value & self.cpu_read(addr)) as usize
            } else {
                value as usize
            };
        }
    }

    /// Read from the PPU bus at `$0000-$1FFF` (pattern tables).
    pub fn ppu_read(&self, addr: u16) -> u8 {
        let index = addr as usize & 0x1fff;
        if self.chr.is_empty() {
            self.chr_ram.get(index).copied().unwrap_or(0)
        } else {
            self.chr.get(index).copied().unwrap_or(0)
        }
    }

    /// Write to the PPU bus at `$0000-$1FFF` (only CHR RAM accepts writes).
    pub fn ppu_write(&mut self, addr: u16, value: u8) {
        if self.chr.is_empty() {
            let index = addr as usize & 0x1fff;
            if let Some(slot) = self.chr_ram.get_mut(index) {
                *slot = value;
            }
        }
    }

    /// Map a PPU nametable address (`$2000-$3EFF`) to a 2 KiB VRAM offset.
    pub fn nametable_offset(&self, addr: u16, vram: usize) -> usize {
        let index = (addr as usize) & 0x0fff;
        let table = index / 0x400;
        let within = index & 0x3ff;
        let bank = match self.mirroring {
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

    /// UxROM image with CHR RAM whose bank `b` reads back as `b * 0x11`.
    /// `submapper` set means an NES 2.0 header (submapper 2: bus conflicts).
    fn uxrom(prg_banks: u8, submapper: Option<u8>) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks;
        v[6] = 0x20; // mapper 2
        if let Some(sub) = submapper {
            v[7] = 0x08; // NES 2.0
            v[8] = sub << 4;
        }
        v.resize(16 + prg_banks as usize * 16 * 1024, 0);
        for b in 0..prg_banks as usize {
            v[16 + b * 0x4000..16 + (b + 1) * 0x4000].fill(b as u8 * 0x11);
        }
        Cartridge::new(&parse(&v).unwrap()).unwrap()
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
}
