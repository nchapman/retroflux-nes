//! Direct-bank boards. Behavioral reference: FCEUmm fb919fb, boards/
//! 32.c, 33.c, vrc1.c, 206_486.c and n106.c (mapper 210 only).
//! Keep raw register values: writes to a mode register can reinterpret them.

use crate::rom::Mirroring;
use crate::snapshot::snapshot_record;

#[derive(Clone, Debug, Default)]
pub(super) struct Banks {
    prg: [u8; 3],
    chr: [u8; 8],
    mode: u8,
    // TC0690 scanline counter, independent of the MMC3 counter.
    reload: u8,
    count: u8,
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
            33 | 48 => banks.mode = 0x40, // horizontal until programmed
            206 => banks.prg[1] = 1,
            210 => banks.mode = 4, // header mirroring until the first $E000 write
            _ => {}
        }
        banks
    }

    pub(super) fn mirroring(&self, mapper: u16, header: Mirroring) -> Mirroring {
        let horizontal = match mapper {
            32 | 75 => self.mode & 1 != 0,
            33 | 48 => self.mode & 0x40 != 0,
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
        let last = len / 8192 - 1;
        match slot {
            3 => last,
            2 if !matches!(mapper, 75 | 210) => last - 1,
            _ => usize::from(self.prg[slot]),
        }
    }

    pub(super) fn chr_bank(&self, mapper: u16, addr: u16) -> (usize, usize) {
        let page = usize::from(addr >> 10 & 7);
        match mapper {
            33 | 48 | 206 if page < 4 => (usize::from(self.chr[page / 2]), 2048),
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
            32 | 75 => match region {
                8 | 10 => self.prg[usize::from((region - 8) / 2)] = value,
                12 if mapper == 75 => self.prg[2] = value,
                9 => self.mode = value,
                11 if mapper == 32 => self.chr[usize::from(addr & 7)] = value,
                14 | 15 if mapper == 75 => self.chr[usize::from(region & 1)] = value & 15,
                _ => {}
            },
            33 | 48 => self.write_taito(mapper, addr, value),
            206 if addr & 1 == 0 => self.mode = value & 7,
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
