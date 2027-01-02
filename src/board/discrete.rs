//! Direct-bank boards. Behavioral reference: FCEUmm fb919fb, boards/
//! 32.c, 33.c, vrc1.c, 206_486.c and n106.c (mapper 210 only).
//! Also 34.c, 80.c, 82_552.c and 88.c (CaH4e3, Xodnizel, GPL-2.0-or-later).
//! VRC2: 21_22_23_25.c, asic_vrc2and4.c and cartram.c (NewRisingSun,
//! GPL-2.0-or-later). VRC4 swap and IRQ registers live in `cycle`.
//! PPU latches: fb919fb boards/mmc2and4.c, 96.c, 80.c (BERO,
//! Xodnizel, CaH4e3; GPL-2.0-or-later).
//! Keep raw register values: writes to a mode register can reinterpret them.

use crate::rom::Mirroring;
use crate::snapshot::snapshot_record;

/// Mapper 95 marks beside the last fetch page in `count`: whether the last
/// fetch's nametable bit, and the one now shown, differ from that page's bit.
const FETCHED_OTHER: u8 = 8;
const SHOWN_OTHER: u8 = 16;

#[derive(Clone, Debug, Default)]
pub(super) struct Banks {
    prg: [u8; 3],
    chr: [u8; 8],
    mode: u8,
    // TC0690 scanline counter. PPU-latched boards use count instead
    // for the two pattern selects (9/10) or last fetch page (95/96/118);
    // 118 also keeps each CHR page's nametable bit in reload.
    reload: u8,
    pub(super) count: u8,
    enabled: bool,
    pub(super) irq: bool,
}

snapshot_record!(Banks {
    prg,
    chr,
    mode,
    reload,
    count,
    enabled,
    irq
});

impl Banks {
    pub(super) fn power(mapper: u16) -> Self {
        let mut banks = Self::default();
        match mapper {
            9 | 10 => {
                banks.mode = 1;
                banks.count = 3;
            }
            22 => banks.chr = [0, 0, 1, 1, 2, 2, 3, 3],
            23 | 25 => banks.chr = [0, 1, 2, 3, 4, 5, 6, 7],
            33 | 48 => banks.mode = 0x40, // horizontal until programmed
            34 => banks.chr[1] = 1,
            206 => banks.prg[1] = 1,
            210 => banks.mode = 4, // header mirroring until the first $E000 write
            _ => {}
        }
        banks
    }

    pub(super) fn mirroring(&self, mapper: u16, header: Mirroring) -> Mirroring {
        let horizontal = match mapper {
            95 => {
                return if (self.page_bit(self.count) != 0) != (self.count & SHOWN_OTHER != 0) {
                    Mirroring::SingleScreen1
                } else {
                    Mirroring::SingleScreen0
                };
            }
            96 => return Mirroring::SingleScreen0,
            9 | 10 | 22 | 23 | 25 | 32 | 75 => self.mode & 1 != 0,
            33 | 48 => self.mode & 0x40 != 0,
            80 | 82 => self.mode & 1 == 0,
            154 if self.mode & 0x40 != 0 => return Mirroring::SingleScreen1,
            154 => return Mirroring::SingleScreen0,
            210 => {
                return match self.mode {
                    0 | 3 => Mirroring::SingleScreen0,
                    1 => Mirroring::Vertical,
                    2 => Mirroring::Horizontal,
                    _ => header,
                };
            }
            _ => return header,
        };
        if horizontal {
            Mirroring::Horizontal
        } else {
            Mirroring::Vertical
        }
    }

    pub(super) fn prg_bank(&self, mapper: u16, addr: u16, len: usize) -> usize {
        let mut slot = usize::from(addr >> 13 & 3);
        if mapper == 32 && self.mode & 2 != 0 && matches!(slot, 0 | 2) {
            slot ^= 2;
        }
        if mapper == 9 && slot > 0 {
            return (len / 8192 + slot).wrapping_sub(4) & (len / 8192 - 1);
        }
        if mapper == 10 && slot < 2 {
            return usize::from(self.prg[0]) * 2 + slot;
        }
        if mapper == 96 {
            return usize::from(self.mode & 3) * 4 + slot;
        }
        if mapper == 34 {
            return usize::from(self.prg[0]) * 4 + slot;
        }
        let last = len / 8192 - 1;
        match slot {
            3 => last,
            2 if !matches!(mapper, 75 | 80 | 82 | 210) => last - 1,
            _ => usize::from(self.prg[slot]),
        }
    }

    pub(super) fn chr_bank(&self, mapper: u16, addr: u16) -> (usize, usize) {
        let mut page = usize::from(addr >> 10 & 7);
        if mapper == 82 && self.mode & 2 != 0 {
            page ^= 4;
        }
        match mapper {
            9 | 10 => {
                let half = page / 4;
                let bank = half * 2 + usize::from((self.count >> half) & 1);
                (usize::from(self.chr[bank]), 4096)
            }
            95 => {
                let bank = self.chr[page] & 31;
                (
                    usize::from(if page < 4 {
                        bank & 30 | (page as u8 & 1)
                    } else {
                        bank
                    }),
                    1024,
                )
            }
            96 => (
                usize::from((self.mode & 4) | if page < 4 { self.count & 3 } else { 3 }),
                4096,
            ),
            34 => (usize::from(self.chr[page / 4]), 4096),
            33 | 48 | 80 | 82 | 88 | 154 | 206 if page < 4 => {
                (usize::from(self.chr[page / 2]), 2048)
            }
            88 | 154 => (usize::from(self.chr[page] | 0x40), 1024),
            75 => {
                let half = page / 4;
                let high = (self.mode >> (half + 1)) & 1;
                (usize::from(self.chr[half] | high << 4), 4096)
            }
            _ => (usize::from(self.chr[page]), 1024),
        }
    }

    pub(super) fn write(&mut self, mapper: u16, addr: u16, value: u8) {
        let region = addr >> 12;
        match mapper {
            9 | 10 => match region {
                10 => self.prg[0] = value & 15,
                11..=14 => self.chr[usize::from(region - 11)] = value & 31,
                15 => self.mode = value,
                _ => {}
            },
            95 if region == 8 && addr & 1 == 0 => self.mode = value & 7,
            95 if region == 8 => {
                self.switch_page_bits(value);
                match usize::from(self.mode & 7) {
                    i @ 0..=1 => self.chr[2 * i..2 * i + 2].fill(value),
                    i @ 2..=5 => self.chr[i + 2] = value,
                    i => self.prg[i - 6] = value,
                }
                // The write itself shows the last page's nametable.
                self.count &= !SHOWN_OTHER;
            }
            96 => self.mode = value,
            22 | 23 | 25 => self.write_vrc2(mapper, addr, value),
            32 | 75 => match region {
                8 | 10 => self.prg[usize::from((region - 8) / 2)] = value,
                12 if mapper == 75 => self.prg[2] = value,
                9 => self.mode = value,
                11 if mapper == 32 => self.chr[usize::from(addr & 7)] = value,
                14 | 15 if mapper == 75 => self.chr[usize::from(region & 1)] = value & 15,
                _ => {}
            },
            33 | 48 => self.write_taito(mapper, addr, value),
            34 => match addr {
                0x7ffe | 0x7fff => self.chr[usize::from(addr & 1)] = value,
                _ => self.prg[0] = value,
            },
            80 | 82 => self.write_x1(mapper, addr, value),
            // In fb919fb 88.c only command writes latch the mirroring bit.
            88 | 154 if addr & 1 == 0 => self.mode = value,
            206 if addr & 1 == 0 => self.mode = value & 7,
            88 | 154 => match usize::from(self.mode & 7) {
                i @ 0..=1 => self.chr[i] = value >> 1,
                i @ 2..=5 => self.chr[i + 2] = value,
                i => self.prg[i - 6] = value,
            },
            206 => match usize::from(self.mode & 7) {
                i @ 0..=1 => self.chr[i] = (value & 63) >> 1,
                i @ 2..=5 => self.chr[i + 2] = value & 63,
                i => self.prg[i - 6] = value & 15,
            },
            210 => match usize::from(addr >> 11 & 15) {
                i @ 0..=7 => self.chr[i] = value,
                i @ 12..=14 => {
                    self.prg[i - 12] = value & 63;
                    if i == 12 {
                        self.mode = value >> 6;
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Mapper 95 nametable bit held by a 1 KiB pattern page.
    fn page_bit(&self, page: u8) -> u8 {
        self.chr[usize::from(page & 7)] >> 5 & 1
    }

    /// Mapper 95: update only the nametable bits for a `$8001` CHR write. The
    /// nametable in use stays put, so its marks flip with the page's own bit.
    pub(super) fn switch_page_bits(&mut self, value: u8) {
        let before = self.page_bit(self.count);
        let page = |bank: u8| bank & !32 | value & 32;
        match usize::from(self.mode & 7) {
            i @ 0..=1 => {
                for bank in &mut self.chr[2 * i..2 * i + 2] {
                    *bank = page(*bank);
                }
            }
            i @ 2..=5 => self.chr[i + 2] = page(self.chr[i + 2]),
            _ => {}
        }
        if self.page_bit(self.count) != before {
            self.count ^= FETCHED_OTHER | SHOWN_OTHER;
        }
    }

    /// Mapper 95: a pattern fetch selects its page's nametable, but only if the
    /// bit differs from the last fetch's. Returns whether the nametable moved.
    fn fetch_page(&mut self, page: u8) -> bool {
        let old = self.page_bit(self.count);
        let fetched = old ^ u8::from(self.count & FETCHED_OTHER != 0);
        let shown = old ^ u8::from(self.count & SHOWN_OTHER != 0);
        let bit = self.page_bit(page);
        let stale = bit == fetched && bit != shown;
        self.count = page | if stale { SHOWN_OTHER } else { 0 };
        bit != fetched && bit != shown
    }

    /// Mapper 118: record the nametable CHR page `page` selects when accessed.
    pub(super) fn set_page_table(&mut self, page: usize, table: bool) {
        self.reload = self.reload & !(1 << page) | u8::from(table) << page;
    }

    /// Mapper 118: the nametable the last PPU access selected. Until the next
    /// one, it outlives a change to its CHR page.
    pub(super) fn fetched_table(&self) -> bool {
        self.reload >> (self.count & 7) & 1 != 0
    }

    pub(super) fn observe(&mut self, mapper: u16, addr: u16) -> bool {
        let next = match mapper {
            9 | 10 if matches!(addr & 0xeff0, 0x0fd0 | 0x0fe0) => {
                let bit = 1 << ((addr >> 12) & 1);
                if addr & 32 != 0 {
                    self.count | bit
                } else {
                    self.count & !bit
                }
            }
            95 if addr < 8192 => return self.fetch_page((addr >> 10) as u8),
            118 => {
                self.count = (addr >> 10) as u8 & 7;
                return false;
            }
            96 if addr & 0x3000 == 0x2000 => (addr >> 8) as u8 & 3,
            _ => return false,
        };
        std::mem::replace(&mut self.count, next) != next
    }

    fn write_vrc2(&mut self, mapper: u16, addr: u16, value: u8) {
        let region = usize::from(addr >> 12);
        match region {
            8 | 10 => self.prg[(region - 8) / 2] = value & 63,
            9 => self.mode = value,
            11..=14 => {
                let (high, odd) = if mapper == 23 { (1, 2) } else { (2, 1) };
                let slot = (region - 11) * 2 + usize::from(addr & odd != 0);
                // VRC2a leaves the low CHR address line disconnected.
                let shift = u8::from(mapper == 22);
                let bank = &mut self.chr[slot];
                if addr & high == 0 {
                    *bank = (*bank & !(15 >> shift)) | ((value & 15) >> shift);
                } else {
                    *bank = (*bank & (15 >> shift)) | (value << (4 - shift));
                }
            }
            _ => {}
        }
    }

    fn write_x1(&mut self, mapper: u16, addr: u16, value: u8) {
        match addr {
            0x7ef0 | 0x7ef1 => {
                let mask = if mapper == 80 { 0x3f } else { 0x7f };
                self.chr[usize::from(addr & 1)] = value >> 1 & mask;
            }
            0x7ef2..=0x7ef5 => self.chr[usize::from(addr - 0x7ef2) + 4] = value,
            0x7ef6 => self.mode = value,
            0x7efa..=0x7eff if mapper == 80 => self.prg[usize::from(addr - 0x7efa) / 2] = value,
            0x7efa..=0x7efc => self.prg[usize::from(addr - 0x7efa)] = value >> 2,
            _ => {}
        }
    }

    fn write_taito(&mut self, mapper: u16, addr: u16, value: u8) {
        let index = usize::from(addr & 3);
        match addr & 0xf003 {
            0x8000 | 0x8001 => {
                if mapper == 33 && index == 0 {
                    self.mode = value;
                }
                self.prg[index] = value & 63;
            }
            0x8002 | 0x8003 => self.chr[index - 2] = value,
            0xa000..=0xa003 => self.chr[index + 4] = value,
            _ if mapper != 48 => {}
            0xc000 => self.reload = value,
            0xc001 => self.count = self.reload,
            0xc002 => self.enabled = true,
            0xc003 => {
                self.enabled = false;
                self.irq = false;
            }
            0xe000 => self.mode = value,
            _ => {}
        }
    }

    pub(super) fn clock(&mut self) {
        if self.enabled {
            self.count = self.count.wrapping_add(1);
            if self.count == 0 {
                self.irq = true;
                self.enabled = false;
            }
        }
    }
}
