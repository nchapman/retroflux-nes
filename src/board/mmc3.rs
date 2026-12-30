use crate::rom::Mirroring;
use crate::snapshot::snapshot_record;

/// MMC3 register state.
#[derive(Clone, Debug)]
pub(super) struct Mmc3 {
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
    pub(super) irq: bool,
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
    pub(super) const fn power(mirroring: Mirroring) -> Self {
        Self {
            cmd: 0,
            regs: [0, 2, 4, 5, 6, 7, 0, 1],
            a000: !matches!(mirroring, Mirroring::Vertical) as u8,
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
    pub(super) const fn reset(&mut self) {
        self.cmd = 0;
        self.regs = [0, 2, 4, 5, 6, 7, 0, 1];
        self.count = 0;
        self.latch = 0;
        self.irq_enable = false;
    }

    /// The 8 KiB PRG bank MMC3 shows at `addr` (`$8000-$FFFF`): the bank
    /// register the bank select's PRG mode bit places there, the second-last
    /// bank opposite it, and the last bank at `$E000`. Banks mask to the image.
    pub(super) fn prg_bank(&self, addr: u16, prg_len: usize) -> usize {
        let regs = &self.regs;
        let mode = self.cmd & 0x40 != 0;
        let bank = match (addr & 0xe000, mode) {
            (0x8000, false) | (0xc000, true) => regs[6],
            (0x8000, true) | (0xc000, false) => 0x7e,
            (0xa000, _) => regs[7],
            _ => 0x7f,
        };
        usize::from(bank & 0x7f) & (prg_len >> 13).wrapping_sub(1) & 0x3f
    }

    /// The 1 KiB CHR bank MMC3 shows at PPU `addr` (`$0000-$1FFF`): bank
    /// registers 0 and 1 each cover a 2 KiB pair, 2 to 5 single banks, and the
    /// bank select's CHR mode bit swaps the pairs with the four singles.
    pub(super) fn chr_bank(&self, addr: u16) -> u8 {
        let regs = self.regs;
        let swap = usize::from(self.cmd & 0x80 != 0) << 12;
        match (addr as usize ^ swap) & 0x1c00 {
            0x0000 => regs[0] & !1,
            0x0400 => regs[0] | 1,
            0x0800 => regs[1] & !1,
            0x0c00 => regs[1] | 1,
            0x1000 => regs[2],
            0x1400 => regs[3],
            0x1800 => regs[4],
            _ => regs[5],
        }
    }

    /// Take an MMC3 register write; the address parity selects the register.
    pub(super) fn write(&mut self, addr: u16, value: u8) {
        match addr & 0xe001 {
            0x8000 => self.cmd = value,
            0x8001 => self.regs[(self.cmd & 7) as usize] = value,
            0xa000 => self.a000 = value,
            0xa001 => self.a001 = value,
            0xc000 => self.latch = value,
            0xc001 => self.reload = true,
            0xe000 => {
                self.irq = false;
                self.irq_enable = false;
            }
            0xe001 => self.irq_enable = true,
            _ => {}
        }
    }

    pub(super) fn mirroring(&self) -> Mirroring {
        if self.a000 & 1 != 0 {
            Mirroring::Horizontal
        } else {
            Mirroring::Vertical
        }
    }

    pub(super) fn syncs(&self, addr: u16, value: u8) -> bool {
        match addr & 0xe001 {
            0x8000 => (value ^ self.cmd) & 0xc0 != 0,
            0x8001 | 0xa000 => true,
            _ => false,
        }
    }

    /// First 1 KiB CHR page a write remaps, if any.
    pub(super) fn first_chr_page(&self, addr: u16, value: u8) -> Option<usize> {
        let page = |cmd: u8, slot: usize| slot ^ if cmd & 0x80 != 0 { 4 } else { 0 };
        match (addr & 0xe001, usize::from(self.cmd & 7)) {
            (0x8000, _) if (value ^ self.cmd) & 0x80 != 0 => Some(page(value, 0)),
            (0x8001, reg @ 0..=1) => Some(page(self.cmd, reg * 2)),
            (0x8001, reg @ 2..=5) => Some(page(self.cmd, reg + 2)),
            _ => None,
        }
    }

    pub(super) fn clock(&mut self) {
        if self.count == 0 || self.reload {
            self.count = self.latch;
            self.reload = false;
        } else {
            self.count -= 1;
        }
        if self.count == 0 && self.irq_enable {
            self.irq = true;
        }
    }
}
