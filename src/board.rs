//! Cartridge mapping for the CPU and PPU buses.
//!
//! Seven boards are supported. NROM (mapper 0) is fixed: PRG ROM at `$8000-$FFFF`
//! (16 KiB images mirror), 8 KiB of PRG RAM at `$6000-$7FFF`, and CHR ROM or
//! CHR RAM at PPU `$0000-$1FFF`. Three latch boards take the last byte written
//! through them as a bank latch (reset keeps it; only a power cycle clears it):
//! UxROM (mapper 2) switches 16 KiB at `$8000-$BFFF` from writes to
//! `$8000-$FFFF` and fixes the last bank at `$C000-$FFFF`; CNROM (mapper 3)
//! switches the 8 KiB CHR bank from the same range and maps its PRG like NROM;
//! AxROM (mapper 7) switches 32 KiB at `$8000-$FFFF` and the single-screen
//! nametable (latch bit 4) from any write to `$4020-$FFFF`. UxROM and CNROM
//! always carry 8 KiB of PRG RAM, AxROM 8 KiB of CHR RAM; NES 2.0 submapper 2
//! on UxROM and CNROM makes the latch the written value ANDed with the ROM byte
//! it lands on. Work RAM sizes follow the reference boards, not the header's
//! RAM size byte: the latch boards and MMC3 always carry 8 KiB, NROM 8 KiB,
//! and MMC1 and MMC5 take a NES 2.0 header's word.
//!
//! The header's battery flag selects the save window of work RAM
//! ([`Cartridge::save_ram`]): all of it on NROM, UxROM, CNROM, MMC3 and
//! plain-iNES MMC1; the declared save size (8-32 KiB) at the end of MMC1's
//! work RAM; and on MMC5 the declared size clamped to the allocation, or its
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
//! tables do not both come from `$1000`. Reset restores the registers; power-on
//! and reset both start with the identity CHR layout and the header mirroring.
//!
//! MMC5 (mapper 5) maps eight 1 KiB CHR banks for sprites (`$5120-$5127`) and
//! four for the background (`$5128-$512B`) at a size `$5101` picks; with 8x8
//! sprites the background fetches from the sprite set until a background
//! register is written, and from its own set afterwards. `$5100` picks the PRG
//! layout, whose slots take ROM (bit 7 set) or one of eight 8 KiB work RAM
//! banks; work RAM writes need `$5102`/`$5103` = 2 and 1. `$5105` maps each
//! nametable slot to either kilobyte of nametable RAM, to the external RAM at
//! `$5C00-$5FFF`, or to a fill page of the tile and attribute `$5106`/`$5107`
//! name. A scanline counter (`$5203` target, `$5204` enable and status) clocks
//! at the start of each rendered line. The sprite mode of `$5200` and the
//! ExRAM attribute modes of `$5104` are stored but render like mode 0.

use crate::rom::{Mirroring, Rom};
use crate::snapshot::snapshot_record;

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

snapshot_record!(Mmc1 {
    regs,
    buffer,
    shift,
    lreset
});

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

/// MMC3 register state.
#[derive(Clone, Debug)]
struct Mmc3 {
    /// Bank select register (`$8000`): register index, PRG mode bit 6, CHR mode bit 7.
    cmd: u8,
    /// The eight bank registers (`$8001` writes); power-on values.
    regs: [u8; 8],
    /// Last `$A000` write (bit 0 picks the mirroring) and `$A001` write.
    a000: u8,
    a001: u8,
    /// Scanline counter and its reload value; whether a reload is pending.
    count: u8,
    latch: u8,
    reload: bool,
    /// Whether the counter raises the IRQ line, and whether it is raised.
    irq_enable: bool,
    irq: bool,
}

snapshot_record!(Mmc3 {
    cmd,
    regs,
    a000,
    a001,
    count,
    latch,
    reload,
    irq_enable,
    irq
});

impl Mmc3 {
    /// Register state after power-on, like the reference's.
    const fn power() -> Self {
        Self {
            cmd: 0,
            regs: [0, 2, 4, 5, 6, 7, 0, 1],
            a000: 0,
            a001: 0,
            count: 0,
            latch: 0,
            reload: false,
            irq_enable: false,
            irq: false,
        }
    }

    /// Registers a reset pulse restores (the mirroring latch, the pending
    /// reload and the IRQ line stay).
    const fn reset(&mut self) {
        self.cmd = 0;
        self.regs = [0, 2, 4, 5, 6, 7, 0, 1];
        self.count = 0;
        self.latch = 0;
        self.irq_enable = false;
    }
}

/// What one 8 KiB CPU slot shows under MMC5: PRG ROM at a byte offset, work
/// RAM at a byte offset, or nothing (reads are open bus).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mmc5Slot {
    Rom(usize),
    Wram(usize),
    Open,
}

/// MMC5 register state.
#[derive(Clone, Debug)]
struct Mmc5 {
    /// PRG bank registers (`$5114-$5117`); bit 7 set selects ROM, clear work RAM.
    prg: [u8; 4],
    /// CHR bank registers: the sprite set (`$5120-$5127`) and the background
    /// set (`$5128-$512B`), with `$5130` bits 0-1 as bits 8-9.
    chr_a: [u16; 8],
    chr_b: [u16; 4],
    chr_high: u8,
    /// The last CHR register written was a background one; with 8x8 sprites
    /// the background then fetches from its own set instead of the sprite set.
    chr_b_mode: bool,
    /// The CPU's pattern window (`$2007`) shows the sprite set rather than the
    /// background set: the one mapped last.
    cpu_chr_a: bool,
    /// PRG and CHR bank sizes (`$5100`, `$5101`) and the ExRAM mode (`$5104`).
    prg_mode: u8,
    chr_size: u8,
    chr_mode: u8,
    /// Nametable arrangement (`$5105`) and the fill-mode tile and attribute
    /// (`$5106`, `$5107`).
    nt: u8,
    nt_fill: u8,
    at_fill: u8,
    /// Work RAM bank at `$6000` (`$5113`) and the write protect registers
    /// (`$5102`, `$5103`).
    wram_page: u8,
    wram_mask: [u8; 2],
    /// Scanline IRQ: the target line (`$5203`), enable (`$5204`), the status
    /// flags ($5204), the line counter, and whether the CPU line is asserted.
    irq_scanline: u8,
    irq_enable: u8,
    irq_r: u8,
    line_counter: u8,
    irq_line: bool,
    /// Multiplicands (`$5205`, `$5206`).
    mul: [u8; 2],
    /// Sprite mode registers (`$5200-$5202`), kept but not rendered.
    sp_mode: u8,
    sp_scroll: u8,
    sp_page: u8,
    /// What the slots at `$6000` and `$8000-$FFFF` show.
    slot6000: Mmc5Slot,
    layout: [Mmc5Slot; 4],
}

snapshot_record!(Mmc5 {
    prg,
    chr_a,
    chr_b,
    chr_high,
    chr_b_mode,
    cpu_chr_a,
    prg_mode,
    chr_size,
    chr_mode,
    nt,
    nt_fill,
    at_fill,
    wram_page,
    wram_mask,
    irq_scanline,
    irq_enable,
    irq_r,
    line_counter,
    irq_line,
    mul,
    sp_mode,
    sp_scroll,
    sp_page,
    slot6000,
    layout
});

impl Mmc5 {
    /// Register state after power-on, with the layout derived for a PRG image
    /// of `prg_len` bytes and `banks` 8 KiB banks of work RAM.
    fn power(prg_len: usize, banks: usize) -> Self {
        let mut m = Self {
            prg: [0xff; 4],
            chr_a: [0xffff; 8],
            chr_b: [0xffff; 4],
            chr_high: 0,
            chr_b_mode: false,
            cpu_chr_a: true,
            prg_mode: 3,
            chr_size: 3,
            chr_mode: 0,
            nt: 0xff,
            nt_fill: 0xff,
            at_fill: 0xff,
            wram_page: 0,
            wram_mask: [0xff; 2],
            irq_scanline: 0,
            irq_enable: 0,
            irq_r: 0,
            line_counter: 0,
            irq_line: false,
            mul: [0; 2],
            sp_mode: 0,
            sp_scroll: 0,
            sp_page: 0,
            slot6000: Mmc5Slot::Open,
            layout: [Mmc5Slot::Open; 4],
        };
        m.slot6000 = Self::wram_slot(0, banks);
        m.sync_prg(prg_len, banks);
        m
    }

    /// The work RAM byte offset register value `v` selects on a cartridge with
    /// `banks` 8 KiB banks of it, or nothing when it has none or the register
    /// does not reach a bank. Sizes the reference's table does not know (3, 5,
    /// 6 or 7 banks) leave every register on the first bank.
    fn wram_slot(v: u8, banks: usize) -> Mmc5Slot {
        let bank = match banks {
            0 => None,
            1 => (v & 7 < 4).then_some(0),
            2 => Some(usize::from((v >> 2) & 1)),
            4 => (v & 7 < 4).then_some(usize::from(v & 3)),
            8 => Some(usize::from(v & 7)),
            _ => Some(0),
        };
        bank.map_or(Mmc5Slot::Open, |b| Mmc5Slot::Wram(b * 0x2000))
    }

    /// Rebuild the `$6000` slot and the `$8000-$FFFF` layout from the PRG mode,
    /// bank and work RAM page registers; PRG banks mask to the image, and an
    /// image under 32 KiB mirrors across the whole range.
    fn sync_prg(&mut self, prg_len: usize, banks: usize) {
        self.slot6000 = Self::wram_slot(self.wram_page & 7, banks);
        let mask8 = (prg_len >> 13).wrapping_sub(1);
        let mask16 = (prg_len >> 14).wrapping_sub(1);
        let mask32 = (prg_len >> 15).max(1) - 1;
        let mirror = prg_len - 1;
        let rom8 = |b: u8| Mmc5Slot::Rom((usize::from(b & 0x7f) & mask8) << 13);
        let rom16 = |b: u8| Mmc5Slot::Rom((usize::from(b & 0x7f) >> 1 & mask16) << 14);
        let wram = |b: u8| Self::wram_slot(b, banks);
        let [_, b1, b2, b3] = self.prg;
        let l = &mut self.layout;
        match self.prg_mode & 3 {
            0 => {
                let base = usize::from(b1 & 0x7f) >> 2 & mask32;
                for (s, slot) in l.iter_mut().enumerate() {
                    *slot = Mmc5Slot::Rom((base << 15 | s << 13) & mirror);
                }
            }
            1 => {
                if b1 & 0x80 != 0 {
                    let base = rom16(b1);
                    l[1] = Mmc5Slot::Rom(base.rom_offset() + 0x2000);
                    l[0] = base;
                } else {
                    l[0] = wram(b1 & 6);
                    l[1] = wram(b1 & 6 | 1);
                }
                l[2] = rom16(b3);
                l[3] = Mmc5Slot::Rom(l[2].rom_offset() + 0x2000);
            }
            2 => {
                if b1 & 0x80 != 0 {
                    l[0] = rom16(b1);
                    l[1] = Mmc5Slot::Rom(l[0].rom_offset() + 0x2000);
                } else {
                    l[0] = wram(b1 & 6);
                    l[1] = wram(b1 & 6 | 1);
                }
                l[2] = if b2 & 0x80 != 0 {
                    rom8(b2)
                } else {
                    wram(b2 & 7)
                };
                l[3] = rom8(b3);
            }
            _ => {
                for (slot, reg) in l.iter_mut().zip(self.prg).take(3) {
                    *slot = if reg & 0x80 != 0 {
                        rom8(reg)
                    } else {
                        wram(reg & 7)
                    };
                }
                l[3] = rom8(b3);
            }
        }
    }
}

impl Mmc5Slot {
    /// The byte offset into PRG ROM that a ROM slot shows (0 for other slots).
    fn rom_offset(self) -> usize {
        match self {
            Self::Rom(o) => o,
            _ => 0,
        }
    }
}

/// Work RAM a NES 2.0 header declares for MMC1 and MMC5: the work and save
/// sizes together, in whole KiB between 8 and `max_kib`; none when unset.
fn nes2_wram(rom: &Rom, max_kib: usize) -> usize {
    match (rom.prg_ram + rom.prg_ram_save) / 1024 {
        0 => 0,
        n => n.clamp(8, max_kib) * 1024,
    }
}

/// Where the battery-backed window of `prg_ram` starts and how long it is,
/// following the reference boards; empty when the header has no battery.
fn save_window(rom: &Rom, prg_ram: usize) -> (usize, usize) {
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
                32 * 1024
            },
        ),
        // NROM, UxROM, CNROM and MMC3 save all of their work RAM.
        0 | 2..=4 => (0, prg_ram),
        // MMC1 on plain iNES has nothing declared to keep apart.
        1 => (0, prg_ram),
        _ => (0, 0),
    }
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
    prg: Vec<u8>,
    chr: Vec<u8>,
    prg_ram: Vec<u8>,
    /// Start and length of the battery-backed window of `prg_ram`.
    save_offset: usize,
    save_len: usize,
    chr_ram: Vec<u8>,
    mapper: u16,
    /// NES 2.0 submapper (zero for plain iNES).
    submapper: u8,
    /// Mirroring fixed by the header; AxROM, MMC1 and MMC3 replace it at runtime.
    header_mirroring: Mirroring,
    /// Bank latch written through UxROM, CNROM and AxROM.
    latch: usize,
    /// MMC1 registers; only read for mapper 1.
    mmc1: Mmc1,
    /// MMC3 registers; only read for mapper 4.
    mmc3: Mmc3,
    /// MMC5 registers; only read for mapper 5.
    mmc5: Mmc5,
    /// MMC5 external RAM (`$5C00-$5FFF`), also reachable as nametable memory.
    ex_ram: [u8; 1024],
    /// ROM and the CPU drive the bus together, so a latch write is the written
    /// value ANDed with the ROM byte it lands on (UxROM and CNROM, submapper 2).
    bus_conflicts: bool,
}

/// MMC5 slots are byte offsets into the PRG and work RAM images; a record
/// that names a window outside them is refused before any slot is used.
impl crate::snapshot::Pack for Cartridge {
    fn put(&self, w: &mut crate::snapshot::Writer) {
        crate::snapshot::Pack::put(&self.prg_ram, w);
        crate::snapshot::Pack::put(&self.chr_ram, w);
        crate::snapshot::Pack::put(&self.latch, w);
        crate::snapshot::Pack::put(&self.mmc1, w);
        crate::snapshot::Pack::put(&self.mmc3, w);
        crate::snapshot::Pack::put(&self.mmc5, w);
        crate::snapshot::Pack::put(&self.ex_ram, w);
    }

    fn get(&mut self, r: &mut crate::snapshot::Reader) -> crate::snapshot::Result<()> {
        crate::snapshot::Pack::get(&mut self.prg_ram, r)?;
        crate::snapshot::Pack::get(&mut self.chr_ram, r)?;
        crate::snapshot::Pack::get(&mut self.latch, r)?;
        crate::snapshot::Pack::get(&mut self.mmc1, r)?;
        crate::snapshot::Pack::get(&mut self.mmc3, r)?;
        crate::snapshot::Pack::get(&mut self.mmc5, r)?;
        crate::snapshot::Pack::get(&mut self.ex_ram, r)?;
        let window = |slot: Mmc5Slot| {
            let (offset, len) = match slot {
                Mmc5Slot::Open => return true,
                Mmc5Slot::Rom(o) => (o, self.prg.len()),
                Mmc5Slot::Wram(o) => (o, self.prg_ram.len()),
            };
            offset.checked_add(0x2000).is_some_and(|end| end <= len)
        };
        if !matches!(self.mmc5.slot6000, Mmc5Slot::Rom(_))
            && window(self.mmc5.slot6000)
            && self.mmc5.layout.into_iter().all(window)
        {
            self.rows.invalidate();
            self.sync_banks();
            Ok(())
        } else {
            Err(crate::snapshot::SnapshotError::Value("slot"))
        }
    }
}

impl Cartridge {
    /// Build the mapper state for a parsed ROM, rejecting unsupported boards.
    ///
    /// # Errors
    /// Returns [`crate::rom::RomError::UnsupportedMapper`] for any mapper other
    /// than NROM (0), MMC1 (1), UxROM (2), CNROM (3), MMC3 (4), MMC5 (5) and
    /// AxROM (7),
    /// [`crate::rom::RomError::BadPrgSize`] for a `Rom` built by hand with
    /// empty or non-power-of-two PRG, and [`crate::rom::RomError::BadChrSize`]
    /// for CHR ROM that is not a multiple of 8 KiB.
    pub fn new(rom: &Rom) -> Result<Self, crate::rom::RomError> {
        if !matches!(rom.mapper, 0 | 1 | 2 | 3 | 4 | 5 | 7) {
            return Err(crate::rom::RomError::UnsupportedMapper(rom.mapper));
        }
        if rom.prg.len() < 0x4000 || !rom.prg.len().is_power_of_two() {
            return Err(crate::rom::RomError::BadPrgSize);
        }
        if !rom.chr.is_empty() && !rom.chr.len().is_multiple_of(0x2000) {
            return Err(crate::rom::RomError::BadChrSize);
        }
        let prg_ram = match rom.mapper {
            7 => 0,
            // MMC1 takes the header's word in NES 2.0 (8-32 KiB); 8 KiB otherwise.
            1 if rom.nes2 => nes2_wram(rom, 32),
            // MMC5 carries 64 KiB, or what a NES 2.0 header declares (8-64 KiB).
            5 if rom.nes2 => nes2_wram(rom, 64),
            5 => 64 * 1024,
            // NROM, UxROM, CNROM and MMC3 always carry 8 KiB of work RAM.
            _ => 8 * 1024,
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
        let (save_offset, save_len) = save_window(rom, prg_ram);
        let mut cart = Self {
            rows: crate::ppu::Rows::new(),
            prg_base: [0; 4],
            chr_base: [0; 8],
            sprite_base: [0; 8],
            nt_base: [0; 4],
            prg: rom.prg.clone(),
            chr: rom.chr.clone(),
            prg_ram: vec![0u8; prg_ram],
            save_offset,
            save_len,
            chr_ram,
            mapper: rom.mapper,
            submapper: rom.submapper,
            header_mirroring: rom.mirroring,
            latch: 0,
            mmc1: Mmc1::power(),
            // MMC3 starts on the header's mirroring: $A000 bit 0 set means horizontal.
            mmc3: Mmc3 {
                a000: u8::from(!matches!(rom.mirroring, Mirroring::Vertical)),
                ..Mmc3::power()
            },
            mmc5: Mmc5::power(rom.prg.len(), prg_ram >> 13),
            ex_ram: [0; 1024],
            bus_conflicts: matches!(rom.mapper, 2 | 3) && rom.nes2 && rom.submapper == 2,
        };
        cart.sync_banks();
        Ok(cart)
    }

    /// The battery-backed window of work RAM, empty for a header without a
    /// battery; the module documentation lists the window per board.
    pub fn save_ram(&self) -> &[u8] {
        &self.prg_ram[self.save_offset..self.save_offset + self.save_len]
    }

    pub(crate) fn save_ram_mut(&mut self) -> &mut [u8] {
        &mut self.prg_ram[self.save_offset..self.save_offset + self.save_len]
    }

    /// Reset the mapper state: MMC3 restores its registers (the reference
    /// does so on a reset pulse); every other board, MMC5 included, only
    /// re-latches on a power cycle, so its state persists across reset.
    pub fn reset(&mut self) {
        if self.mapper == 4 {
            self.mmc3.reset();
            self.sync_banks();
        }
    }

    /// Whether a CPU write of `value` at CPU cycle `ts` changes the mapping.
    /// The reference's board sync flushes the current scanline before applying
    /// it, so the tiles already reached keep the old mapping.
    pub fn write_catches_up(&self, addr: u16, value: u8, ts: u64) -> bool {
        match self.mapper {
            1 => addr >= 0x8000 && self.mmc1.syncs(value, ts),
            2 | 3 => addr >= 0x8000,
            // MMC3 only re-syncs the PRG or CHR layout when the mode bits change.
            4 => match addr & 0xe001 {
                0x8000 => (value ^ self.mmc3.cmd) & 0xc0 != 0,
                0x8001 | 0xa000 => true,
                _ => false,
            },
            // MMC5 re-maps CHR through the reference's line-aware helpers, so
            // only CHR register writes catch the line up.
            5 => matches!(addr, 0x5101 | 0x5120..=0x512b),
            7 => addr >= 0x4020,
            _ => false,
        }
    }

    /// Whether the cartridge follows the line as it renders: the reference
    /// brings the line up to date on every PPU register read for MMC5.
    pub(crate) fn watches_line(&self) -> bool {
        self.mapper == 5
    }

    /// The start of rendered line `scanline` (240 for the pre-render line):
    /// MMC5 clocks its scanline counter here while rendering is on.
    pub(crate) fn line_start_hook(&mut self, scanline: usize) {
        if self.mapper != 5 {
            return;
        }
        let m = &mut self.mmc5;
        if scanline >= 240 {
            m.irq_r &= 0x3f;
            m.line_counter = 0;
            m.irq_line = false;
        } else if m.irq_r & 0x40 == 0 {
            m.irq_r = (m.irq_r | 0x40) & !0x80;
            m.line_counter = 0;
            m.irq_line = false;
        } else {
            m.line_counter = m.line_counter.wrapping_add(1);
            if m.line_counter == m.irq_scanline {
                m.irq_r |= 0x80;
                if m.irq_enable & 0x80 != 0 {
                    m.irq_line = true;
                }
            }
        }
    }

    /// The reference's hblank IRQ hook point on a rendered line: MMC3 clocks
    /// its scanline counter here.
    pub(crate) fn scanline_hook(&mut self) {
        if self.mapper != 4 {
            return;
        }
        let m = &mut self.mmc3;
        if m.count == 0 || m.reload {
            m.count = m.latch;
            m.reload = false;
        } else {
            m.count -= 1;
        }
        if m.count == 0 && m.irq_enable {
            m.irq = true;
        }
    }

    /// Whether the cartridge holds the CPU's IRQ line low.
    pub(crate) fn irq_level(&self) -> bool {
        match self.mapper {
            4 => self.mmc3.irq,
            5 => self.mmc5.irq_line,
            _ => false,
        }
    }

    /// Read a mapper register with side effects (`addr` is `$4020-$5FFF`):
    /// MMC5's scanline IRQ status, product and external RAM. `None` leaves the
    /// read open bus.
    pub fn register_read(&mut self, addr: u16) -> Option<u8> {
        if self.mapper != 5 {
            return None;
        }
        let m = &mut self.mmc5;
        match addr {
            0x5204 => {
                m.irq_line = false;
                let x = m.irq_r;
                m.irq_r &= 0x40;
                Some(x)
            }
            0x5205 => Some(m.mul[0].wrapping_mul(m.mul[1])),
            0x5206 => Some(((u16::from(m.mul[0]) * u16::from(m.mul[1])) >> 8) as u8),
            0x5c00..=0x5fff => Some(self.ex_ram[addr as usize & 0x3ff]),
            _ => None,
        }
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
            4 if self.mmc3.a000 & 1 != 0 => Mirroring::Horizontal,
            4 => Mirroring::Vertical,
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

    /// What MMC5 shows the CPU at `addr` (`$6000-$FFFF`).
    fn mmc5_slot(&self, addr: u16) -> Mmc5Slot {
        if addr < 0x8000 {
            self.mmc5.slot6000
        } else {
            self.mmc5.layout[(addr as usize >> 13) & 3]
        }
    }

    /// The byte MMC5 shows the CPU at `addr` (without read side effects), or
    /// 0 where nothing is mapped.
    fn mmc5_cpu_read(&self, addr: u16) -> u8 {
        let product = u16::from(self.mmc5.mul[0]) * u16::from(self.mmc5.mul[1]);
        match addr {
            0x5204 => self.mmc5.irq_r,
            0x5205 => product as u8,
            0x5206 => (product >> 8) as u8,
            0x5c00..=0x5fff => self.ex_ram[addr as usize & 0x3ff],
            0x6000..=0xffff => match self.mmc5_slot(addr) {
                Mmc5Slot::Rom(o) => self.prg[o + (addr as usize & 0x1fff)],
                Mmc5Slot::Wram(o) => self.prg_ram[o + (addr as usize & 0x1fff)],
                Mmc5Slot::Open => 0,
            },
            _ => 0,
        }
    }

    /// Whether MMC5 work RAM accepts writes: `$5102` bits 1-0 and `$5103`
    /// bits 1-0 must read `10` and `01`.
    fn mmc5_wram_writable(&self) -> bool {
        let [a, b] = self.mmc5.wram_mask;
        (a & 3) | (b & 3) << 2 == 6
    }

    /// Take an MMC5 write at or above `$4020` (the expansion sound registers
    /// `$5000-$5015` go to the APU instead).
    fn mmc5_write(&mut self, addr: u16, value: u8) {
        let m = &mut self.mmc5;
        match addr {
            0x5100 => {
                m.prg_mode = value;
                self.mmc5_sync_prg();
            }
            0x5101 => {
                m.chr_size = value;
                m.cpu_chr_a = !m.chr_b_mode;
            }
            0x5102 => m.wram_mask[0] = value,
            0x5103 => m.wram_mask[1] = value,
            0x5104 => m.chr_mode = value,
            0x5105 => m.nt = value,
            0x5106 => m.nt_fill = value,
            0x5107 => m.at_fill = value,
            0x5113 => {
                m.wram_page = value;
                m.slot6000 = Mmc5::wram_slot(value & 7, self.prg_ram.len() >> 13);
            }
            0x5114..=0x5117 => {
                m.prg[addr as usize & 3] = value;
                self.mmc5_sync_prg();
            }
            0x5120..=0x5127 => {
                m.chr_b_mode = false;
                let i = addr as usize & 7;
                m.chr_a[i] = u16::from(value) | (u16::from(m.chr_high & 3) << 8);
                m.cpu_chr_a = true;
            }
            0x5128..=0x512b => {
                m.chr_b_mode = true;
                let i = addr as usize & 3;
                m.chr_b[i] = u16::from(value) | (u16::from(m.chr_high & 3) << 8);
                m.cpu_chr_a = false;
            }
            0x5130 => m.chr_high = value,
            0x5200 => m.sp_mode = value,
            0x5201 => m.sp_scroll = (value >> 3) & 0x1f,
            0x5202 => m.sp_page = value & 0x3f,
            0x5203 => {
                m.irq_line = false;
                m.irq_scanline = value;
            }
            0x5204 => {
                m.irq_line = false;
                m.irq_enable = value & 0x80;
            }
            0x5205 => m.mul[0] = value,
            0x5206 => m.mul[1] = value,
            0x5c00..=0x5fff => {
                if m.chr_mode & 3 != 3 {
                    self.ex_ram[addr as usize & 0x3ff] = value;
                }
            }
            0x6000..=0xffff => {
                // ROM slots ignore writes; work RAM takes them once enabled.
                let slot = self.mmc5_slot(addr);
                let Mmc5Slot::Wram(o) = slot else {
                    return;
                };
                if self.mmc5_wram_writable() {
                    self.prg_ram[o + (addr as usize & 0x1fff)] = value;
                }
            }
            _ => {}
        }
    }

    /// Derive the MMC5 CPU layout from the PRG registers.
    fn mmc5_sync_prg(&mut self) {
        self.mmc5.sync_prg(self.prg.len(), self.prg_ram.len() >> 13);
    }

    /// The CHR bank (and its size in bytes) MMC5's sprite registers show at
    /// PPU `addr`: one 8 KiB, 4 KiB, 2 KiB or 1 KiB bank from registers 7, 3
    /// and 7, 1/3/5/7 or 0-7 as `$5101` picks.
    fn mmc5_chr_a(&self, addr: u16) -> (usize, usize) {
        let a = self.mmc5.chr_a;
        let half = usize::from(addr & 0x1000 != 0);
        match self.mmc5.chr_size & 3 {
            0 => (usize::from(a[7]), 0x2000),
            1 => (usize::from(a[3 | half << 2]), 0x1000),
            2 => (usize::from(a[((addr >> 11) as usize & 3) << 1 | 1]), 0x800),
            _ => (usize::from(a[(addr >> 10) as usize & 7]), 0x400),
        }
    }

    /// The CHR bank (and its size) MMC5's background registers show at PPU
    /// `addr`, from registers 3, 3, 1/3/1/3 or 0-3.
    fn mmc5_chr_b(&self, addr: u16) -> (usize, usize) {
        let b = self.mmc5.chr_b;
        match self.mmc5.chr_size & 3 {
            0 => (usize::from(b[3]), 0x2000),
            1 => (usize::from(b[3]), 0x1000),
            2 => (usize::from(b[((addr >> 11) as usize & 1) << 1 | 1]), 0x800),
            _ => (usize::from(b[(addr >> 10) as usize & 3]), 0x400),
        }
    }

    /// The CHR bank the CPU's pattern window shows under MMC5.
    fn mmc5_chr_cpu(&self, addr: u16) -> (usize, usize) {
        if self.mmc5.cpu_chr_a {
            self.mmc5_chr_a(addr)
        } else {
            self.mmc5_chr_b(addr)
        }
    }

    /// Read a nametable byte at PPU `addr` (`$2000-$3EFF`): MMC5 picks per
    /// slot between either kilobyte of VRAM, its external RAM and the fill
    /// page; every other board follows the header's mirroring.
    #[inline]
    pub fn nametable_read(&self, addr: u16, vram: &[u8]) -> u8 {
        if self.mapper == 5 {
            let within = addr as usize & 0x3ff;
            return match self.mmc5.nt >> ((addr as usize >> 9) & 6) & 3 {
                0 => vram[within],
                1 => vram[0x400 + within],
                2 => self.ex_ram[within],
                _ => self.mmc5_fill(within),
            };
        }
        let base = self.nt_base[(addr as usize >> 10) & 3];
        vram[base | (addr as usize & 0x3ff)]
    }

    /// The fill page byte at `within` (`$0000-$03FF`): the tile number, then
    /// the attribute value in every 2-bit group.
    fn mmc5_fill(&self, within: usize) -> u8 {
        if within < 0x3c0 {
            self.mmc5.nt_fill
        } else {
            self.mmc5.at_fill
                | self.mmc5.at_fill << 2
                | self.mmc5.at_fill << 4
                | self.mmc5.at_fill << 6
        }
    }

    /// Write a nametable byte at PPU `addr`; MMC5's fill page rejects writes.
    pub fn nametable_write(&mut self, addr: u16, value: u8, vram: &mut [u8]) {
        if self.mapper == 5 {
            let within = addr as usize & 0x3ff;
            match self.mmc5.nt >> ((addr as usize >> 9) & 6) & 3 {
                0 => vram[within] = value,
                1 => vram[0x400 + within] = value,
                2 => self.ex_ram[within] = value,
                _ => {}
            }
            return;
        }
        let off = self.nametable_offset(addr, vram.len());
        vram[off & 0x7ff] = value;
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

    /// The 8 KiB PRG bank MMC3 shows at `addr` (`$8000-$FFFF`): the bank
    /// register the bank select's PRG mode bit places there, the second-last
    /// bank opposite it, and the last bank at `$E000`. Banks mask to the image.
    fn mmc3_prg_bank(&self, addr: u16) -> usize {
        let regs = &self.mmc3.regs;
        let mode = self.mmc3.cmd & 0x40 != 0;
        let bank = match (addr & 0xe000, mode) {
            (0x8000, false) | (0xc000, true) => regs[6],
            (0x8000, true) | (0xc000, false) => 0x7e,
            (0xa000, _) => regs[7],
            _ => 0x7f,
        };
        usize::from(bank & 0x7f) & (self.prg.len() >> 13).wrapping_sub(1) & 0x3f
    }

    /// The 1 KiB CHR bank MMC3 shows at PPU `addr` (`$0000-$1FFF`): bank
    /// registers 0 and 1 each cover a 2 KiB pair, 2 to 5 single banks, and the
    /// bank select's CHR mode bit swaps the pairs with the four singles.
    fn mmc3_chr_bank(&self, addr: u16) -> usize {
        let regs = self.mmc3.regs;
        let swap = usize::from(self.mmc3.cmd & 0x80 != 0) << 12;
        let bank = match (addr as usize ^ swap) & 0x1c00 {
            0x0000 => regs[0] & !1,
            0x0400 => regs[0] | 1,
            0x0800 => regs[1] & !1,
            0x0c00 => regs[1] | 1,
            0x1000 => regs[2],
            0x1400 => regs[3],
            0x1800 => regs[4],
            _ => regs[5],
        };
        usize::from(bank) & (self.chr_image().len() >> 10).wrapping_sub(1) & 0xff
    }

    /// The CHR image: ROM, or RAM when there is none.
    pub(crate) fn chr_image(&self) -> &[u8] {
        if self.chr.is_empty() {
            &self.chr_ram
        } else {
            &self.chr
        }
    }

    /// Read from the CPU bus at `$6000-$FFFF`. Bank numbers wrap to the image
    /// size, so 16 KiB NROM and CNROM images mirror and AxROM banks mask to the
    /// latch bits that exist.
    pub fn cpu_read(&self, addr: u16) -> u8 {
        if self.mapper == 5 {
            return self.mmc5_cpu_read(addr);
        }
        if addr < 0x8000 {
            return self.prg_ram_read(addr);
        }
        self.read_prg(addr).unwrap_or(0)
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
        // MMC5 ExRAM and fill pages aren't described by the console's VRAM.
        self.mapper != 5 || self.mmc5.nt & 0xaa == 0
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

    fn sync_banks(&mut self) {
        let len = self.chr_image().len();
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
        self.chr_base = std::array::from_fn(|i| {
            let addr = i as u16 * 0x400;
            let (bank, size) = self.chr_bank(addr);
            chr_offset(bank, size, addr, len)
        });
    }

    fn prg_offset(&self, addr: u16) -> usize {
        let half = (addr & 0x3fff) as usize;
        (match self.mapper {
            1 => self.mmc1_prg_bank(addr) * 0x4000 + half,
            4 => self.mmc3_prg_bank(addr) * 0x2000 + (addr & 0x1fff) as usize,
            2 if addr < 0xc000 => self.latch.wrapping_mul(0x4000) + half,
            2 => self.prg.len() - 0x4000 + half,
            7 => (self.latch & 0x0f) * 0x8000 + (addr & 0x7fff) as usize,
            _ => (addr & 0x7fff) as usize,
        }) & (self.prg.len() - 1)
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
        if (0x6000..0x8000).contains(&addr) && self.cpu_mapped(addr) {
            self.prg_ram_write(addr, value);
        }
        let remap = self.write_catches_up(addr, value, ts);
        match self.mapper {
            1 if addr >= 0x8000 => self.mmc1.write(addr, value, ts),
            2 | 3 if addr >= 0x8000 => self.latch = self.latched(addr, value),
            4 if addr >= 0x8000 => self.mmc3_write(addr, value),
            7 if addr >= 0x4020 => self.latch = self.latched(addr, value),
            _ => {}
        }
        if remap {
            self.sync_banks();
        }
    }

    /// Take an MMC3 register write; the address parity selects the register.
    fn mmc3_write(&mut self, addr: u16, value: u8) {
        let m = &mut self.mmc3;
        match addr & 0xe001 {
            0x8000 => m.cmd = value,
            0x8001 => m.regs[(m.cmd & 7) as usize] = value,
            0xa000 => m.a000 = value,
            0xa001 => m.a001 = value,
            0xc000 => m.latch = value,
            0xc001 => m.reload = true,
            0xe000 => {
                m.irq = false;
                m.irq_enable = false;
            }
            0xe001 => m.irq_enable = true,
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
    /// MMC3 picks 1 KiB banks, MMC1 4 KiB banks from the two CHR registers or
    /// one 8 KiB bank, CNROM its latched 8 KiB bank, MMC5's background set
    /// (with 8x16 sprites) 1 KiB up to 8 KiB banks, and every other board the
    /// first bank.
    fn chr_bank(&self, addr: u16) -> (usize, usize) {
        match self.mapper {
            4 => (self.mmc3_chr_bank(addr), 0x400),
            5 => self.mmc5_chr_b(addr),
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
        let (bank, size) = if self.mapper == 5 {
            self.mmc5_chr_cpu(addr)
        } else {
            self.chr_bank(addr)
        };
        let image = self.chr_image();
        image[chr_offset(bank, size, addr, image.len())]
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
        if self.chr.is_empty() {
            let (bank, size) = if self.mapper == 5 {
                self.mmc5_chr_cpu(addr)
            } else {
                self.chr_bank(addr)
            };
            let index = chr_offset(bank, size, addr, self.chr_ram.len());
            if let Some(slot) = self.chr_ram.get_mut(index)
                && *slot != value
            {
                self.rows.invalidate();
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
        v[8] = prg_ram_units;
        if let Some((work, save)) = nes2 {
            v[7] = 0x08;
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
        // NROM, UxROM, CNROM and MMC3 save all 8 KiB of work RAM; AxROM has
        // none, and nothing is saved without the battery flag.
        for mapper in [0, 2, 3, 4] {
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
        use crate::snapshot::{Pack, Reader, SnapshotError, Writer};
        fn record(cart: &Cartridge) -> Vec<u8> {
            let mut bytes = Vec::new();
            Pack::put(cart, &mut Writer::new(&mut bytes));
            bytes
        }
        let mut cart = board(5, 2, 1, None);
        let mut back = board(5, 2, 1, None);
        Pack::get(&mut back, &mut Reader::new(&record(&cart))).unwrap();

        // `$6000-$7FFF` is work RAM page 0: tag 2 and eight offset bytes, right
        // before the layout and the 1 KiB of external RAM.
        let bytes = record(&cart);
        let mut layout = Vec::new();
        Pack::put(&cart.mmc5.layout, &mut Writer::new(&mut layout));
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
            Pack::get(&mut back, &mut Reader::new(&record(&cart))),
            Err(SnapshotError::Value("slot"))
        );
        cart.mmc5.layout[0] = Mmc5Slot::Rom(cart.prg.len() - 0x2000);
        Pack::get(&mut back, &mut Reader::new(&record(&cart))).unwrap();
        assert_eq!(back.mmc5.layout[0], Mmc5Slot::Rom(cart.prg.len() - 0x2000));
    }

    #[test]
    fn restored_mmc5_windows_use_the_backing_image_size() {
        use crate::snapshot::{Pack, Reader, SnapshotError, Writer};
        let mut cart = board(5, 8, 1, None);
        let mut back = cart.clone();
        let mut restore = |cart: &Cartridge| {
            let mut bytes = Vec::new();
            cart.put(&mut Writer::new(&mut bytes));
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
        let mut bytes = Vec::new();
        small.put(&mut Writer::new(&mut bytes));
        restored.get(&mut Reader::new(&bytes)).unwrap();
        assert_eq!(restored.cpu_read(0x9fff), 0x42);
        assert!(restored.code_window(0x8000).is_empty());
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
    fn mmc3_power_on_shows_the_identity_layout_and_header_mirroring() {
        let cart = mmc3(16, false);
        assert_eq!(cart.cpu_read(0x8000), 0x00, "bank register 6 is 0");
        assert_eq!(cart.cpu_read(0xa000), 0x11, "bank register 7 is 1");
        assert_eq!(cart.cpu_read(0xc000), 0xee, "the second-last bank is fixed");
        assert_eq!(cart.cpu_read(0xe000), 0xff, "the last bank is fixed");
        for b in 0..8usize {
            assert_eq!(cart.ppu_read((b * 0x400) as u16), b as u8);
        }
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        assert_eq!(mmc3(16, true).mirroring(), Mirroring::Vertical);
        assert!(cart.cpu_mapped(0x6000), "8 KiB of work RAM");
    }

    #[test]
    fn mmc3_bank_registers_select_chr_and_prg_banks() {
        let mut cart = mmc3(16, false);
        let select = |cart: &mut Cartridge, reg: u8, value: u8| {
            cart.cpu_write(0x8000, reg, 100);
            cart.cpu_write(0x8001, value, 101);
        };
        select(&mut cart, 2, 9);
        assert_eq!(cart.ppu_read(0x1000), 9);
        select(&mut cart, 5, 0x22);
        assert_eq!(cart.ppu_read(0x1c00), 0x22);
        select(&mut cart, 0, 3);
        assert_eq!(cart.ppu_read(0x0000), 2, "register 0 covers a 2 KiB pair");
        assert_eq!(cart.ppu_read(0x03ff), 2);
        assert_eq!(cart.ppu_read(0x0400), 3);
        select(&mut cart, 1, 6);
        assert_eq!(cart.ppu_read(0x0800), 6);
        assert_eq!(cart.ppu_read(0x0c00), 7);
        select(&mut cart, 6, 5);
        assert_eq!(cart.cpu_read(0x8000), 0x55);
        select(&mut cart, 7, 4);
        assert_eq!(cart.cpu_read(0xa000), 0x44);
        cart.cpu_write(0xa000, 0, 200);
        assert_eq!(cart.mirroring(), Mirroring::Vertical);
        cart.cpu_write(0xa000, 1, 201);
        assert_eq!(cart.mirroring(), Mirroring::Horizontal);
        cart.cpu_write(0xa000, 2, 202);
        assert_eq!(cart.mirroring(), Mirroring::Vertical, "only bit 0 counts");
    }

    #[test]
    fn mmc3_prg_mode_swaps_the_fixed_bank() {
        let mut cart = mmc3(16, false);
        cart.cpu_write(0x8000, 0x46, 100);
        cart.cpu_write(0x8001, 5, 101);
        assert_eq!(cart.cpu_read(0xc000), 0x55, "mode 1 switches $C000");
        assert_eq!(
            cart.cpu_read(0x8000),
            0xee,
            "with the second-last bank fixed at $8000"
        );
        cart.cpu_write(0x8000, 0x06, 102);
        assert_eq!(cart.cpu_read(0x8000), 0x55, "mode 0 switches $8000");
        assert_eq!(cart.cpu_read(0xc000), 0xee);
        assert_eq!(cart.cpu_read(0xe000), 0xff);
    }

    #[test]
    fn mmc3_chr_mode_swaps_the_pairs_with_the_singles() {
        let mut cart = mmc3(16, false);
        cart.cpu_write(0x8000, 0x80, 100);
        assert_eq!(cart.ppu_read(0x1000), 0, "register 0's pair moves to $1000");
        assert_eq!(cart.ppu_read(0x1400), 1);
        assert_eq!(cart.ppu_read(0x1800), 2, "register 1's pair to $1800");
        assert_eq!(cart.ppu_read(0x1c00), 3);
        assert_eq!(cart.ppu_read(0x0000), 4, "the single banks to $0000");
        assert_eq!(cart.ppu_read(0x0400), 5);
        assert_eq!(cart.ppu_read(0x0800), 6);
        assert_eq!(cart.ppu_read(0x0c00), 7);
        cart.cpu_write(0x8001, 0x30, 101);
        assert_eq!(cart.ppu_read(0x1000), 0x30);
        assert_eq!(cart.ppu_read(0x1400), 0x31);
    }

    #[test]
    fn mmc3_banks_mask_to_the_image() {
        let mut cart = mmc3(16, false);
        cart.cpu_write(0x8000, 6, 100);
        cart.cpu_write(0x8001, 17, 101);
        assert_eq!(cart.cpu_read(0x8000), 0x11, "PRG bank 17 wraps to bank 1");
        cart.cpu_write(0x8000, 2, 102);
        cart.cpu_write(0x8001, 130, 103);
        assert_eq!(cart.ppu_read(0x1000), 2, "CHR bank 130 wraps to bank 2");
        cart.cpu_write(0x8000, 7, 104);
        cart.cpu_write(0x8001, 0xfe, 105);
        assert_eq!(cart.cpu_read(0xa000), 0xee, "bank 254 wraps to bank 14");
    }

    #[test]
    fn mmc3_work_ram_is_always_present_and_writable() {
        let mut cart = mmc3(2, false);
        assert!(cart.cpu_mapped(0x6000));
        cart.cpu_write(0x6000, 0x33, 100);
        cart.cpu_write(0x7fff, 0x44, 101);
        cart.cpu_write(0xa001, 0x00, 102);
        cart.cpu_write(0x6000, 0x55, 103);
        assert_eq!(cart.cpu_read(0x6000), 0x55, "$A001 does not gate it");
        assert_eq!(cart.cpu_read(0x7fff), 0x44);
        assert!(!cart.cpu_mapped(0x5000));
    }

    #[test]
    fn mmc3_reset_restores_the_registers_but_keeps_mirroring() {
        let mut cart = mmc3(16, false);
        cart.cpu_write(0x8001, 9, 101);
        cart.cpu_write(0xa000, 1, 102);
        cart.cpu_write(0xc000, 3, 103);
        cart.reset();
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xc000), 0xee);
        assert_eq!(cart.ppu_read(0x0000), 0);
        assert_eq!(
            cart.mirroring(),
            Mirroring::Horizontal,
            "the $A000 latch stays"
        );
    }

    #[test]
    fn mmc3_scanline_counter_raises_the_line_on_zero() {
        let mut cart = mmc3(2, false);
        cart.cpu_write(0xc000, 3, 100);
        cart.cpu_write(0xe001, 0, 101);
        for _ in 0..3 {
            cart.scanline_hook();
            assert!(!cart.irq_level());
        }
        cart.scanline_hook();
        assert!(cart.irq_level(), "3, 2, 1, 0");
        cart.scanline_hook();
        assert!(cart.irq_level(), "the line stays until acknowledged");
        cart.cpu_write(0xe000, 0, 200);
        assert!(!cart.irq_level());
        cart.scanline_hook();
        assert!(!cart.irq_level(), "and stays disabled");
        // A pending reload lands on the next hook.
        cart.cpu_write(0xc000, 1, 201);
        cart.cpu_write(0xc001, 0, 202);
        cart.scanline_hook();
        assert!(!cart.irq_level(), "not enabled: nothing is raised");
        cart.cpu_write(0xe001, 0, 203);
        cart.scanline_hook();
        assert!(cart.irq_level(), "1 then 0");
        cart.cpu_write(0xe000, 0, 204);
        cart.scanline_hook();
        assert!(!cart.irq_level(), "disabled again");
        cart.cpu_write(0xe001, 0, 205);
        cart.scanline_hook();
        cart.scanline_hook();
        assert!(cart.irq_level(), "counting through zero keeps raising it");
        assert!(!mmc1(8, 0, 0).irq_level());
    }

    #[test]
    fn mmc3_catches_up_only_when_the_layout_changes() {
        let mut cart = mmc3(2, false);
        assert!(!cart.write_catches_up(0x8000, 0x00, 100), "same mode bits");
        assert!(cart.write_catches_up(0x8000, 0x40, 100));
        cart.cpu_write(0x8000, 0x40, 100);
        assert!(cart.write_catches_up(0x8000, 0xc0, 101));
        assert!(!cart.write_catches_up(0x8000, 0x41, 101));
        assert!(cart.write_catches_up(0x8001, 0, 101));
        assert!(
            cart.write_catches_up(0x9fff, 0, 101),
            "odd addresses are $8001"
        );
        assert!(cart.write_catches_up(0xa000, 0, 101));
        assert!(!cart.write_catches_up(0xa001, 0, 101));
        assert!(!cart.write_catches_up(0xc000, 0, 101));
        assert!(!cart.write_catches_up(0xe001, 0, 101));
        assert!(!cart.write_catches_up(0x7fff, 0, 101));
    }

    /// MMC5 image: 8 KiB PRG bank `b` reads `b * 0x11` and 1 KiB CHR bank `b`
    /// reads `b ^ (b >> 8)`, over `chr_units` 8 KiB of CHR. A NES 2.0 header
    /// is used when `ram` is `Some`, with that PRG RAM size byte (bits 0-3 the
    /// plain RAM shift, bits 4-7 the battery-backed one).
    fn mmc5(prg_banks: u8, chr_units: u8, ram: Option<u8>) -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = prg_banks / 2;
        v[5] = chr_units;
        v[6] = 0x50;
        if let Some(shift) = ram {
            v[7] = 0x08;
            v[10] = shift;
        }
        let prg = prg_banks as usize * 0x2000;
        v.resize(16 + prg + chr_units as usize * 8192, 0);
        for b in 0..prg_banks as usize {
            v[16 + b * 0x2000..16 + (b + 1) * 0x2000].fill((b * 0x11) as u8);
        }
        for b in 0..chr_units as usize * 8 {
            let base = 16 + prg + b * 0x400;
            v[base..base + 0x400].fill((b ^ (b >> 8)) as u8);
        }
        Cartridge::new(&parse(&v).unwrap()).unwrap()
    }

    fn mmc5_writable(cart: &mut Cartridge) {
        cart.cpu_write(0x5102, 0x02, 100);
        cart.cpu_write(0x5103, 0x01, 101);
    }

    #[test]
    fn mmc5_power_on_shows_the_last_banks_and_protected_work_ram() {
        let mut cart = mmc5(16, 16, None);
        for a in [0x8000, 0xa000, 0xc000, 0xe000] {
            assert_eq!(cart.cpu_read(a), 0xff, "{a:04x} shows the last bank");
        }
        assert_eq!(cart.ppu_read_sprite(0x0000), 127);
        assert_eq!(cart.ppu_read_bg(0x1c00, true), 127);
        assert!(cart.cpu_mapped(0x6000), "64 KiB of work RAM");
        cart.cpu_write(0x6000, 0x33, 100);
        assert_eq!(
            cart.cpu_read(0x6000),
            0,
            "write protected until $5102/$5103"
        );
        mmc5_writable(&mut cart);
        cart.cpu_write(0x6000, 0x33, 101);
        assert_eq!(cart.cpu_read(0x6000), 0x33);
        cart.cpu_write(0x5102, 0x00, 102);
        cart.cpu_write(0x6000, 0x44, 103);
        assert_eq!(cart.cpu_read(0x6000), 0x33, "protected again");
        assert!(!cart.cpu_mapped(0x5200));
        assert!(cart.cpu_mapped(0x5204) && cart.cpu_mapped(0x5c00));
        assert_eq!(cart.register_read(0x5200), None, "open bus");
    }

    #[test]
    fn mmc5_without_work_ram_leaves_its_slots_open() {
        let mut cart = mmc5(16, 16, Some(0));
        assert!(!cart.cpu_mapped(0x6000));
        assert!(
            cart.cpu_mapped(0xa000),
            "PRG register 1 selects ROM at power-on"
        );
        assert!(cart.cpu_mapped(0xe000));
        cart.cpu_write(0x5115, 0x00, 100);
        assert!(!cart.cpu_mapped(0xa000), "RAM selected: nothing there");
        cart.cpu_write(0x5116, 0x03, 101);
        assert!(!cart.cpu_mapped(0xc000));
        let mut cart = mmc5(16, 16, Some(0x07));
        assert!(
            cart.cpu_mapped(0x6000),
            "8 KiB: bank registers 0-3 reach it"
        );
        cart.cpu_write(0x5116, 0x03, 102);
        assert!(cart.cpu_mapped(0xc000));
        cart.cpu_write(0x5113, 0x04, 103);
        assert!(!cart.cpu_mapped(0x6000), "bank 4 is past 8 KiB");
    }

    #[test]
    fn mmc5_prg_modes_lay_out_rom_and_work_ram_banks() {
        let mut cart = mmc5(16, 16, None);
        mmc5_writable(&mut cart);
        // Mode 3: four 8 KiB banks. $5117 selects ROM only, initially the last bank.
        cart.cpu_write(0x5114, 0x83, 100);
        cart.cpu_write(0x5115, 0x82, 101);
        cart.cpu_write(0x5116, 0x05, 102);
        assert_eq!(cart.cpu_read(0x8000), 0x33);
        assert_eq!(cart.cpu_read(0xa000), 0x22);
        cart.cpu_write(0xc000, 0x66, 103);
        assert_eq!(cart.cpu_read(0xc000), 0x66, "work RAM bank 5");
        assert_eq!(cart.cpu_read(0x6000), 0, "another bank stays at $6000");
        assert_eq!(cart.cpu_read(0xe000), 0xff);
        cart.cpu_write(0x5117, 0x85, 104);
        assert_eq!(cart.cpu_read(0xe000), 0x55, "$E000 follows register 3");
        cart.cpu_write(0x5117, 0xff, 104);
        cart.cpu_write(0x5115, 0x9f, 104);
        assert_eq!(cart.cpu_read(0xa000), 0xff, "bank 31 wraps to 15");
        // Mode 2: 16 KiB at $8000, 8 KiB registers at $C000 and $E000.
        cart.cpu_write(0x5100, 0x02, 105);
        cart.cpu_write(0x5115, 0x88, 106);
        assert_eq!(cart.cpu_read(0x8000), 0x88, "16 KiB bank 4");
        assert_eq!(cart.cpu_read(0xa000), 0x99);
        assert_eq!(
            cart.cpu_read(0xc000),
            0x66,
            "register 2 keeps its work RAM bank"
        );
        cart.cpu_write(0x5116, 0x81, 107);
        assert_eq!(cart.cpu_read(0xc000), 0x11);
        cart.cpu_write(0x5117, 0x86, 107);
        assert_eq!(
            cart.cpu_read(0xe000),
            0x66,
            "$E000 follows register 3 here too"
        );
        cart.cpu_write(0x5117, 0xff, 107);
        cart.cpu_write(0x5115, 0x06, 108);
        assert_eq!(cart.cpu_read(0x8000), 0, "work RAM banks 6 and 7");
        cart.cpu_write(0x8000, 0x77, 109);
        assert_eq!(cart.cpu_read(0xa000), 0, "bank 7");
        assert_eq!(cart.cpu_read(0x8000), 0x77);
        // Mode 1: 16 KiB at $8000 and $C000.
        cart.cpu_write(0x5100, 0x01, 110);
        cart.cpu_write(0x5115, 0x80 | 3 << 1, 111);
        cart.cpu_write(0x5117, 0x80 | 6 << 1, 112);
        assert_eq!(cart.cpu_read(0x8000), 0x66, "16 KiB bank 3");
        assert_eq!(cart.cpu_read(0xa000), 0x77);
        assert_eq!(cart.cpu_read(0xc000), 0xcc, "16 KiB bank 6");
        assert_eq!(cart.cpu_read(0xe000), 0xdd);
        // Mode 0: one 32 KiB bank.
        cart.cpu_write(0x5100, 0x00, 113);
        cart.cpu_write(0x5115, 0x80 | 2 << 2, 114);
        assert_eq!(cart.cpu_read(0x8000), 0x88, "32 KiB bank 2");
        assert_eq!(cart.cpu_read(0xe000), 0xbb);
    }

    #[test]
    fn mmc5_chr_sets_follow_the_size_and_the_fetch() {
        let mut cart = mmc5(16, 16, None);
        for i in 0..8u8 {
            cart.cpu_write(0x5120 + i as u16, 10 + i, 100);
        }
        assert_eq!(cart.ppu_read_sprite(0x0c00), 13);
        assert_eq!(
            cart.ppu_read(0x0c00),
            13,
            "the CPU window follows the last set"
        );
        assert_eq!(
            cart.ppu_read_bg(0x0c00, false),
            13,
            "8x8 sprites: background from the sprite set"
        );
        assert_eq!(
            cart.ppu_read_bg(0x0c00, true),
            127,
            "8x16 sprites: from the background set"
        );
        for i in 0..4u8 {
            cart.cpu_write(0x5128 + i as u16, 40 + i, 200);
        }
        assert_eq!(cart.ppu_read_bg(0x1400, true), 41);
        assert_eq!(
            cart.ppu_read_bg(0x1400, false),
            41,
            "a background write claims the background fetch"
        );
        assert_eq!(cart.ppu_read(0x1400), 41);
        assert_eq!(
            cart.ppu_read_sprite(0x1400),
            15,
            "sprites always use their set"
        );
        cart.cpu_write(0x5101, 0x03, 201);
        assert_eq!(
            cart.ppu_read(0x0000),
            40,
            "a $5101 write maps the set written last"
        );
        cart.cpu_write(0x5120, 10, 202);
        assert_eq!(
            cart.ppu_read(0x0000),
            10,
            "a sprite register write maps the sprite set"
        );
        // 2 KiB banks: registers 1, 3, 5 and 7 (each two 1 KiB banks).
        cart.cpu_write(0x5101, 0x02, 203);
        for (addr, a, b) in [
            (0x0000, 22, 82),
            (0x0800, 26, 86),
            (0x1000, 30, 82),
            (0x1800, 34, 86),
        ] {
            assert_eq!(cart.ppu_read_sprite(addr), a, "{addr:04x}");
            assert_eq!(cart.ppu_read_bg(addr, true), b, "{addr:04x}");
        }
        // 4 KiB banks: register 3 at $0000, 7 at $1000; 3 for the background.
        cart.cpu_write(0x5101, 0x01, 204);
        assert_eq!(cart.ppu_read_sprite(0x0000), 52);
        assert_eq!(cart.ppu_read_sprite(0x1000), 68);
        assert_eq!(cart.ppu_read_bg(0x0000, true), 44, "bank 43 wraps to 11");
        assert_eq!(cart.ppu_read_bg(0x1fff, true), 47);
        // 8 KiB banks.
        cart.cpu_write(0x5101, 0x00, 206);
        assert_eq!(cart.ppu_read_sprite(0x0000), 8, "bank 17 wraps to 1");
        assert_eq!(cart.ppu_read_sprite(0x1000), 12);
        assert_eq!(cart.ppu_read_bg(0x0000, true), 88, "bank 43 wraps to 11");
        // $5130 supplies bits 8-9, masked to the image.
        cart.cpu_write(0x5101, 0x03, 205);
        cart.cpu_write(0x5130, 0x01, 206);
        cart.cpu_write(0x5120, 0x00, 207);
        assert_eq!(cart.ppu_read_sprite(0x0000), 0, "masked away in 256 KiB");
        let mut big = mmc5(16, 64, None);
        big.cpu_write(0x5130, 0x01, 1);
        big.cpu_write(0x5120, 0x00, 2);
        assert_eq!(big.ppu_read_sprite(0x0000), 1, "bank 0x100");
    }

    #[test]
    fn mmc5_nametable_slots_pick_ram_exram_or_the_fill_page() {
        let mut cart = mmc5(16, 16, None);
        let mut vram = [0u8; 2048];
        cart.cpu_write(0x5105, 0xe4, 100);
        cart.nametable_write(0x2010, 0x11, &mut vram);
        cart.nametable_write(0x2410, 0x22, &mut vram);
        cart.nametable_write(0x2810, 0x33, &mut vram);
        assert_eq!(vram[0x10], 0x11);
        assert_eq!(vram[0x410], 0x22);
        assert_eq!(
            cart.cpu_read(0x5c10),
            0x33,
            "the CPU reads the same external RAM"
        );
        assert_eq!(cart.register_read(0x5c10), Some(0x33));
        assert_eq!(cart.nametable_read(0x2010, &vram), 0x11);
        assert_eq!(cart.nametable_read(0x2410, &vram), 0x22);
        assert_eq!(cart.nametable_read(0x2810, &vram), 0x33);
        assert_eq!(
            cart.nametable_read(0x2c10, &vram),
            0xff,
            "fill tile: the power-on value"
        );
        assert_eq!(cart.nametable_read(0x2fc2, &vram), 0xff, "fill attribute");
        cart.nametable_write(0x2c10, 0x55, &mut vram);
        cart.cpu_write(0x5106, 0x7e, 101);
        cart.cpu_write(0x5107, 0x02, 102);
        assert_eq!(
            cart.nametable_read(0x2c10, &vram),
            0x7e,
            "the fill page rejects writes"
        );
        assert_eq!(cart.nametable_read(0x2fc2, &vram), 0xaa);
        cart.cpu_write(0x5c00, 0x44, 103);
        assert_eq!(
            cart.nametable_read(0x2800, &vram),
            0x44,
            "external RAM is writable by default"
        );
        cart.cpu_write(0x5104, 0x03, 104);
        cart.cpu_write(0x5c00, 0x55, 105);
        assert_eq!(
            cart.nametable_read(0x2800, &vram),
            0x44,
            "ExRAM mode 3 protects it"
        );
        cart.cpu_write(0x5104, 0x02, 106);
        cart.cpu_write(0x5c00, 0x55, 107);
        assert_eq!(cart.nametable_read(0x2800, &vram), 0x55);
    }

    #[test]
    fn mmc5_scanline_irq_counts_rendered_lines() {
        let mut cart = mmc5(16, 16, None);
        cart.cpu_write(0x5203, 0x02, 100);
        cart.cpu_write(0x5204, 0x80, 101);
        cart.line_start_hook(0);
        assert_eq!(
            cart.register_read(0x5204),
            Some(0x40),
            "in frame, counting from 0"
        );
        cart.line_start_hook(1);
        assert_eq!(cart.register_read(0x5204), Some(0x40));
        cart.line_start_hook(2);
        assert_eq!(cart.register_read(0x5204), Some(0xc0), "line 2 reached");
        assert!(!cart.irq_level(), "reading acknowledges the line");
        cart.line_start_hook(3);
        assert_eq!(cart.register_read(0x5204), Some(0x40), "past the target");
        assert!(!cart.irq_level());
        // The count restarts each frame; a target of 0 never matches.
        cart.line_start_hook(240);
        assert_eq!(cart.register_read(0x5204), Some(0x00));
        cart.line_start_hook(0);
        assert_eq!(cart.register_read(0x5204), Some(0x40));
        cart.cpu_write(0x5203, 0x00, 102);
        for n in 1..240 {
            cart.line_start_hook(n);
        }
        assert_eq!(cart.register_read(0x5204), Some(0x40));
        // Disabled: the status flag still sets, the line does not.
        cart.cpu_write(0x5203, 0x01, 103);
        cart.line_start_hook(240);
        cart.line_start_hook(0);
        cart.line_start_hook(1);
        assert_eq!(cart.register_read(0x5204), Some(0xc0));
        assert!(!cart.irq_level());
    }

    #[test]
    fn mmc5_multiplier_and_reset() {
        let mut cart = mmc5(16, 16, None);
        cart.cpu_write(0x5205, 0x07, 100);
        cart.cpu_write(0x5206, 0x06, 101);
        assert_eq!(cart.register_read(0x5205), Some(42));
        assert_eq!(cart.register_read(0x5206), Some(0));
        cart.cpu_write(0x5205, 0xff, 102);
        cart.cpu_write(0x5206, 0xff, 103);
        assert_eq!(cart.cpu_read(0x5205), 0x01);
        assert_eq!(cart.cpu_read(0x5206), 0xfe);
        cart.cpu_write(0x5115, 0x82, 104);
        cart.cpu_write(0x5204, 0x80, 105);
        cart.cpu_write(0x5120, 0x09, 106);
        cart.reset();
        assert_eq!(cart.cpu_read(0xa000), 0x22, "reset keeps the mapper state");
        assert_eq!(cart.ppu_read_sprite(0x0000), 9);
        assert_eq!(cart.register_read(0x5204), Some(0x00));
    }

    #[test]
    fn mmc5_catches_the_line_up_only_on_chr_registers() {
        let cart = mmc5(16, 16, None);
        assert!(cart.write_catches_up(0x5101, 3, 100));
        assert!(cart.write_catches_up(0x5120, 0, 100));
        assert!(cart.write_catches_up(0x512b, 0, 100));
        for a in [
            0x5100, 0x5104, 0x5105, 0x5113, 0x5115, 0x5130, 0x5200, 0x5c00, 0x8000,
        ] {
            assert!(!cart.write_catches_up(a, 0, 100), "{a:04x}");
        }
        assert!(cart.watches_line());
        assert!(!mmc3(16, false).watches_line());
    }

    #[test]
    fn mmc5_small_images_mirror_and_odd_work_ram_sizes_stay_on_the_first_bank() {
        // A 16 KiB PRG image: mode 0 mirrors it across $8000-$FFFF like the
        // reference's page mapping, and the other modes stay within it.
        let mut cart = mmc5(2, 16, None);
        assert_eq!(cart.cpu_read(0x8000), 0x11);
        cart.cpu_write(0x5100, 0x00, 100);
        assert_eq!(cart.cpu_read(0x8000), 0x00);
        assert_eq!(cart.cpu_read(0xa000), 0x11);
        assert_eq!(cart.cpu_read(0xc000), 0x00);
        assert_eq!(cart.cpu_read(0xe000), 0x11);
        cart.cpu_write(0x5115, 0x9f, 101);
        assert_eq!(
            cart.cpu_read(0x8000),
            0x00,
            "the bank number does not matter"
        );
        cart.cpu_write(0x5100, 0x01, 102);
        cart.cpu_write(0x5117, 0x87, 103);
        assert_eq!(cart.cpu_read(0xc000), 0x00);
        assert_eq!(cart.cpu_read(0xe000), 0x11);
        // 24 KiB of work RAM (8 KiB plus 16 KiB battery-backed): every bank
        // register selects the first bank, as in the reference's size table.
        let mut cart = mmc5(16, 16, Some(0x87));
        mmc5_writable(&mut cart);
        for reg in [0x5113, 0x5114, 0x5115, 0x5116] {
            cart.cpu_write(reg, 0x07, 200);
        }
        assert!(cart.cpu_mapped(0x6000) && cart.cpu_mapped(0xc000));
        cart.cpu_write(0x6000, 0x5a, 201);
        assert_eq!(cart.cpu_read(0xc000), 0x5a);
    }
}
