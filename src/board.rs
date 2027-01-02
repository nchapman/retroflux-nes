//! Cartridge mapping for the CPU and PPU buses.
//!
//! `Cartridge` owns both images, all RAM and the derived bus pages. Mapper
//! modules own their register files, bank calculations and IRQ transitions.
//! Dispatch stays here: time a write against the *old* layout, update the
//! mapper, then rebuild affected pages. Never serialize the fast page tables.
//!
//! NROM (mapper 0) is fixed: PRG ROM at `$8000-$FFFF`
//! (8 and 16 KiB images mirror), 8 KiB of PRG RAM at `$6000-$7FFF`, and CHR ROM or
//! CHR RAM at PPU `$0000-$1FFF`. Latch boards take the last byte written
//! through them as a bank latch (reset keeps it; only a power cycle clears it):
//! UxROM (mapper 2) switches 16 KiB at `$8000-$BFFF` from writes to
//! `$8000-$FFFF` and fixes the last bank at `$C000-$FFFF`; CNROM (mapper 3)
//! switches the 8 KiB CHR bank from the same range and maps its PRG like NROM;
//! AxROM (mapper 7) switches 32 KiB at `$8000-$FFFF` and the single-screen
//! nametable (latch bit 4) from any write to `$4020-$FFFF`. UxROM and CNROM
//! always carry 8 KiB of PRG RAM, AxROM 8 KiB of CHR RAM; NES 2.0 submapper 2
//! on UxROM and CNROM makes the latch the written value ANDed with the ROM byte
//! it lands on. Work RAM sizes follow the reference boards, not the header's
//! RAM size byte: UxROM, CNROM, MMC3, Irem G-101, Namco 210 and NROM carry 8 KiB,
//! and MMC1 and MMC5 take a NES 2.0 header's word.
//!
//! Additional latch wiring follows FCEUmm fb919fb boards/datalatch.c;
//! direct-register boards are described in `discrete`.
//! FCEUmm fb919fb boards/mmc1.c and mmc3.c (BERO, Xodnizel, GPL-2.0-or-later):
//! MMC1A (155) leaves RAM enabled. Mapper 76 doubles the upper four MMC3
//! CHR slots into 2 KiB pages; TxSROM (118) routes CHR bit 7 to CIRAM A10;
//! TQROM (119) uses bit 6 to mix CHR ROM and RAM on the same line.
//!
//! CPU-clocked boards live in `cycle`, with EEPROM and expansion audio in
//! `serial`, `sound` and `fm`. Bandai 16, 157 and 159 expose 256, 512 and
//! 128 bytes of serial storage respectively, even without a header battery.
//! On other boards the header's battery flag selects the save window
//! ([`Cartridge::save_ram`]): all work RAM on NROM, UxROM, CNROM, MMC3,
//! MMC2/4, Namco 19 and 210, SS88006, Sunsoft-4/5, VRC6B/7, Bandai 153,
//! X1-005/017, TxSROM, MMC1A and plain-iNES MMC1/VRC2/4; on NES 2.0 VRC2/4
//! the declared save size at the start of RAM; on NES 2.0 MMC1 the declared
//! save size (8-32 KiB) at the end of RAM; on MMC5 the declared size or its
//! first 8 KiB of a 16 KiB window or 32 KiB of a larger one.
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
//!
//! MMC3 (mapper 4) keeps a bank select register and eight bank registers written
//! through `$8000`/`$8001`: six 1 KiB CHR banks (two as 2 KiB pairs, swappable
//! with the other four), an 8 KiB PRG bank at `$8000` or `$C000` with the
//! opposite fixed to the second-last bank, and one at `$A000`; `$E000-$FFFF`
//! always shows the last bank. `$A000` bit 0 picks horizontal or vertical
//! mirroring. Its scanline counter (`$C000` reload value, `$C001` reload,
//! `$E000`/`$E001` disable/enable) clocks where the reference calls its hblank
//! IRQ hook: ten dots after the end of each rendered visible line (and 256 dots
//! into the pre-render line), as long as rendering is on and the two pattern
//! tables do not both come from `$1000`. Power-on takes header mirroring;
//! reset restores the identity CHR layout but keeps the mirroring latch.
//!
//! MMC5 (mapper 5) maps eight 1 KiB CHR banks for sprites (`$5120-$5127`) and
//! four for the background (`$5128-$512B`) at a size `$5101` picks; with 8x8
//! sprites the background fetches from the sprite set until a background
//! register is written, and from its own set afterwards. `$5100` picks the PRG
//! layout, whose slots take ROM (bit 7 set) or one of eight 8 KiB work RAM
//! banks. `$5117` selects ROM only, not a fixed bank. Work RAM writes
//! need `$5102`/`$5103` = 2 and 1. `$5105` maps each
//! nametable slot to either kilobyte of nametable RAM, to the external RAM at
//! `$5C00-$5FFF`, or to a fill page of the tile and attribute `$5106`/`$5107`
//! name. A scanline counter (`$5203` target, `$5204` enable and status) clocks
//! at the start of each rendered line. `$5104` mode 1 selects per-tile CHR
//! banks and palettes in ExRAM. Split-screen rendering is not implemented.

mod cycle;
mod discrete;
mod fm;
mod mmc1;
mod mmc3;
mod mmc5;
mod serial;
mod sound;

use crate::rom::{Mirroring, Rom};
use crate::snapshot::SnapshotError;
use mmc1::Mmc1;
use mmc3::Mmc3;
use mmc5::Mmc5;
pub(crate) use mmc5::Mmc5Slot;

pub(crate) const SUPPORTED_MAPPERS: &[u16] = &[
    0, 1, 2, 3, 4, 5, 7, 9, 10, 13, 16, 18, 19, 21, 22, 23, 25, 26, 32, 33, 34, 48, 65, 66, 67, 68,
    69, 70, 72, 75, 76, 77, 78, 80, 82, 85, 87, 88, 89, 93, 95, 96, 105, 118, 119, 140, 152, 153,
    154, 155, 157, 159, 180, 184, 185, 188, 206, 210,
];

/// Work RAM a NES 2.0 header declares for MMC1 and MMC5: the work and save
/// sizes together, in whole KiB between 8 and `max_kib`; none when unset.
fn nes2_wram(rom: &Rom, max_kib: usize) -> usize {
    match (rom.prg_ram + rom.prg_ram_save) / 1024 {
        0 => 0,
        n => n.clamp(8, max_kib) * 1024,
    }
}

/// Where the battery-backed window of `prg_ram` starts and how long it is,
/// following the reference boards (including implicit Bandai EEPROM).
fn save_window(rom: &Rom, prg_ram: usize) -> (usize, usize) {
    if matches!(rom.mapper, 16 | 157 | 159) {
        return (0, if rom.mapper == 159 { 128 } else { prg_ram });
    }
    if !rom.battery || prg_ram == 0 {
        return (0, 0);
    }
    match rom.mapper {
        // MMC1 keeps the declared save size (8-32 KiB) at the end of work RAM;
        // plain iNES saves all 8 KiB.
        1 if rom.nes2 => {
            let work = prg_ram / 1024;
            let save = match rom.prg_ram_save / 1024 {
                0 => return (0, 0),
                n => n.clamp(8, 32).min(work),
            };
            (prg_ram - save * 1024, save * 1024)
        }
        // MMC5 saves the declared size, clamped to the allocation; without one,
        // 8 KiB of a 16 KiB window or 32 KiB of a larger one.
        5 if rom.nes2 && rom.prg_ram_save != 0 => (0, rom.prg_ram_save.min(prg_ram)),
        5 => (
            0,
            if prg_ram <= 16 * 1024 {
                8 * 1024
            } else {
                prg_ram.min(32 * 1024)
            },
        ),
        21..=23 | 25 if rom.nes2 => (0, rom.prg_ram_save),
        // fb919fb libretro.c publishes only SaveGame[0], not the second
        // N163 segment (128 bytes of internal sound RAM in the snapshot).
        19 => (0, 8192),
        0
        | 2..=4
        | 9
        | 10
        | 18
        | 21..=23
        | 25
        | 26
        | 68
        | 69
        | 80
        | 82
        | 85
        | 118
        | 153
        | 155
        | 210 => (0, prg_ram),
        // MMC1 on plain iNES has nothing declared to keep apart.
        1 => (0, prg_ram),
        _ => (0, 0),
    }
}

// Includes storage behind serial ports and the N163 sound RAM port;
// save_window selects the subset the frontend owns.
fn work_storage_size(rom: &Rom) -> Result<usize, crate::rom::RomError> {
    let prg_ram = match rom.mapper {
        21..=23 | 25 if rom.nes2 => {
            let size = rom.prg_ram + rom.prg_ram_save;
            if size > 8192 || (size != 0 && !size.is_power_of_two()) {
                return Err(crate::rom::RomError::BadPrgSize);
            }
            size
        }
        // MMC1 takes the header's word in NES 2.0 (8-32 KiB); 8 KiB otherwise.
        1 if rom.nes2 => nes2_wram(rom, 32),
        // MMC5 carries 64 KiB, or what a NES 2.0 header declares (8-64 KiB).
        5 if rom.nes2 => nes2_wram(rom, 64),
        5 => 64 * 1024,
        9 if rom.battery => 8192,
        0..=4
        | 10
        | 18
        | 21..=23
        | 25
        | 26
        | 32
        | 34
        | 68
        | 69
        | 82
        | 85
        | 105
        | 118
        | 153
        | 155
        | 210 => 8192,
        16 | 80 | 159 => 256,
        157 => 512,
        19 => 8192 + 128,
        _ => 0,
    };
    Ok(prg_ram)
}

fn pattern_storage(rom: &Rom) -> Result<Vec<u8>, crate::rom::RomError> {
    let mut chr = rom.chr.clone();
    if rom.mapper == 77 {
        if chr.is_empty() {
            return Err(crate::rom::RomError::BadChrSize);
        }
        // Irem 74HC161/32: 6 KiB of pattern RAM and 2 KiB for the
        // additional nametables. fb919fb 77.c (CaH4e3, GPL-2.0-or-later).
        chr.resize(chr.len() + 8192, 0);
    } else if rom.mapper == 185 {
        if chr.is_empty() {
            return Err(crate::rom::RomError::BadChrSize);
        }
        chr.resize(chr.len() + 8192, 255);
    } else if rom.mapper == 119 {
        chr.resize(chr.len() + 8192, 0);
    } else if rom.chr.is_empty() {
        // Like the reference: 8 KiB unless an NES 2.0 header says otherwise,
        // and 64 KiB when such a header declares no CHR RAM size at all. A
        // declared size below one bank still gets a whole bank.
        let size = match (rom.nes2, rom.chr_ram) {
            _ if rom.mapper == 96 => 32768,
            _ if rom.mapper == 13 => 16 * 1024,
            (true, 0) => 64 * 1024,
            (true, n) => n.max(8 * 1024),
            (false, _) => 8 * 1024,
        };
        // The reference fills CHR RAM like system RAM, with `$FF`.
        chr.resize(size, 0xff);
    }
    Ok(chr)
}

/// A loaded cartridge with its runtime mapper state.
#[derive(Clone, Debug)]
pub struct Cartridge {
    // Derived at bank switches, never serialized. A non-ROM MMC5 slot
    // uses usize::MAX, so a checked ROM lookup falls back to the device.
    pub(crate) rows: crate::ppu::Rows,
    prg_base: [usize; 4],
    chr_base: [usize; 8],
    sprite_base: [usize; 8],
    nt_base: [usize; 4],
    // The mapper can only select bytes in the original image, never the
    // optional four Game Genie views appended for the CPU read paths.
    prg: Vec<u8>,
    prg_rom_len: usize,
    patches: Option<Box<crate::cheats::Patches>>,
    chr: Vec<u8>,
    prg_ram: Vec<u8>,
    /// Start and length of the battery-backed window of `prg_ram`.
    save_offset: usize,
    save_len: usize,
    // CHR ROM followed by writable pages. TQROM uses both in one row.
    chr_rom_len: usize,
    mapper: u16,
    /// NES 2.0 submapper (zero for plain iNES).
    submapper: u8,
    /// Mirroring fixed by the header; AxROM, MMC1 and MMC3 replace it at runtime.
    header_mirroring: Mirroring,
    /// Direct register banks, saved only for boards that use them.
    banks: discrete::Banks,
    cycle: Option<Box<cycle::Registers>>,
    fm: Option<Box<fm::Synth>>,
    /// Bank latch, X1-005 RAM key or VRC2 pin state.
    latch: usize,
    /// MMC1 registers; shared by mappers 1, 105 and 155.
    mmc1: Mmc1,
    /// MMC3 registers; shared by mappers 4, 76, 118 and 119.
    mmc3: Mmc3,
    /// MMC5 registers; only read for mapper 5.
    mmc5: Mmc5,
    /// MMC5 external RAM (`$5C00-$5FFF`), also reachable as nametable memory.
    ex_ram: [u8; 1024],
    /// The upper two nametables of a four-screen MMC3 board; empty otherwise.
    four_screen: Vec<u8>,
    /// ROM and the CPU drive the bus together, so a latch write is the written
    /// value ANDed with the ROM byte it lands on (UxROM and CNROM, submapper 2).
    bus_conflicts: bool,
}

/// MMC5 slots are byte offsets into the PRG and work RAM images; a record
/// that names a window outside them is refused before any slot is used.
impl crate::snapshot::Pack for Cartridge {
    fn size(&self) -> usize {
        self.prg_ram.size()
            + (self.chr.len() - self.chr_rom_len)
            + self.latch.size()
            + self.fm.as_ref().map_or(0, |fm| fm.size())
            + self.cycle.as_ref().map_or(0, |r| r.size())
            + if self.has_banks() {
                self.banks.size()
            } else {
                0
            }
            + self.mmc1.size()
            + self.mmc3.size()
            + self.mmc5.size()
            + self.ex_ram.size()
            + self.four_screen.size()
            + usize::from(self.mapper == 118)
    }

    fn put(&self, w: &mut crate::snapshot::Writer) -> crate::snapshot::Result<()> {
        self.prg_ram.put(w)?;
        w.bytes(&self.chr[self.chr_rom_len..])?;
        self.latch.put(w)?;
        if let Some(fm) = &self.fm {
            fm.put(w)?;
        }
        if let Some(regs) = &self.cycle {
            regs.put(w)?;
        }
        if self.has_banks() {
            self.banks.put(w)?;
        }
        self.mmc1.put(w)?;
        self.mmc3.put(w)?;
        self.mmc5.put(w)?;
        self.ex_ram.put(w)?;
        self.four_screen.put(w)?;
        if self.mapper == 118 {
            // TxSROM uses MMC3 registers, not the direct-bank record. Only
            // the last observed PPU page survives independently of them.
            self.banks.count.put(w)?;
        }
        Ok(())
    }

    fn get(&mut self, r: &mut crate::snapshot::Reader) -> crate::snapshot::Result<()> {
        self.prg_ram.get(r)?;
        r.bytes_into(&mut self.chr[self.chr_rom_len..])?;
        self.latch.get(r)?;
        if let Some(fm) = &mut self.fm {
            fm.get(r)?;
            if !fm.valid() {
                return Err(SnapshotError::Value("VRC7 FM"));
            }
        }
        if let Some(regs) = &mut self.cycle {
            regs.get(r)?;
            if !regs.valid(self.mapper) {
                return Err(SnapshotError::Value("board registers"));
            }
        }
        if self.has_banks() {
            self.banks.get(r)?;
        }
        self.mmc1.get(r)?;
        self.mmc3.get(r)?;
        self.mmc5.get(r)?;
        self.ex_ram.get(r)?;
        self.four_screen.get(r)?;
        if self.mapper == 118 {
            self.banks.count.get(r)?;
            if self.banks.count >= 8 {
                return Err(SnapshotError::Value("TxSROM fetch page"));
            }
        }
        if self.latch > u8::MAX as usize {
            return Err(SnapshotError::Value("bank latch"));
        }
        if !self.mmc1.valid() {
            return Err(SnapshotError::Value("MMC1 serial register"));
        }
        if !self
            .mmc5
            .valid_layout(self.prg_rom_len, self.prg_ram.len() >> 13)
        {
            return Err(SnapshotError::Value("slot"));
        }
        self.rows.invalidate();
        self.sync_banks();
        Ok(())
    }
}

impl Cartridge {
    fn has_banks(&self) -> bool {
        self.cycle.is_none()
            && matches!(
                self.mapper,
                9 | 10 | 22 | 23 | 25 | 32
                    ..=34 | 48 | 75 | 80 | 82 | 88 | 95 | 96 | 154 | 206 | 210
            )
    }

    /// Build the mapper state for a parsed ROM, rejecting unsupported boards.
    ///
    /// # Errors
    /// Returns [`crate::rom::RomError::UnsupportedMapper`] for unimplemented boards,
    /// [`crate::rom::RomError::BadPrgSize`] for a `Rom` built by hand with
    /// empty or unsupported PRG size, and [`crate::rom::RomError::BadChrSize`]
    /// for CHR ROM that is not a multiple of 8 KiB. The same size errors
    /// reject hand-built RAM declarations wider than the header can encode.
    pub fn new(rom: &Rom) -> Result<Self, crate::rom::RomError> {
        if !SUPPORTED_MAPPERS.contains(&rom.mapper)
            || (rom.mapper == 21 && rom.submapper > 2)
            || (matches!(rom.mapper, 23 | 25) && rom.submapper > 3)
        {
            return Err(crate::rom::RomError::UnsupportedMapper(rom.mapper));
        }
        let minimum = if rom.mapper == 0 { 0x2000 } else { 0x4000 };
        let sunsoft_extra = rom.mapper == 68 && rom.prg.len() == 9 * 16384;
        if rom.prg.len() < minimum || (!rom.prg.len().is_power_of_two() && !sunsoft_extra) {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        if !rom.chr.is_empty() && !rom.chr.len().is_multiple_of(0x2000) {
            return Err(crate::rom::RomError::BadChrSize);
        }
        if rom.prg_ram > crate::rom::MAX_RAM || rom.prg_ram_save > crate::rom::MAX_RAM {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        if rom.chr_ram > crate::rom::MAX_RAM {
            return Err(crate::rom::RomError::BadChrSize);
        }
        if matches!(rom.mapper, 21..=23 | 25) {
            if rom.prg.len() > 512 * 1024 {
                return Err(crate::rom::RomError::BadPrgSize);
            }
            let vrc2 = rom.mapper == 22 || rom.submapper == 3;
            let max_chr = if vrc2 { 256 * 1024 } else { 512 * 1024 };
            if rom.chr.len().max(rom.chr_ram) > max_chr {
                return Err(crate::rom::RomError::BadChrSize);
            }
        }
        if rom.mapper == 119 && rom.chr.len() != 64 * 1024 {
            return Err(crate::rom::RomError::BadChrSize);
        }
        let prg_ram = work_storage_size(rom)?;
        let chr = pattern_storage(rom)?;
        let (save_offset, save_len) = save_window(rom, prg_ram);
        // fb919fb ines.c rounds the iNES PRG allocation up, in one
        // mapping (no separate UNIF game chip). 68.c fixes bank 7.
        let mut prg = rom.prg.clone();
        if sunsoft_extra {
            prg.resize(256 * 1024, 255);
        }
        let mut cart = Self {
            rows: crate::ppu::Rows::new(),
            prg_base: [0; 4],
            prg_rom_len: prg.len(),
            patches: None,
            chr_base: [0; 8],
            sprite_base: [0; 8],
            nt_base: [0; 4],
            prg,
            chr,
            prg_ram: vec![0u8; prg_ram],
            save_offset,
            save_len,
            chr_rom_len: rom.chr.len() + if rom.mapper == 185 { 8192 } else { 0 },
            mapper: rom.mapper,
            submapper: rom.submapper,
            header_mirroring: rom.mirroring,
            banks: discrete::Banks::power(rom.mapper),
            cycle: cycle::Registers::power(rom.mapper, rom.submapper),
            fm: (rom.mapper == 85).then(Box::default),
            latch: if rom.mapper == 87 { 0xff } else { 0 },
            mmc1: Mmc1::power(),
            mmc3: Mmc3::power(if matches!(rom.mapper, 76 | 119) {
                Mirroring::Vertical
            } else {
                rom.mirroring
            }),
            mmc5: Mmc5::power(rom.prg.len().next_power_of_two(), prg_ram >> 13),
            ex_ram: [0; 1024],
            four_screen: if rom.mapper == 4 && rom.mirroring == Mirroring::FourScreen {
                vec![0; 2048]
            } else {
                Vec::new()
            },
            bus_conflicts: matches!(rom.mapper, 2 | 3) && rom.nes2 && rom.submapper == 2,
        };
        // Seed the trainer in bank zero of the backing allocation
        // only once; the host still owns overlapping battery bytes.
        if let Some(trainer) = &rom.trainer
            && let Some(window) = cart.prg_ram.get_mut(0x1000..0x1200)
        {
            window.copy_from_slice(trainer.as_slice());
        }
        cart.sync_banks();
        Ok(cart)
    }

    /// The persistent window of work RAM or serial storage. See the module
    /// documentation for the window per board.
    pub fn save_ram(&self) -> &[u8] {
        &self.prg_ram[self.save_offset..self.save_offset + self.save_len]
    }

    pub(crate) fn save_ram_mut(&mut self) -> &mut [u8] {
        &mut self.prg_ram[self.save_offset..self.save_offset + self.save_len]
    }

    /// Reset the mapper state: MMC3 and the competition MMC1 restore their
    /// registers on a reset pulse. Every other board, MMC5 included, only
    /// re-latches on a power cycle, so its state persists across reset.
    pub fn reset(&mut self) {
        // The reference's CPU reset drops a line the cartridge still holds.
        self.mmc3.irq = false;
        self.banks.irq = false;
        self.mmc5.irq_line = false;
        if let Some(r) = &mut self.cycle {
            r.irq = false;
        }
        if self.mapper == 105
            && let Some(r) = &mut self.cycle
        {
            self.mmc1 = Mmc1::power();
            r.competition(self.mmc1.competition_pins());
            self.sync_banks();
        }
        if matches!(self.mapper, 4 | 76 | 118 | 119) {
            self.mmc3.reset();
            self.sync_banks();
        }
    }

    /// Whether a CPU write of `value` at CPU cycle `ts` changes the mapping.
    /// The reference's board sync flushes the current scanline before applying
    /// it, so the tiles already reached keep the old mapping.
    pub fn write_catches_up(&self, addr: u16, value: u8, ts: u64) -> bool {
        if self.mapper == 105 {
            return addr >= 0x8000 && self.mmc1.syncs(value, ts);
        }
        if let Some(r) = &self.cycle {
            return r.remaps(self.mapper, addr);
        }
        match self.mapper {
            1 | 155 => addr >= 0x8000 && self.mmc1.syncs(value, ts),
            9 | 10 => addr >= 0xa000,
            95 => addr & 0xf001 == 0x8001,
            2 | 3 | 13 | 66 | 70 | 77 | 78 | 89 | 93 | 96 | 152 | 180 | 185 | 188 => addr >= 0x8000,
            87 => addr >= 0x6000,
            140 | 184 => (0x6000..0x8000).contains(&addr),
            22 | 23 | 25 => (0x8000..0xf000).contains(&addr),
            32 => (0x8000..0xc000).contains(&addr),
            33 | 48 => {
                matches!(addr >> 12, 8 | 10) || (self.mapper == 48 && addr & 0xf003 == 0xe000)
            }
            75 => matches!(addr >> 12, 8..=10 | 12 | 14 | 15),
            34 => addr >= 0x7ffd,
            80 => matches!(addr, 0x7ef0..=0x7ef6 | 0x7efa..=0x7eff),
            82 => (0x7ef0..=0x7efc).contains(&addr),
            88 | 206 => addr >= 0x8000 && addr & 1 != 0,
            154 => addr >= 0x8000,
            210 => matches!(addr, 0x8000..=0xbfff | 0xe000..=0xf7ff),
            // MMC3 only re-syncs the PRG or CHR layout when the mode bits change.
            4 | 76 | 118 | 119 => self.mmc3.syncs(addr, value),
            // MMC5 re-maps CHR through the reference's line-aware helpers, so
            // only CHR register writes catch the line up.
            5 => matches!(addr, 0x5101 | 0x5120..=0x512b),
            7 => addr >= 0x4020,
            _ => false,
        }
    }

    /// Boards that drive the nametable page from a CHR register switch it
    /// before the reference's CHR sync flushes the scanline, so the tiles
    /// already reached take the new page but keep their old patterns.
    pub(crate) fn switch_nametable_early(&mut self, addr: u16, value: u8) {
        match self.mapper {
            95 => self.banks.switch_page_bits(value),
            118 => {
                // A register covering two pages flushes after the first one.
                if let Some(page) = self.mmc3.first_chr_page(addr, value) {
                    let mut next = self.mmc3.clone();
                    next.write(addr, value);
                    self.banks
                        .set_page_table(page, next.chr_bank(page as u16 * 0x400) >> 7 != 0);
                }
            }
            _ => {}
        }
    }

    /// Whether the cartridge follows the line as it renders: the reference
    /// catches up on register reads for MMC5 and PPU-address latches.
    pub(crate) fn watches_line(&self) -> bool {
        self.mapper == 5 || self.observes_ppu()
    }

    #[inline]
    pub(crate) fn observes_ppu(&self) -> bool {
        matches!(self.mapper, 9 | 10 | 95 | 96 | 118)
    }

    #[inline]
    pub(crate) fn observe_ppu(&mut self, addr: u16) {
        if self.observes_ppu() && self.banks.observe(self.mapper, addr) {
            self.sync_banks();
        }
        if self.mapper == 118 {
            self.nt_base = [usize::from(self.banks.fetched_table()) << 10; 4];
        }
    }

    /// The start of rendered line `scanline` (240 for the pre-render line):
    /// MMC5 clocks its scanline counter here while rendering is on.
    pub(crate) fn line_start_hook(&mut self, scanline: usize) {
        if self.mapper != 5 {
            return;
        }
        self.mmc5.line_start(scanline);
    }

    /// MMC3 and Taito TC0690 clock their counters at the reference's hblank hook.
    pub(crate) fn scanline_hook(&mut self) {
        match self.mapper {
            4 | 76 | 118 | 119 => self.mmc3.clock(),
            48 => self.banks.clock(),
            _ => {}
        }
    }

    /// Whether the cartridge holds the CPU's IRQ line low.
    pub(crate) fn irq_level(&self) -> bool {
        match self.mapper {
            4 | 76 | 118 | 119 => self.mmc3.irq,
            48 => self.banks.irq,
            5 => self.mmc5.irq_line,
            _ => self.cycle.as_ref().is_some_and(|r| r.irq),
        }
    }

    /// Read a mapper register with side effects (`addr` is `$4020-$5FFF`):
    /// N163 RAM port and counter or MMC5 status, product and ExRAM. `None` leaves the
    /// read open bus.
    pub fn register_read(&mut self, addr: u16) -> Option<u8> {
        if self.mapper == 19 {
            return self.namco_read(addr);
        }
        if self.mapper != 5 {
            return None;
        }
        self.mmc5_register_read(addr)
    }

    /// Whether a CPU read of `addr` reaches cartridge memory (unmapped reads are open bus).
    pub fn cpu_mapped(&self, addr: u16) -> bool {
        if self.mapper == 5 {
            return match addr {
                0x5204..=0x5206 | 0x5c00..=0x5fff => true,
                0x6000..=0xffff => self.mmc5_slot(addr) != Mmc5Slot::Open,
                _ => false,
            };
        }
        if addr >= 0x8000 {
            return true;
        }
        if self.mapper == 19 && (0x4800..0x6000).contains(&addr) {
            return true;
        }
        if addr >= 0x6000 {
            if self.mapper == 69 {
                return self.window() & 192 != 64;
            }
            if self.mapper == 188 || self.vrc4() {
                return true;
            }
        }
        if self.vrc2_pins() {
            return (0x6000..0x7000).contains(&addr);
        }
        if self.mapper == 80 {
            return addr >= 0x7f00;
        }
        if self.mapper == 34 && addr >= 0x7ffd {
            return false;
        }
        (0x6000..0x8000).contains(&addr)
            && !self.prg_ram.is_empty()
            && (!matches!(self.mapper, 1 | 105) || self.mmc1.ram_enabled())
    }

    /// The mapper number this cartridge implements.
    pub fn mapper(&self) -> u16 {
        self.mapper
    }

    /// Current conventional mirroring. For per-page layouts (TxSROM, N163 and
    /// MMC5), this returns the header value; use `nametable_read` instead.
    pub fn mirroring(&self) -> Mirroring {
        if self.mapper == 105 {
            return self.mmc1.mirroring();
        }
        if let Some(r) = &self.cycle {
            return if matches!(self.mapper, 19 | 72) {
                self.header_mirroring
            } else {
                r.mirroring()
            };
        }
        match self.mapper {
            7 if self.latch & 0x10 != 0 => Mirroring::SingleScreen1,
            78 | 89 if self.latch & 8 != 0 => Mirroring::SingleScreen1,
            152 if self.latch & 0x80 != 0 => Mirroring::SingleScreen1,
            7 | 78 | 89 | 152 => Mirroring::SingleScreen0,
            _ if self.has_banks() => self.banks.mirroring(self.mapper, self.header_mirroring),
            1 | 155 if self.submapper != 7 => self.mmc1.mirroring(),
            // Four-screen boards leave the $A000 mirroring output unconnected.
            4 if !self.four_screen.is_empty() => Mirroring::FourScreen,
            4 | 76 | 119 => self.mmc3.mirroring(),
            _ => self.header_mirroring,
        }
    }

    /// Whether the cartridge supplies PRG RAM, battery-backed or not.
    pub fn has_prg_ram(&self) -> bool {
        !self.prg_ram.is_empty() && !matches!(self.mapper, 16 | 157 | 159)
    }

    fn vrc2_pins(&self) -> bool {
        self.cycle.is_none() && self.prg_ram.is_empty() && matches!(self.mapper, 22 | 23 | 25)
    }

    fn ram_index(&self, addr: u16) -> usize {
        if self.mapper == 19 {
            return usize::from(addr & 0x1fff);
        }
        let bank = self.mmc1.wram_bank(self.prg_ram.len());
        let mask = self.prg_ram.len().wrapping_sub(1).min(0x1fff);
        bank * 0x2000 + (addr as usize & mask)
    }

    /// Read a byte from the PRG RAM window, if present.
    pub fn prg_ram_read(&self, addr: u16) -> u8 {
        if self.mapper == 188 {
            return 3;
        }
        if matches!(self.mapper, 16 | 157 | 159) {
            return self.serial_read(0);
        }
        if self.vrc4_ram_disabled() {
            return (addr >> 8) as u8;
        }
        if self.mapper == 69 && self.window() & 192 != 192 {
            let page = usize::from(self.window() & 63) * 8192;
            return self.prg[(page | usize::from(addr & 8191)) & (self.prg_rom_len - 1)];
        }
        if self.vrc2_pins() {
            return self.latch as u8;
        }
        if self.mapper == 80 && self.latch != 0xa3 {
            return 0xff;
        }
        let index = self.ram_index(addr);
        self.prg_ram.get(index).copied().unwrap_or(0)
    }

    /// Write a byte to the PRG RAM window, if present.
    pub fn prg_ram_write(&mut self, addr: u16, value: u8) {
        if matches!(self.mapper, 16 | 157 | 159)
            || self.vrc4_ram_disabled()
            || (self.mapper == 69 && self.window() & 192 != 192)
        {
            return;
        }
        if self.vrc2_pins() {
            self.latch = usize::from(value);
            return;
        }
        if self.mapper == 80 && self.latch != 0xa3 {
            return;
        }
        let index = self.ram_index(addr);
        if let Some(slot) = self.prg_ram.get_mut(index) {
            *slot = value;
        }
    }

    /// Read a nametable byte at PPU `addr` (`$2000-$3EFF`): MMC5 picks per
    /// slot between either kilobyte of VRAM, its external RAM and the fill
    /// page; other boards use their current nametable pages.
    #[inline]
    pub fn nametable_read(&self, addr: u16, vram: &[u8]) -> u8 {
        self.read_nt(addr, vram)
    }

    #[inline]
    pub(crate) fn read_nt<R: crate::ram::Ram + ?Sized>(&self, addr: u16, vram: &R) -> u8 {
        if let Some(i) = self.extra_nt(addr) {
            return self.chr[i];
        }
        if addr & 0x800 != 0 && !self.four_screen.is_empty() {
            return self.four_screen[usize::from(addr & 0x7ff)];
        }
        if self.mapper == 5 {
            return self.mmc5_nametable_read(addr, vram);
        }
        if matches!(self.mapper, 19 | 68)
            && let Some(i) = self.external_nt(addr)
        {
            return self.chr[i];
        }
        let base = self.nt_base[(addr as usize >> 10) & 3];
        vram.load(base | (addr as usize & 0x3ff))
    }

    fn extra_nt(&self, addr: u16) -> Option<usize> {
        (self.mapper == 77 && self.header_mirroring == Mirroring::FourScreen && addr & 0x800 != 0)
            .then(|| self.chr_rom_len + 6144 + usize::from(addr & 2047))
    }

    /// Write a nametable byte at PPU `addr`; MMC5's fill page rejects writes.
    pub fn nametable_write(&mut self, addr: u16, value: u8, vram: &mut [u8]) {
        self.write_nt(addr, value, vram);
    }

    pub(crate) fn write_nt<R: crate::ram::Ram + ?Sized>(
        &mut self,
        addr: u16,
        value: u8,
        vram: &mut R,
    ) {
        if self.mapper == 5 {
            self.mmc5_nametable_write(addr, value, vram);
            return;
        }
        if let Some(i) = self.extra_nt(addr) {
            self.chr[i] = value;
            return;
        }
        if addr & 0x800 != 0 && !self.four_screen.is_empty() {
            self.four_screen[usize::from(addr & 0x7ff)] = value;
            return;
        }
        if self.external_nt(addr).is_some() {
            return;
        }
        let off = self.nametable_offset(addr, vram.capacity());
        vram.store(off & 0x7ff, value);
    }

    /// Contiguous pattern pages shared by all fetch paths.
    pub(crate) fn chr_image(&self) -> &[u8] {
        &self.chr
    }

    /// Inspect CPU cartridge memory without advancing the N163 port.
    /// Bank numbers wrap to the image
    /// size, so 16 KiB NROM and CNROM images mirror and AxROM banks mask to the
    /// latch bits that exist.
    pub fn cpu_read(&self, addr: u16) -> u8 {
        if self.mapper == 19 && addr < 0x6000 {
            return self.namco_peek(addr).unwrap_or(0);
        }
        if self.mapper == 5 {
            return self.mmc5_cpu_read(addr);
        }
        if addr < 0x8000 {
            return self.prg_ram_read(addr);
        }
        self.read_prg(addr).unwrap_or(0)
    }

    /// DMC fetches use CPU-visible cartridge data and leave it on the bus
    /// (FCEUmm fb919fb, x6502.c X6502_DMR). An open MMC5 slot drives nothing.
    pub(crate) fn dmc_read(&self, addr: u16, open_bus: &mut u8) -> u8 {
        if self.cpu_mapped(addr) {
            *open_bus = self.cpu_read(addr);
        }
        *open_bus
    }

    /// Program fetch after the CPU bus has excluded low memory.
    #[inline(always)]
    pub(crate) fn read_prg(&self, addr: u16) -> Option<u8> {
        let base = self.prg_base[(addr as usize >> 13) & 3];
        self.prg.get(base | (addr as usize & 0x1fff)).copied()
    }

    /// Only immutable PRG; stop at the first possible bank boundary.
    #[inline]
    pub(crate) fn code_window(&self, pc: u16) -> &[u8] {
        if pc < 0x8000 {
            return &[];
        }
        let base = self.prg_base[(pc as usize >> 13) & 3];
        if base == usize::MAX {
            return &[];
        }
        &self.prg[base + (pc as usize & 0x1fff)..base + 0x2000]
    }

    pub(crate) fn nt_page(&self, addr: u16) -> usize {
        self.nt_base[(addr as usize >> 10) & 3]
    }

    pub(crate) fn cacheable_nametables(&self) -> bool {
        if self.observes_ppu()
            || matches!(self.mapper, 19 | 68 | 77)
            || !self.four_screen.is_empty()
        {
            return false;
        }
        // The row key does not track ExRAM attributes or fill pages.
        self.mapper != 5 || (self.mmc5.nt & 0xaa == 0 && !self.extended_attributes())
    }

    #[inline]
    fn bg_pages(&self, sprite16: bool) -> &[usize; 8] {
        if self.mapper == 5 && !sprite16 && !self.mmc5.chr_b_mode {
            &self.sprite_base
        } else {
            &self.chr_base
        }
    }

    pub(crate) fn pattern_banks(&self, ctrl: u8) -> [usize; 4] {
        self.bg_pages(ctrl & 0x20 != 0).as_chunks::<4>().0[usize::from(ctrl & 0x10 != 0)]
    }

    pub(crate) fn set_patches(&mut self, patches: Option<Box<crate::cheats::Patches>>) {
        if self.patches.is_none() && patches.is_none() {
            return;
        }
        if patches.is_some() {
            self.prg.resize(self.prg_rom_len + 0x8000, 0);
        } else {
            self.prg.truncate(self.prg_rom_len);
        }
        self.patches = patches;
        self.sync_banks();
    }

    fn sync_banks(&mut self) {
        let len = self.chr_image().len();
        if self.mapper == 118 {
            for page in 0..8 {
                let table = self.mmc3.chr_bank(page as u16 * 0x400) >> 7 != 0;
                self.banks.set_page_table(page, table);
            }
        }
        if self.mapper == 5 {
            self.prg_base = self.mmc5.layout.map(|slot| match slot {
                Mmc5Slot::Rom(base) if base & 0x1fff == 0 => base,
                _ => usize::MAX,
            });
            self.nt_base = std::array::from_fn(|i| usize::from(self.mmc5.nt >> (i * 2) & 1) << 10);
            self.sprite_base = std::array::from_fn(|i| {
                let addr = i as u16 * 0x400;
                let (bank, size) = self.mmc5_chr_a(addr);
                chr_offset(bank, size, addr, len)
            });
        } else {
            self.prg_base = std::array::from_fn(|i| self.prg_offset(0x8000 + (i as u16) * 0x2000));
            self.nt_base =
                std::array::from_fn(|i| self.nametable_offset(i as u16 * 0x400, 2048) & 0x400);
        }
        if let Some(patches) = &mut self.patches {
            patches.map(&mut self.prg, self.prg_rom_len, &mut self.prg_base);
        }
        self.chr_base = std::array::from_fn(|i| {
            let addr = i as u16 * 0x400;
            if self.mapper == 77 {
                return if i < 2 {
                    chr_offset(self.latch >> 4, 2048, addr, self.chr_rom_len)
                } else {
                    // $0800 maps the last 2 KiB; $1000 maps the first 4 KiB.
                    self.chr_rom_len + (if i < 4 { i + 2 } else { i - 4 }) * 1024
                };
            }
            // CNROM CE wiring per FCEUmm fb919fb boards/185.c (CaH4e3,
            // GPL-2.0-or-later): a disabled chip drives an all-ones page.
            if self.mapper == 185 && (self.latch & 3 == 0 || self.latch == 0x13) {
                return len - 8192 + i * 1024;
            }
            if self.mapper == 119 {
                // TQROM: bit 6 selects 8 KiB of RAM instead of the 64 KiB ROM.
                let bank = usize::from(self.mmc3.chr_bank(addr));
                let page = if bank & 64 != 0 {
                    64 + (bank & 7)
                } else {
                    bank & 63
                };
                return page * 1024;
            }
            let (bank, size) = self.chr_bank(addr);
            chr_offset(bank, size, addr, len)
        });
    }

    fn prg_offset(&self, addr: u16) -> usize {
        let half = (addr & 0x3fff) as usize;
        if self.mapper == 105 {
            let pins = usize::from(self.mmc1.competition_pins()[1]);
            let bank = if pins & 8 != 0 {
                8 | (self.mmc1.prg_bank(addr, self.prg_rom_len) & 7)
            } else {
                (pins & 6) | usize::from(addr >= 0xc000)
            };
            return (bank * 16384 + half) & (self.prg_rom_len - 1);
        }
        if let Some(r) = &self.cycle {
            let page = r.prg_page(self.mapper, usize::from(addr >> 13 & 3))
                & (self.prg_rom_len / 8192 - 1);
            return page * 8192 + usize::from(addr & 8191);
        }
        (match self.mapper {
            1 | 155 => self.mmc1.prg_bank(addr, self.prg_rom_len) * 0x4000 + half,
            4 | 76 | 118 | 119 => {
                self.mmc3.prg_bank(addr, self.prg_rom_len) * 0x2000 + (addr & 0x1fff) as usize
            }
            2 if addr < 0xc000 => self.latch.wrapping_mul(0x4000) + half,
            70 | 93 if addr < 0xc000 => (self.latch >> 4) * 0x4000 + half,
            78 if addr < 0xc000 => (self.latch & 7) * 0x4000 + half,
            89 | 152 if addr < 0xc000 => (self.latch >> 4 & 7) * 0x4000 + half,
            2 | 70 | 78 | 89 | 93 | 152 => self.prg_rom_len - 0x4000 + half,
            // FCEUmm fb919fb boards/karaoke.c (Xodnizel, GPL-2.0-or-later).
            188 => {
                let bank = if addr >= 0xc000 {
                    7
                } else if self.latch == 0 {
                    7 + self.prg_rom_len / 0x40000
                } else {
                    (self.latch & 7) | ((!self.latch & 16) >> 1)
                };
                bank * 0x4000 + half
            }
            185 if addr >= 0xc000 => self.prg_rom_len - 0x4000 + half,
            77 => (self.latch & 7) * 32768 + usize::from(addr & 32767),
            180 if addr >= 0xc000 => self.latch * 0x4000 + half,
            66 | 140 => (self.latch >> 4) * 0x8000 + (addr & 0x7fff) as usize,
            _ if self.has_banks() => {
                self.banks.prg_bank(self.mapper, addr, self.prg_rom_len) * 0x2000
                    + (addr & 0x1fff) as usize
            }
            7 => (self.latch & 0x0f) * 0x8000 + (addr & 0x7fff) as usize,
            _ => (addr & 0x7fff) as usize,
        }) & (self.prg_rom_len - 1)
    }

    /// Write to the CPU bus at `$6000-$FFFF`: PRG RAM accepts writes where
    /// present and enabled, MMC1 takes its serial register writes, MMC3 its
    /// register writes, and the latch boards take writes in their range as the
    /// bank latch.
    pub fn cpu_write(&mut self, addr: u16, value: u8, ts: u64) {
        if self.mapper == 5 {
            if addr >= 0x4020 {
                self.mmc5_write(addr, value);
                if matches!(addr, 0x5100 | 0x5101 | 0x5105 | 0x5114..=0x5117 | 0x5120..=0x512b) {
                    self.sync_banks();
                }
            }
            return;
        }
        if self.mapper == 80 && addr == 0x7ef8 {
            self.latch = usize::from(value);
            return;
        }
        // X1-017 overlays its write registers on otherwise readable RAM.
        let remap = self.write_catches_up(addr, value, ts);
        if let Some(fm) = &mut self.fm {
            fm.write(addr | ((addr & 8) << 1), value);
        }
        if (0x6000..0x8000).contains(&addr) && !remap && self.cpu_mapped(addr) {
            self.prg_ram_write(addr, value);
        }
        if let Some(r) = &mut self.cycle {
            if self.mapper == 105 && addr >= 0x8000 {
                self.mmc1.write(addr, value, ts);
                if remap && value & 128 == 0 && addr < 0xe000 {
                    r.competition(self.mmc1.competition_pins());
                }
            } else {
                r.write(self.mapper, self.submapper, addr, value, &mut self.prg_ram);
            }
        } else {
            match self.mapper {
                1 | 155 if addr >= 0x8000 => self.mmc1.write(addr, value, ts),
                4 | 76 | 118 | 119 if addr >= 0x8000 => self.mmc3.write(addr, value),
                _ if self.has_banks() && (addr >= 0x8000 || remap) => {
                    self.banks.write(self.mapper, addr, value)
                }
                _ if remap => self.latch = self.latched(addr, value),
                _ => {}
            }
        }
        if remap {
            self.sync_banks();
        }
    }

    /// The latch a register write leaves: the value, or with bus
    /// conflicts the value ANDed with the ROM byte underneath.
    fn latched(&self, addr: u16, value: u8) -> usize {
        if self.bus_conflicts {
            // A conflict samples the cartridge before CPU-side substitution.
            usize::from(value & self.prg[self.prg_offset(addr)])
        } else {
            usize::from(value)
        }
    }

    /// The CHR bank (and its size in bytes) the mapper shows at PPU `addr`:
    /// MMC5 uses its background set here (with 8x16 sprites).
    fn chr_bank(&self, addr: u16) -> (usize, usize) {
        if let Some(r) = &self.cycle {
            return (r.chr_page(self.mapper, usize::from(addr >> 10 & 7)), 1024);
        }
        match self.mapper {
            4 => (usize::from(self.mmc3.chr_bank(addr)), 0x400),
            76 => (
                usize::from(self.mmc3.chr_bank(0x1000 | (addr >> 1 & 0xc00))),
                0x800,
            ),
            118 => (usize::from(self.mmc3.chr_bank(addr) & 0x7f), 0x400),
            5 => self.mmc5_chr_b(addr),
            1 | 155 => self.mmc1.chr_bank(addr),
            3 => (self.latch, 0x2000),
            13 if addr < 0x1000 => (0, 0x1000),
            13 => (self.latch & 3, 0x1000),
            66 | 70 | 140 | 152 => (self.latch & 15, 0x2000),
            78 => (self.latch >> 4, 0x2000),
            87 => ((self.latch >> 1 & 1) | (self.latch & 1) << 1, 0x2000),
            89 => ((self.latch & 7) | (self.latch >> 4 & 8), 0x2000),
            184 if addr < 0x1000 => (self.latch & 15, 0x1000),
            184 => (self.latch >> 4, 0x1000),
            _ if self.has_banks() => self.banks.chr_bank(self.mapper, addr),
            _ => (0, 0x2000),
        }
    }

    fn pattern_offset(&self, addr: u16) -> usize {
        if self.mapper == 5 {
            let (bank, size) = self.mmc5_chr_cpu(addr);
            return chr_offset(bank, size, addr, self.chr.len());
        }
        self.chr_base[usize::from(addr >> 10 & 7)] | usize::from(addr & 1023)
    }

    /// Read from the PPU bus at `$0000-$1FFF` (pattern tables): the CHR ROM
    /// bank the mapper selected, otherwise the first bank or CHR RAM. Bank
    /// numbers mask to the image like the reference's.
    pub fn ppu_read(&self, addr: u16) -> u8 {
        self.chr[self.pattern_offset(addr)]
    }

    /// Read from the PPU bus at `$0000-$1FFF` for a sprite fetch: MMC5's
    /// sprite set, whatever set the CPU's window shows.
    pub fn ppu_read_sprite(&self, addr: u16) -> u8 {
        let pages = if self.mapper == 5 {
            &self.sprite_base
        } else {
            &self.chr_base
        };
        self.pattern_byte(pages, addr)
    }

    /// Read from the PPU bus at `$0000-$1FFF` for a background fetch, which
    /// MMC5 takes from the sprite set while sprites are 8x8 and no background
    /// register has been written since a sprite one.
    #[inline]
    pub fn ppu_read_bg(&self, addr: u16, sprite16: bool) -> u8 {
        self.pattern_byte(self.bg_pages(sprite16), addr)
    }

    /// Both planes of a background tile lie in the same 1 KiB page.
    #[inline]
    pub(crate) fn background_planes(&self, addr: u16, sprite16: bool) -> (u8, u8) {
        let base = self.bg_pages(sprite16)[(addr as usize >> 10) & 7];
        let offset = base | (addr as usize & 0x3f7);
        let image = self.chr_image();
        (image[offset], image[offset | 8])
    }

    #[inline]
    fn pattern_byte(&self, pages: &[usize; 8], addr: u16) -> u8 {
        let base = pages[(addr as usize >> 10) & 7];
        self.chr_image()[base | (addr as usize & 0x3ff)]
    }

    /// Write to the PPU bus at `$0000-$1FFF` (only CHR RAM accepts writes).
    pub fn ppu_write(&mut self, addr: u16, value: u8) {
        let index = self.pattern_offset(addr);
        if index >= self.chr_rom_len && self.chr[index] != value {
            self.rows.invalidate();
            self.chr[index] = value;
        }
    }

    /// Map a PPU nametable address (`$2000-$3EFF`) to a 2 KiB VRAM offset.
    pub fn nametable_offset(&self, addr: u16, vram: usize) -> usize {
        let index = (addr as usize) & 0x0fff;
        let table = index / 0x400;
        let within = index & 0x3ff;
        if self.mapper == 19 {
            return self.namco_ciram(addr) | within;
        }
        // TxSROM keeps the table the last PPU access selected, not $A000's.
        if self.mapper == 118 {
            return (usize::from(self.banks.fetched_table()) << 10) | within;
        }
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
    mod discrete;
    mod enhanced;
    mod mmc1;
    mod mmc3;
    mod mmc5;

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
        v[6] = 0xb0; // mapper 11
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

    /// NES 2.0 size shift for a power-of-two RAM size in KiB.
    fn size_shift(kib: u8) -> u8 {
        match kib {
            0 => 0,
            8 => 7,
            16 => 8,
            32 => 9,
            64 => 10,
            _ => panic!("no test size for {kib} KiB"),
        }
    }

    /// Image with the battery flag set: 32 KiB PRG and 8 KiB CHR (CHR RAM for
    /// AxROM); `prg_ram_units` fills byte 8 for plain iNES, while NES 2.0
    /// sizes are `(work KiB, save KiB)`.
    fn battery_board(mapper: u8, prg_ram_units: u8, nes2: Option<(u8, u8)>) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = u8::from(mapper != 7);
        v[6] = mapper << 4 | 0x02;
        v[7] = mapper & 0xf0;
        v[8] = prg_ram_units;
        if let Some((work, save)) = nes2 {
            v[7] |= 0x08;
            v[10] = size_shift(work) | size_shift(save) << 4;
        }
        v.resize(16 + 2 * 0x4000 + usize::from(mapper != 7) * 0x2000, 0);
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    #[test]
    fn nrom_work_ram_is_8k_whatever_the_header_declares() {
        assert_eq!(board(0, 2, 1, None).prg_ram.len(), 8192, "no size declared");
        assert_eq!(
            battery_board(0, 3, None).prg_ram.len(),
            8192,
            "three units declared"
        );
        assert_eq!(
            battery_board(0, 0, Some((0, 0))).prg_ram.len(),
            8192,
            "NES 2.0 declares none"
        );
    }

    #[test]
    fn battery_window_follows_the_reference_boards() {
        // NROM, UxROM, CNROM, MMC3 and Namco 210 save all 8 KiB of work RAM; AxROM has
        // none, and nothing is saved without the battery flag.
        for mapper in [0, 2, 3, 4, 210] {
            let cart = battery_board(mapper, 0, None);
            assert_eq!(
                (cart.save_offset, cart.save_ram().len()),
                (0, 8192),
                "mapper {mapper}"
            );
        }
        assert!(battery_board(7, 0, None).save_ram().is_empty());
        assert!(board(0, 2, 1, None).save_ram().is_empty());

        // MMC1: plain iNES saves all 8 KiB; NES 2.0 keeps the declared save size
        // (8-32 KiB) at the end of work RAM and saves nothing without one.
        let cart = battery_board(1, 0, None);
        assert_eq!((cart.save_offset, cart.save_ram().len()), (0, 8192));
        // SOROM: the save half is the second 8 KiB bank, picked by CHR bank 0 bit 3.
        let mut cart = battery_board(1, 0, Some((8, 8)));
        assert_eq!(cart.prg_ram.len(), 16384);
        assert_eq!((cart.save_offset, cart.save_ram().len()), (8192, 8192));
        cart.cpu_write(0x6000, 0x11, 100);
        shift(&mut cart, 0xa000, 0x08);
        cart.cpu_write(0x6000, 0x42, 200);
        assert_eq!(
            cart.save_ram()[0],
            0x42,
            "the window is the bank the save bit selects"
        );
        assert_eq!(cart.prg_ram[0], 0x11, "the work half is outside the window");
        // SXROM: 8 KiB of work and 32 KiB of save clamp to the 32 KiB MMC1 maps.
        let cart = battery_board(1, 0, Some((8, 32)));
        assert_eq!(cart.prg_ram.len(), 32768);
        assert_eq!((cart.save_offset, cart.save_ram().len()), (0, 32768));
        let cart = battery_board(1, 0, Some((16, 0)));
        assert_eq!(cart.prg_ram.len(), 16384);
        assert!(cart.save_ram().is_empty(), "no declared save size");

        // MMC5: 64 KiB of work RAM saves its first 32 KiB; a NES 2.0 header
        // narrows the window to 8 KiB, to the declared save size, or to the
        // whole allocation once the declared size reaches it.
        let cart = battery_board(5, 0, None);
        assert_eq!((cart.save_offset, cart.save_ram().len()), (0, 32768));
        let cart = battery_board(5, 0, Some((8, 0)));
        assert_eq!(cart.prg_ram.len(), 8192);
        assert_eq!(cart.save_ram().len(), 8192);
        let cart = battery_board(5, 0, Some((8, 8)));
        assert_eq!(cart.prg_ram.len(), 16384);
        assert_eq!(cart.save_ram().len(), 8192);
        let cart = battery_board(5, 0, Some((32, 64)));
        assert_eq!(cart.prg_ram.len(), 65536);
        assert_eq!(cart.save_ram().len(), 65536, "clamped to the allocation");
    }

    #[test]
    fn cartridge_record_refuses_mmc5_slots_outside_their_images() {
        use crate::snapshot::{Pack, Reader, SnapshotError};
        let mut cart = board(5, 2, 1, None);
        let mut back = board(5, 2, 1, None);
        Pack::get(&mut back, &mut Reader::new(&cart.record())).unwrap();

        // `$6000-$7FFF` is work RAM page 0: tag 2 and eight offset bytes, right
        // before the layout and the 1 KiB of external RAM.
        let bytes = cart.record();
        let layout = cart.mmc5.layout.record();
        let slot = bytes.len() - 1024 - layout.len() - 9;
        assert_eq!(&bytes[slot..slot + 3], &[2, 0, 0]);
        let mut corrupt = bytes;
        corrupt[slot + 8] = 0xff;
        assert_eq!(
            Pack::get(&mut back, &mut Reader::new(&corrupt)),
            Err(SnapshotError::Value("slot"))
        );

        // A layout window past the PRG image is refused; the last one is not.
        cart.mmc5.layout[0] = Mmc5Slot::Rom(cart.prg.len());
        assert_eq!(
            Pack::get(&mut back, &mut Reader::new(&cart.record())),
            Err(SnapshotError::Value("slot"))
        );
        cart.mmc5.layout[0] = Mmc5Slot::Rom(cart.prg.len() - 0x2000);
        Pack::get(&mut back, &mut Reader::new(&cart.record())).unwrap();
        assert_eq!(back.mmc5.layout[0], Mmc5Slot::Rom(cart.prg.len() - 0x2000));
    }

    #[test]
    fn restored_mmc5_windows_use_the_backing_image_size() {
        use crate::snapshot::{Pack, Reader, SnapshotError};
        let mut cart = board(5, 8, 1, None);
        let mut back = cart.clone();
        let mut restore = |cart: &Cartridge| {
            let bytes = cart.record();
            back.get(&mut Reader::new(&bytes))
        };
        for slot in 0..4 {
            let original = cart.mmc5.layout[slot];
            cart.mmc5.layout[slot] = Mmc5Slot::Wram(cart.prg_ram.len());
            assert_eq!(restore(&cart), Err(SnapshotError::Value("slot")));
            cart.mmc5.layout[slot] = original;
        }
        cart.mmc5.slot6000 = Mmc5Slot::Rom(0);
        assert_eq!(restore(&cart), Err(SnapshotError::Value("slot")));

        let mut small = board(5, 2, 1, None);
        let mut restored = small.clone();
        small.cpu_write(0x5100, 3, 0);
        small.cpu_write(0x5114, 7, 1);
        small.prg_ram[0xffff] = 0x42;
        let bytes = small.record();
        restored.get(&mut Reader::new(&bytes)).unwrap();
        assert_eq!(restored.cpu_read(0x9fff), 0x42);
        assert!(restored.code_window(0x8000).is_empty());
    }

    /// MMC3 image: 8 KiB PRG bank `b` reads `b * 0x11` and 1 KiB CHR bank `b`
    /// reads `b`, with the header's mirroring (`vertical` for vertical).
    fn mmc3(prg_banks: u8, vertical: bool) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks / 2;
        v[5] = 16;
        v[6] = 0x40 | u8::from(vertical);
        let prg = prg_banks as usize * 0x2000;
        v.resize(16 + prg + 128 * 1024, 0);
        for b in 0..prg_banks as usize {
            v[16 + b * 0x2000..16 + (b + 1) * 0x2000].fill((b * 0x11) as u8);
        }
        for b in 0..128usize {
            let base = 16 + prg + b * 0x400;
            v[base..base + 0x400].fill(b as u8);
        }
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    #[test]
    fn invalid_mapper_records_are_rejected_before_rebuilding_the_fast_pages() {
        use crate::snapshot::{Pack, Reader, SnapshotError};
        let mut cart = board(5, 2, 1, None);
        let refuse = |cart: &Cartridge| {
            let mut back = cart.clone();
            let bytes = cart.record();
            assert!(matches!(
                back.get(&mut Reader::new(&bytes)),
                Err(SnapshotError::Value(_))
            ));
        };
        // These offsets are in bounds but contradict the register file.
        cart.mmc5.layout[3] = Mmc5Slot::Wram(0);
        refuse(&cart);
        cart.mmc5.layout[3] = Mmc5Slot::Rom(1);
        refuse(&cart);
        let mut cart = mmc1(2, 4, 8);
        let mut bytes = cart.record();
        // v1: latch (u64), four registers and serial buffer, then bit count.
        bytes[cart.prg_ram.len() + 8 + 4 + 1] = 8;
        assert_eq!(
            cart.get(&mut Reader::new(&bytes)),
            Err(SnapshotError::Value("MMC1 serial register"))
        );
    }

    #[test]
    fn oversized_hand_built_ram_cannot_overflow_or_allocate_unbounded_memory() {
        let mut v = vec![0; 16 + 0x4000];
        v[..8].copy_from_slice(b"NES\x1a\x01\x00\x52\x08");
        let mut rom = parse(&v).unwrap();
        rom.prg_ram = usize::MAX;
        rom.prg_ram_save = 8192;
        assert!(Cartridge::new(&rom).is_err());
        rom.prg_ram = 0;
        rom.chr_ram = usize::MAX;
        assert!(Cartridge::new(&rom).is_err());
    }
}
