use super::Cartridge;
use crate::snapshot::snapshot_record;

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
pub(super) struct Mmc5 {
    /// PRG bank registers (`$5114-$5117`). Bit 7 selects ROM over RAM on
    /// the first three; `$5117` always selects ROM, even with bit 7 clear.
    prg: [u8; 4],
    /// CHR bank registers: the sprite set (`$5120-$5127`) and the background
    /// set (`$5128-$512B`), with `$5130` bits 0-1 as bits 8-9.
    chr_a: [u16; 8],
    chr_b: [u16; 4],
    chr_high: u8,
    /// The last CHR register written was a background one; with 8x8 sprites
    /// the background then fetches from its own set instead of the sprite set.
    pub(super) chr_b_mode: bool,
    /// The CPU's pattern window (`$2007`) shows the sprite set rather than the
    /// background set: the one mapped last.
    cpu_chr_a: bool,
    /// PRG and CHR bank sizes (`$5100`, `$5101`) and the ExRAM mode (`$5104`).
    prg_mode: u8,
    chr_size: u8,
    chr_mode: u8,
    /// Nametable arrangement (`$5105`) and the fill-mode tile and attribute
    /// (`$5106`, `$5107`).
    pub(super) nt: u8,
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
    pub(super) irq_line: bool,
    /// Multiplicands (`$5205`, `$5206`).
    mul: [u8; 2],
    /// Sprite mode registers (`$5200-$5202`), kept but not rendered.
    sp_mode: u8,
    sp_scroll: u8,
    sp_page: u8,
    /// What the slots at `$6000` and `$8000-$FFFF` show.
    pub(super) slot6000: Mmc5Slot,
    pub(super) layout: [Mmc5Slot; 4],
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
    pub(super) fn power(prg_len: usize, banks: usize) -> Self {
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

    // The v1 record contains both registers and decoded slots. Validate
    // against the same decoder as live writes, including alignment, open
    // bus, backing image and the switchable ROM-only $5117 bank.
    pub(super) fn valid_layout(&self, prg_len: usize, banks: usize) -> bool {
        let mut expected = self.clone();
        expected.sync_prg(prg_len, banks);
        self.layout == expected.layout && self.slot6000 == expected.slot6000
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

impl Mmc5 {
    pub(super) fn line_start(&mut self, scanline: usize) {
        if scanline >= 240 {
            self.irq_r &= 0x3f;
            self.line_counter = 0;
            self.irq_line = false;
        } else if self.irq_r & 0x40 == 0 {
            self.irq_r = (self.irq_r | 0x40) & !0x80;
            self.line_counter = 0;
            self.irq_line = false;
        } else {
            self.line_counter = self.line_counter.wrapping_add(1);
            if self.line_counter == self.irq_scanline {
                self.irq_r |= 0x80;
                if self.irq_enable & 0x80 != 0 {
                    self.irq_line = true;
                }
            }
        }
    }
}

impl Cartridge {
    pub(crate) fn extended_attributes(&self) -> bool {
        self.mapper == 5 && self.mmc5.chr_mode & 3 == 1
    }

    /// In extended mode one ExRAM byte per tile replaces both the nametable
    /// palette bits and the 4 KiB background bank. $5130 supplies its high bits.
    /// See FCEUmm fb919fb, src/pputile.h (PPUT_MMC5CHR1).
    pub(crate) fn extended_tile(&self, nt: u16, row: u16) -> (u8, u8, u8) {
        let attr = self.ex_ram[usize::from(nt & 0x3ff)];
        let bank = usize::from(attr & 63) | usize::from(self.mmc5.chr_high & 3) << 6;
        let image = self.chr_image();
        let offset = super::chr_offset(bank, 4096, row, image.len());
        (attr >> 6, image[offset], image[offset | 8])
    }

    // In v1 an open MMC5 slot omits its u64 offset. Power-on has the
    // maximum number of mapped slots ($6000 starts open only without RAM).
    pub(crate) fn snapshot_padding(&self) -> usize {
        let open = self
            .mmc5
            .layout
            .iter()
            .filter(|&&slot| slot == Mmc5Slot::Open)
            .count();
        let lost_ram = self.prg_ram.len() >= 0x2000 && self.mmc5.slot6000 == Mmc5Slot::Open;
        (open + usize::from(lost_ram)) * size_of::<u64>()
    }

    pub(super) fn mmc5_register_read(&mut self, addr: u16) -> Option<u8> {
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

    /// What MMC5 shows the CPU at `addr` (`$6000-$FFFF`).
    pub(super) fn mmc5_slot(&self, addr: u16) -> Mmc5Slot {
        if addr < 0x8000 {
            self.mmc5.slot6000
        } else {
            self.mmc5.layout[(addr as usize >> 13) & 3]
        }
    }

    /// The byte MMC5 shows the CPU at `addr` (without read side effects), or
    /// 0 where nothing is mapped.
    pub(super) fn mmc5_cpu_read(&self, addr: u16) -> u8 {
        let product = u16::from(self.mmc5.mul[0]) * u16::from(self.mmc5.mul[1]);
        match addr {
            0x5204 => self.mmc5.irq_r,
            0x5205 => product as u8,
            0x5206 => (product >> 8) as u8,
            0x5c00..=0x5fff => self.ex_ram[addr as usize & 0x3ff],
            0x6000..=0xffff => match self.mmc5_slot(addr) {
                Mmc5Slot::Rom(_) if addr >= 0x8000 => self.read_prg(addr).expect("mapped ROM"),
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
    pub(super) fn mmc5_write(&mut self, addr: u16, value: u8) {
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
        self.mmc5
            .sync_prg(self.prg_rom_len, self.prg_ram.len() >> 13);
    }

    /// The CHR bank (and its size in bytes) MMC5's sprite registers show at
    /// PPU `addr`: one 8 KiB, 4 KiB, 2 KiB or 1 KiB bank from registers 7, 3
    /// and 7, 1/3/5/7 or 0-7 as `$5101` picks.
    pub(super) fn mmc5_chr_a(&self, addr: u16) -> (usize, usize) {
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
    pub(super) fn mmc5_chr_b(&self, addr: u16) -> (usize, usize) {
        let b = self.mmc5.chr_b;
        match self.mmc5.chr_size & 3 {
            0 => (usize::from(b[3]), 0x2000),
            1 => (usize::from(b[3]), 0x1000),
            2 => (usize::from(b[((addr >> 11) as usize & 1) << 1 | 1]), 0x800),
            _ => (usize::from(b[(addr >> 10) as usize & 3]), 0x400),
        }
    }

    /// The CHR bank the CPU's pattern window shows under MMC5.
    pub(super) fn mmc5_chr_cpu(&self, addr: u16) -> (usize, usize) {
        if self.mmc5.cpu_chr_a {
            self.mmc5_chr_a(addr)
        } else {
            self.mmc5_chr_b(addr)
        }
    }

    #[inline]
    pub(super) fn mmc5_nametable_read<R: crate::ram::Ram + ?Sized>(
        &self,
        addr: u16,
        vram: &R,
    ) -> u8 {
        let within = addr as usize & 0x3ff;
        match self.mmc5.nt >> ((addr as usize >> 9) & 6) & 3 {
            0 => vram.load(within),
            1 => vram.load(0x400 + within),
            2 => self.ex_ram[within],
            _ => self.mmc5_fill(within),
        }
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

    pub(super) fn mmc5_nametable_write<R: crate::ram::Ram + ?Sized>(
        &mut self,
        addr: u16,
        value: u8,
        vram: &mut R,
    ) {
        let within = addr as usize & 0x3ff;
        match self.mmc5.nt >> ((addr as usize >> 9) & 6) & 3 {
            0 => vram.store(within, value),
            1 => vram.store(0x400 + within, value),
            2 => self.ex_ram[within] = value,
            _ => {}
        }
    }
}
