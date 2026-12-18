//! Cartridge mapping for the CPU and PPU buses.
//!
//! Five boards are supported. NROM (mapper 0) is fixed: PRG ROM at `$8000-$FFFF`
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
//!
//! MMC1 (mapper 1) shifts one bit per write to `$8000-$FFFF` into a register
//! chosen by the write's address (control, CHR bank 0, CHR bank 1, PRG bank);
//! the fifth bit commits it. A write with bit 7 set fixes the last bank at
//! `$C000` and clears the shift, and the two cycles after it ignore writes, so
//! the second write of a read-modify-write instruction does nothing. Control
//! picks the nametable arrangement, 8 KiB or 4 KiB CHR banks and the PRG
//! layout; the PRG bank register's bit 4 disables PRG RAM. Power-on (not reset)
//! sets control to `$0C`: single-screen nametable 0, 8 KiB CHR bank 0, the first
//! PRG bank at `$8000` and the last at `$C000`.

use crate::rom::{Mirroring, Rom};

/// MMC1 serial register state.
#[derive(Clone, Debug)]
struct Mmc1 {
    /// Control, CHR bank 0, CHR bank 1 and PRG bank registers.
    regs: [u8; 4],
    /// Bits shifted in so far, and how many of the five.
    buffer: u8,
    shift: u8,
    /// CPU cycle of the last reset write; the two cycles after it ignore writes.
    lreset: u64,
}

impl Mmc1 {
    /// Registers after power-on or a reset pulse, like the reference's.
    const fn power() -> Self {
        Self {
            regs: [0x0c, 0, 0, 0],
            buffer: 0,
            shift: 0,
            lreset: 0,
        }
    }

    /// Whether a write of `value` at CPU cycle `ts` changes the mapping: a
    /// reset write or the fifth bit of a register, outside the ignored window.
    fn syncs(&self, value: u8, ts: u64) -> bool {
        !self.ignored(ts) && (value & 0x80 != 0 || self.shift == 4)
    }

    /// Whether the reference drops writes at CPU cycle `ts`: the two cycles
    /// after a reset write.
    fn ignored(&self, ts: u64) -> bool {
        ts < self.lreset.wrapping_add(2)
    }

    /// Take one serial write to `$8000-$FFFF`.
    fn write(&mut self, addr: u16, value: u8, ts: u64) {
        if self.ignored(ts) {
            return;
        }
        if value & 0x80 != 0 {
            self.regs[0] |= 0x0c;
            self.buffer = 0;
            self.shift = 0;
            self.lreset = ts;
            return;
        }
        self.buffer |= (value & 1) << self.shift;
        self.shift += 1;
        if self.shift == 5 {
            self.regs[((addr >> 13) - 4) as usize] = self.buffer;
            self.buffer = 0;
            self.shift = 0;
        }
    }
}

/// A loaded cartridge with its runtime mapper state.
#[derive(Clone, Debug)]
pub struct Cartridge {
    prg: Vec<u8>,
    chr: Vec<u8>,
    prg_ram: Vec<u8>,
    chr_ram: Vec<u8>,
    mapper: u16,
    /// NES 2.0 submapper (zero for plain iNES).
    submapper: u8,
    /// Mirroring fixed by the header; AxROM and MMC1 replace it at runtime.
    header_mirroring: Mirroring,
    /// Bank latch written through UxROM, CNROM and AxROM.
    latch: usize,
    /// MMC1 registers; only read for mapper 1.
    mmc1: Mmc1,
    /// ROM and the CPU drive the bus together, so a latch write is the written
    /// value ANDed with the ROM byte it lands on (UxROM and CNROM, submapper 2).
    bus_conflicts: bool,
}

impl Cartridge {
    /// Build the mapper state for a parsed ROM, rejecting unsupported boards.
    ///
    /// # Errors
    /// Returns [`crate::rom::RomError::UnsupportedMapper`] for any mapper other
    /// than NROM (0), MMC1 (1), UxROM (2), CNROM (3) and AxROM (7),
    /// [`crate::rom::RomError::BadPrgSize`] for a `Rom` built by hand with
    /// empty or non-power-of-two PRG, and [`crate::rom::RomError::BadChrSize`]
    /// for CHR ROM that is not a multiple of 8 KiB.
    pub fn new(rom: &Rom) -> Result<Self, crate::rom::RomError> {
        if !matches!(rom.mapper, 0 | 1 | 2 | 3 | 7) {
            return Err(crate::rom::RomError::UnsupportedMapper(rom.mapper));
        }
        if rom.prg.len() < 0x4000 || !rom.prg.len().is_power_of_two() {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        if !rom.chr.is_empty() && !rom.chr.len().is_multiple_of(0x2000) {
            return Err(crate::rom::RomError::BadChrSize);
        }
        let prg_ram = match rom.mapper {
            // UxROM and CNROM always carry 8 KiB of work RAM; AxROM has none.
            2 | 3 => 8 * 1024,
            7 => 0,
            // MMC1 takes the header's word in NES 2.0 (8-32 KiB), 8 KiB otherwise.
            1 if rom.nes2 => match rom.prg_ram {
                0 => 0,
                n => n.clamp(8 * 1024, 32 * 1024),
            },
            1 => 8 * 1024,
            _ => rom.prg_ram,
        };
        let chr_ram = if rom.chr.is_empty() {
            // Like the reference: 8 KiB unless an NES 2.0 header says otherwise,
            // and 64 KiB when such a header declares no CHR RAM size at all. A
            // declared size below one bank still gets a whole bank.
            let size = match (rom.nes2, rom.chr_ram) {
                (true, 0) => 64 * 1024,
                (true, n) => n.max(8 * 1024),
                (false, _) => 8 * 1024,
            };
            // The reference fills CHR RAM like system RAM, with `$FF`.
            vec![0xff; size]
        } else {
            Vec::new()
        };
        Ok(Self {
            prg: rom.prg.clone(),
            chr: rom.chr.clone(),
            prg_ram: vec![0u8; prg_ram],
            chr_ram,
            mapper: rom.mapper,
            submapper: rom.submapper,
            header_mirroring: rom.mirroring,
            latch: 0,
            mmc1: Mmc1::power(),
            bus_conflicts: matches!(rom.mapper, 2 | 3) && rom.nes2 && rom.submapper == 2,
        })
    }

    /// Reset the mapper state. No board here has any: the reference only
    /// re-latches or re-registers on a power cycle, so it all persists across
    /// reset.
    pub fn reset(&mut self) {}

    /// Whether a CPU write of `value` at CPU cycle `ts` changes the mapping.
    /// The reference's board sync flushes the current scanline before applying
    /// it, so the tiles already reached keep the old mapping.
    pub fn write_catches_up(&self, addr: u16, value: u8, ts: u64) -> bool {
        match self.mapper {
            1 => addr >= 0x8000 && self.mmc1.syncs(value, ts),
            2 | 3 => addr >= 0x8000,
            7 => addr >= 0x4020,
            _ => false,
        }
    }

    /// Whether a CPU read of `addr` reaches cartridge memory (unmapped reads are open bus).
    pub fn cpu_mapped(&self, addr: u16) -> bool {
        if addr >= 0x8000 {
            return true;
        }
        (0x6000..0x8000).contains(&addr)
            && !self.prg_ram.is_empty()
            && (self.mapper != 1 || self.mmc1.regs[3] & 0x10 == 0)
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
            1 if self.submapper != 7 => match self.mmc1.regs[0] & 3 {
                0 => Mirroring::SingleScreen0,
                1 => Mirroring::SingleScreen1,
                2 => Mirroring::Vertical,
                _ => Mirroring::Horizontal,
            },
            _ => self.header_mirroring,
        }
    }

    /// Whether the cartridge supplies battery-backed PRG RAM.
    pub fn has_prg_ram(&self) -> bool {
        !self.prg_ram.is_empty()
    }

    /// The 8 KiB PRG RAM bank MMC1 maps at `$6000` (SOROM and SXROM bank it).
    fn wram_bank(&self) -> usize {
        match self.prg_ram.len() {
            n if n > 16 * 1024 => usize::from((self.mmc1.regs[1] >> 2) & 3),
            n if n > 8 * 1024 => usize::from((self.mmc1.regs[1] >> 3) & 1),
            _ => 0,
        }
    }

    /// Read a byte from the PRG RAM window, if present.
    pub fn prg_ram_read(&self, addr: u16) -> u8 {
        let index = self.wram_bank() * 0x2000 + (addr as usize & 0x1fff);
        self.prg_ram.get(index).copied().unwrap_or(0)
    }

    /// Write a byte to the PRG RAM window, if present.
    pub fn prg_ram_write(&mut self, addr: u16, value: u8) {
        let index = self.wram_bank() * 0x2000 + (addr as usize & 0x1fff);
        if let Some(slot) = self.prg_ram.get_mut(index) {
            *slot = value;
        }
    }

    /// The 16 KiB PRG bank MMC1 shows at `addr` (`$8000-$FFFF`): the control
    /// register's bits 2-3 pick the layout, with bit 4 of the CHR bank 0
    /// register (SUROM's 256 KiB select) offsetting it. Banks mask to the image.
    fn mmc1_prg_bank(&self, addr: u16) -> usize {
        let [ctrl, chr0, _, prg] = self.mmc1.regs;
        let offs = usize::from(chr0 & 0x10);
        let bank = match (ctrl & 0x0c, addr < 0xc000) {
            (0x0c, true) | (0x08, false) => usize::from(prg) + offs,
            (0x0c, false) => 0xf + offs,
            (0x08, true) => offs,
            (_, true) => usize::from(prg & !1) + offs,
            (_, false) => usize::from(prg & !1) + offs + 1,
        };
        bank & (self.prg.len() >> 14).wrapping_sub(1) & 0x1f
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
            1 => self.mmc1_prg_bank(addr) * 0x4000 + half,
            2 if addr < 0xc000 => self.latch * 0x4000 + half,
            2 => self.prg.len() - 0x4000 + half,
            7 => (self.latch & 0x0f) * 0x8000 + (addr & 0x7fff) as usize,
            _ => (addr & 0x7fff) as usize,
        } & (self.prg.len() - 1);
        self.prg.get(index).copied().unwrap_or(0)
    }

    /// Write to the CPU bus at `$6000-$FFFF`: PRG RAM accepts writes where
    /// present and enabled, MMC1 takes its serial register writes, and the
    /// latch boards take writes in their range as the bank latch.
    pub fn cpu_write(&mut self, addr: u16, value: u8, ts: u64) {
        if (0x6000..0x8000).contains(&addr) && self.cpu_mapped(addr) {
            self.prg_ram_write(addr, value);
        }
        match self.mapper {
            1 if addr >= 0x8000 => self.mmc1.write(addr, value, ts),
            2 | 3 if addr >= 0x8000 => self.latch = self.latched(addr, value),
            7 if addr >= 0x4020 => self.latch = self.latched(addr, value),
            _ => {}
        }
    }

    /// The latch a UxROM, CNROM or AxROM write leaves: the value, or with bus
    /// conflicts the value ANDed with the ROM byte underneath.
    fn latched(&self, addr: u16, value: u8) -> usize {
        if self.bus_conflicts {
            usize::from(value & self.cpu_read(addr))
        } else {
            usize::from(value)
        }
    }

    /// The CHR bank (and its size in bytes) the mapper shows at PPU `addr`:
    /// MMC1 picks 4 KiB banks from the two CHR registers or one 8 KiB bank,
    /// CNROM its latched 8 KiB bank, and every other board the first bank.
    fn chr_bank(&self, addr: u16) -> (usize, usize) {
        match self.mapper {
            1 if self.mmc1.regs[0] & 0x10 != 0 => {
                let bank = self.mmc1.regs[if addr & 0x1000 == 0 { 1 } else { 2 }];
                (usize::from(bank), 0x1000)
            }
            1 => (usize::from(self.mmc1.regs[1] >> 1), 0x2000),
            3 => (self.latch, 0x2000),
            _ => (0, 0x2000),
        }
    }

    /// Read from the PPU bus at `$0000-$1FFF` (pattern tables): the CHR ROM
    /// bank the mapper selected, otherwise the first bank or CHR RAM. Bank
    /// numbers mask to the image like the reference's.
    pub fn ppu_read(&self, addr: u16) -> u8 {
        let (bank, size) = self.chr_bank(addr);
        let image = if self.chr.is_empty() {
            &self.chr_ram
        } else {
            &self.chr
        };
        image[chr_offset(bank, size, addr, image.len())]
    }

    /// Write to the PPU bus at `$0000-$1FFF` (only CHR RAM accepts writes).
    pub fn ppu_write(&mut self, addr: u16, value: u8) {
        if self.chr.is_empty() {
            let (bank, size) = self.chr_bank(addr);
            let index = chr_offset(bank, size, addr, self.chr_ram.len());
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

/// Offset of PPU `addr` within a CHR image of `len` bytes showing bank
/// `bank` of `bank_size` bytes; the bank number masks to the image like the
/// reference's.
fn chr_offset(bank: usize, bank_size: usize, addr: u16, len: usize) -> usize {
    let mask = (len / bank_size).wrapping_sub(1);
    ((bank & mask) * bank_size) | (addr as usize & (bank_size - 1))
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
    fn chr_ram_is_at_least_one_bank() {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v[6] = 0;
        v[7] = 0x08;
        v[11] = 6; // 4 KiB of CHR RAM
        v.resize(16 + 16 * 1024, 0);
        let cart = Cartridge::new(&parse(&v).unwrap()).unwrap();
        assert_eq!(cart.ppu_read(0x1fff), 0xff);
        assert_eq!(cart.ppu_read(0x0000), 0xff);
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
        cart.cpu_write(0x5000, 0x5a, 100);
        cart.cpu_write(0x6000, 0x33, 100);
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
        v[6] = 0x90; // mapper 9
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
        cart.cpu_write(0x8000, 5, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x55);
        assert_eq!(cart.cpu_read(0xbfff), 0x55);
        assert_eq!(cart.cpu_read(0xc000), 0x77);
        // Bank numbers wrap to the image size.
        cart.cpu_write(0xffff, 0x0b, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x33);
    }

    #[test]
    fn uxrom_submapper_2_ands_bank_writes_with_rom() {
        let mut cart = uxrom(8, Some(2));
        // Bank 0 reads `$00` at `$8000`, so a write there selects nothing...
        cart.cpu_write(0x8000, 5, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        // ...while the fixed bank reads `$77` at `$C000`: `5 & $77` is bank 5.
        cart.cpu_write(0xc000, 5, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x55);
        // Writing through bank 5 (`$55`): `3 & $55` selects bank 1, not 3.
        cart.cpu_write(0x8000, 3, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x11);
    }

    #[test]
    fn uxrom_always_carries_work_ram_and_chr_ram() {
        let mut cart = uxrom(2, Some(2));
        assert!(cart.cpu_mapped(0x6000));
        assert!(!cart.cpu_mapped(0x5000));
        assert_eq!(cart.cpu_read(0x6000), 0, "work RAM starts clear");
        cart.cpu_write(0x6000, 0x33, 100);
        cart.cpu_write(0x5000, 0x5a, 100);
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
        cart.cpu_write(0x8000, 5, 100);
        cart.reset();
        assert_eq!(cart.cpu_read(0x8000), 0x55);
    }

    #[test]
    fn bank_write_range_flushes_the_scanline() {
        let cart = uxrom(8, Some(2));
        assert!(
            !cart.write_catches_up(0x7fff, 0, 0),
            "work RAM writes do not"
        );
        assert!(cart.write_catches_up(0x8000, 0, 0));
        assert!(cart.write_catches_up(0xffff, 0, 0));
        assert!(
            board(3, 2, 4, None).write_catches_up(0x8000, 0, 0),
            "CNROM syncs"
        );
        assert!(!board(3, 2, 4, None).write_catches_up(0x7fff, 0, 0));
        assert!(
            !nrom(1, 1, 0).write_catches_up(0xffff, 0, 0),
            "NROM has no sync"
        );
    }

    #[test]
    fn cnrom_switches_the_chr_bank_and_masks_to_the_image() {
        let mut cart = board(3, 2, 4, None);
        assert_eq!(cart.ppu_read(0x0000), 0x00, "bank 0 at power-on");
        cart.cpu_write(0x8000, 3, 100);
        assert_eq!(cart.ppu_read(0x1fff), 0x66);
        cart.cpu_write(0xffff, 5, 100);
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
        cart.cpu_write(0x8000, 1, 100);
        assert_eq!(cart.ppu_read(0x0000), 0x00);
        cart.cpu_write(0x8000, 2, 100);
        assert_eq!(cart.ppu_read(0x0000), 0x44);
        cart.cpu_write(0x8000, 3, 100);
        assert_eq!(cart.ppu_read(0x0000), 0x44);
    }

    #[test]
    fn cnrom_16k_prg_mirrors_and_work_ram_is_always_present() {
        let mut cart = board(3, 1, 2, None);
        assert_eq!(cart.cpu_read(0x8000), cart.cpu_read(0xc000));
        assert!(cart.cpu_mapped(0x6000));
        cart.cpu_write(0x7000, 0x33, 100);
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
        cart.cpu_write(0xc000, 3, 100);
        assert_eq!(cart.ppu_read(0x0000), 0x22);
        cart.cpu_write(0xc000, 6, 100);
        assert_eq!(cart.ppu_read(0x0000), 0x00, "`6 & $11` selects nothing");
    }

    #[test]
    fn axrom_switches_prg_bank_and_single_screen_nametable() {
        let mut cart = board(7, 8, 0, Some(2));
        assert_eq!(cart.cpu_read(0x8000), 0x00, "bank 0 at power-on");
        assert_eq!(cart.cpu_read(0xc000), 0x11);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x000, "single screen 0");
        // Each 32 KiB bank is two 16 KiB halves: bank 2 reads `$44` then `$55`.
        cart.cpu_write(0x8000, 2, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x44);
        assert_eq!(cart.cpu_read(0xffff), 0x55);
        // Latch bit 4 picks the other nametable for every address.
        cart.cpu_write(0x8000, 0x12, 100);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x400);
        assert_eq!(cart.nametable_offset(0x2c00, 2), 0x400, "single screen 1");
        // Banks wrap to the image: `$0B` is bank 3 of four.
        cart.cpu_write(0x8000, 0x0b, 100);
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
        assert!(cart.write_catches_up(0x4020, 0, 0));
        assert!(!cart.write_catches_up(0x401f, 0, 0));
        assert!(
            cart.write_catches_up(0x6000, 0, 0),
            "work RAM addresses latch too"
        );
        cart.cpu_write(0x401f, 1, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        cart.cpu_write(0x4020, 1, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x22);
        cart.cpu_write(0x6000, 3, 100);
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
        cart.cpu_write(0x8000, 1, 100);
        cart.ppu_write(0x1fff, 0x5a);
        assert_eq!(cart.ppu_read(0x1fff), 0x5a, "the latch never moves CHR");
    }

    /// MMC1 image: 16 KiB PRG bank `b` reads `b * 0x11` and 4 KiB CHR bank `b`
    /// reads `b`; `chr_banks` counts 4 KiB banks, zero meaning 8 KiB of CHR RAM.
    /// `wram_kib` is the NES 2.0 PRG RAM size.
    fn mmc1(prg_banks: u8, chr_banks: u8, wram_kib: u8) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks;
        v[5] = chr_banks / 2;
        v[6] = 0x10;
        v[7] = 0x08;
        v[10] = match wram_kib {
            0 => 0,
            8 => 7,
            16 => 8,
            _ => 9,
        };
        v[11] = u8::from(chr_banks == 0) * 7;
        let prg = prg_banks as usize * 0x4000;
        v.resize(16 + prg + chr_banks as usize * 0x1000, 0);
        for b in 0..prg_banks as usize {
            v[16 + b * 0x4000..16 + (b + 1) * 0x4000].fill((b * 0x11) as u8);
        }
        for b in 0..chr_banks as usize {
            let base = 16 + prg + b * 0x1000;
            v[base..base + 0x1000].fill(b as u8);
        }
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    /// Shift `value`'s five bits, least significant first, into `addr`.
    fn shift(cart: &mut Cartridge, addr: u16, value: u8) {
        for bit in 0..5 {
            cart.cpu_write(addr, (value >> bit) & 1, 100 + bit);
        }
    }

    #[test]
    fn mmc1_power_on_shows_the_first_and_last_banks_and_single_screen_0() {
        let cart = mmc1(8, 0, 8);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xc000), 0x77, "the last bank is fixed");
        assert_eq!(cart.mirroring(), Mirroring::SingleScreen0);
        assert_eq!(cart.ppu_read(0x1fff), 0xff, "8 KiB of CHR RAM");
        assert!(cart.cpu_mapped(0x6000), "PRG RAM is enabled");
        assert_eq!(board(1, 8, 0, None).cpu_read(0xc000), 0x77);
    }

    #[test]
    fn mmc1_commits_the_fifth_bit_to_the_register_the_address_selects() {
        let mut cart = mmc1(8, 32, 0);
        shift(&mut cart, 0xe000, 3);
        assert_eq!(cart.cpu_read(0x8000), 0x33, "bank 3 at $8000 in mode 3");
        // Four bits into the control register...
        for bit in 0..4 {
            cart.cpu_write(0x8000, 0, 200 + bit);
        }
        assert_eq!(cart.mirroring(), Mirroring::SingleScreen0);
        // ...and the fifth through $A000 lands in CHR bank 0 instead.
        cart.cpu_write(0xa000, 1, 204);
        assert_eq!(
            cart.ppu_read(0x0000),
            16,
            "8 KiB bank 8 is 4 KiB banks 16 and 17"
        );
        assert_eq!(cart.ppu_read(0x1000), 17);
        assert_eq!(
            cart.mirroring(),
            Mirroring::SingleScreen0,
            "control is untouched"
        );
        // An incomplete register never lands.
        cart.cpu_write(0xe000, 1, 300);
        cart.cpu_write(0xe000, 1, 301);
        assert_eq!(cart.cpu_read(0x8000), 0x33);
    }

    #[test]
    fn mmc1_prg_modes() {
        let mut cart = mmc1(8, 0, 0);
        shift(&mut cart, 0xe000, 5);
        shift(&mut cart, 0x8000, 0x08);
        assert_eq!(cart.cpu_read(0x8000), 0x00, "mode 2 fixes the first bank");
        assert_eq!(cart.cpu_read(0xc000), 0x55);
        shift(&mut cart, 0x8000, 0x0c);
        assert_eq!(cart.cpu_read(0x8000), 0x55, "mode 3 switches $8000");
        assert_eq!(cart.cpu_read(0xc000), 0x77);
        shift(&mut cart, 0x8000, 0x0a);
        assert_eq!(
            cart.cpu_read(0xc000),
            0x55,
            "mode 2 again: the low bits are mirroring"
        );
        shift(&mut cart, 0x8000, 0x04);
        assert_eq!(
            cart.cpu_read(0x8000),
            0x44,
            "modes 0 and 1 show a 32 KiB pair"
        );
        assert_eq!(cart.cpu_read(0xc000), 0x55);
        shift(&mut cart, 0xe000, 4);
        assert_eq!(cart.cpu_read(0x8000), 0x44);
        assert_eq!(cart.cpu_read(0xc000), 0x55);
        // Bank numbers mask to the image.
        shift(&mut cart, 0x8000, 0x0c);
        shift(&mut cart, 0xe000, 13);
        assert_eq!(cart.cpu_read(0x8000), 0x55, "bank 13 wraps to bank 5");
    }

    #[test]
    fn mmc1_chr_bank_0_bit_4_offsets_prg_for_surom() {
        let mut cart = mmc1(32, 0, 0);
        shift(&mut cart, 0xa000, 0x10);
        assert_eq!(
            cart.cpu_read(0x8000),
            0x10,
            "the 256 KiB select adds bank 16"
        );
        assert_eq!(cart.cpu_read(0xc000), 0x0f, "0xF + 16 is bank 31");
        shift(&mut cart, 0xa000, 0x00);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xc000), 0xff);
    }

    #[test]
    fn mmc1_chr_8k_and_4k_modes() {
        let mut cart = mmc1(8, 32, 0);
        shift(&mut cart, 0xa000, 4);
        assert_eq!(
            cart.ppu_read(0x0000),
            4,
            "8 KiB bank 2 spans 4 KiB banks 4 and 5"
        );
        assert_eq!(cart.ppu_read(0x0fff), 4);
        assert_eq!(cart.ppu_read(0x1000), 5);
        shift(&mut cart, 0x8000, 0x10);
        assert_eq!(cart.ppu_read(0x0000), 4, "4 KiB mode keeps CHR bank 0");
        assert_eq!(cart.ppu_read(0x1000), 0, "CHR bank 1 starts at 0");
        shift(&mut cart, 0xc000, 9);
        assert_eq!(cart.ppu_read(0x0000), 4);
        assert_eq!(cart.ppu_read(0x1000), 9, "CHR bank 1 is separate");
        shift(&mut cart, 0x8000, 0x00);
        assert_eq!(cart.ppu_read(0x0000), 4, "8 KiB mode only sees CHR bank 0");
        assert_eq!(cart.ppu_read(0x1000), 5);
        // Bank numbers mask to the image.
        shift(&mut cart, 0xa000, 33);
        assert_eq!(
            cart.ppu_read(0x0000),
            0,
            "bank 16 (from 33 >> 1) wraps to bank 0"
        );
        assert_eq!(cart.ppu_read(0x1000), 1);
    }

    #[test]
    fn mmc1_chr_ram_banks_mask_to_its_8k() {
        let mut cart = mmc1(8, 0, 8);
        shift(&mut cart, 0x8000, 0x10);
        cart.ppu_write(0x0000, 0x5a);
        shift(&mut cart, 0xa000, 1);
        assert_eq!(
            cart.ppu_read(0x0000),
            0xff,
            "4 KiB bank 1 is the upper half"
        );
        cart.ppu_write(0x0000, 0xa5);
        shift(&mut cart, 0xa000, 2);
        assert_eq!(cart.ppu_read(0x0000), 0x5a, "bank 2 masks to bank 0");
        assert_eq!(
            cart.ppu_read(0x1000),
            0x5a,
            "CHR bank 1 still selects bank 0"
        );
        shift(&mut cart, 0x8000, 0x00);
        shift(&mut cart, 0xa000, 2);
        assert_eq!(cart.ppu_read(0x0000), 0x5a, "8 KiB mode is always bank 0");
        assert_eq!(cart.ppu_read(0x1000), 0xa5);
    }

    #[test]
    fn mmc1_mirroring_follows_the_control_register() {
        let mut cart = mmc1(8, 0, 0);
        assert_eq!(
            cart.mirroring(),
            Mirroring::SingleScreen0,
            "not the header's"
        );
        shift(&mut cart, 0x8000, 0x0e);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x000);
        shift(&mut cart, 0x8000, 0x0f);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        assert_eq!(cart.nametable_offset(0x2800, 2), 0x400);
        assert_eq!(cart.nametable_offset(0x2400, 2), 0x000);
        shift(&mut cart, 0x8000, 0x0d);
        assert_eq!(cart.mirroring(), Mirroring::SingleScreen1);
        assert_eq!(cart.nametable_offset(0x2000, 2), 0x400);
    }

    #[test]
    fn mmc1_prg_ram_disable_bit() {
        let mut cart = mmc1(8, 0, 8);
        assert!(cart.has_prg_ram());
        cart.cpu_write(0x6000, 0x33, 100);
        shift(&mut cart, 0xe000, 0x12);
        assert!(
            !cart.cpu_mapped(0x6000),
            "bit 4 of the PRG register disables it"
        );
        assert!(cart.has_prg_ram(), "but the RAM is still there");
        assert_eq!(cart.prg_ram_read(0x6000), 0x33);
        cart.cpu_write(0x6000, 0x44, 200);
        assert_eq!(cart.prg_ram_read(0x6000), 0x33, "writes are dropped");
        shift(&mut cart, 0xe000, 0x02);
        assert!(cart.cpu_mapped(0x6000));
        assert_eq!(cart.cpu_read(0x6000), 0x33);
    }

    #[test]
    fn mmc1_prg_ram_size_follows_the_header() {
        assert!(!mmc1(2, 4, 0).has_prg_ram(), "none declared, none mapped");
        assert!(!mmc1(2, 4, 0).cpu_mapped(0x6000));
        assert!(mmc1(2, 4, 8).has_prg_ram());
        // 16 KiB (SOROM) banks by bit 3 of CHR bank 0.
        let mut cart = mmc1(2, 4, 16);
        cart.cpu_write(0x6000, 0x33, 100);
        shift(&mut cart, 0xa000, 0x08);
        assert_eq!(cart.prg_ram_read(0x6000), 0);
        cart.cpu_write(0x6000, 0x44, 200);
        shift(&mut cart, 0xa000, 0x00);
        assert_eq!(cart.prg_ram_read(0x6000), 0x33);
        shift(&mut cart, 0xa000, 0x08);
        assert_eq!(cart.prg_ram_read(0x6000), 0x44);
    }

    #[test]
    fn mmc1_reset_write_fixes_the_last_bank_and_clears_the_shift() {
        let mut cart = mmc1(8, 0, 0);
        shift(&mut cart, 0x8000, 0x0a);
        shift(&mut cart, 0xe000, 1);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xc000), 0x11);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        cart.cpu_write(0xe000, 1, 300);
        cart.cpu_write(0xe000, 1, 301);
        assert!(cart.write_catches_up(0x8000, 0x80, 400));
        cart.cpu_write(0x8000, 0x80, 400);
        assert_eq!(cart.cpu_read(0x8000), 0x11, "mode 3 again");
        assert_eq!(cart.cpu_read(0xc000), 0x77);
        assert_eq!(cart.mirroring(), Mirroring::Vertical, "mirroring survives");
        // The two bits shifted before the reset are gone: three more do not
        // commit anything.
        cart.cpu_write(0xe000, 1, 500);
        cart.cpu_write(0xe000, 1, 501);
        cart.cpu_write(0xe000, 1, 502);
        assert_eq!(cart.cpu_read(0x8000), 0x11);
    }

    #[test]
    fn mmc1_ignores_writes_for_two_cycles_after_a_reset_write() {
        let mut cart = mmc1(8, 0, 0);
        cart.cpu_write(0x8000, 0x80, 500);
        // The second write of a read-modify-write instruction lands a cycle later.
        assert!(!cart.write_catches_up(0xe000, 1, 500));
        cart.cpu_write(0xe000, 1, 500);
        cart.cpu_write(0xe000, 1, 501);
        assert!(
            !cart.write_catches_up(0xe000, 1, 502),
            "only the fifth bit syncs"
        );
        for (n, bit) in [1, 1, 0, 0, 0].into_iter().enumerate() {
            cart.cpu_write(0xe000, bit, 502 + n as u64);
        }
        assert_eq!(
            cart.cpu_read(0x8000),
            0x33,
            "bank 3, not the ignored bits' 15"
        );
    }

    #[test]
    fn mmc1_state_survives_reset() {
        let mut cart = mmc1(8, 0, 0);
        shift(&mut cart, 0xe000, 2);
        shift(&mut cart, 0x8000, 0x02);
        cart.reset();
        assert_eq!(cart.cpu_read(0x8000), 0x22);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
    }
}
