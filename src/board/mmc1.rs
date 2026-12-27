use crate::rom::Mirroring;
use crate::snapshot::snapshot_record;

/// MMC1 serial register state.
#[derive(Clone, Debug)]
pub(super) struct Mmc1 {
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
    /// Registers after power-on. A soft reset keeps the serial state.
    pub(super) const fn power() -> Self {
        Self {
            regs: [0x0c, 0, 0, 0],
            buffer: 0,
            shift: 0,
            lreset: 0,
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.shift < 5 && self.buffer < (1 << self.shift) && self.regs.iter().all(|&v| v < 32)
    }

    /// Whether a write of `value` at CPU cycle `ts` changes the mapping: a
    /// reset write or the fifth bit of a register, outside the ignored window.
    pub(super) fn syncs(&self, value: u8, ts: u64) -> bool {
        !self.ignored(ts) && (value & 0x80 != 0 || self.shift == 4)
    }

    /// Whether the reference drops writes at CPU cycle `ts`: the two cycles
    /// after a reset write.
    fn ignored(&self, ts: u64) -> bool {
        ts < self.lreset.wrapping_add(2)
    }

    /// Take one serial write to `$8000-$FFFF`.
    pub(super) fn write(&mut self, addr: u16, value: u8, ts: u64) {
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

    /// The 8 KiB PRG RAM bank MMC1 maps at `$6000` (SOROM and SXROM bank it).
    pub(super) fn wram_bank(&self, ram_len: usize) -> usize {
        match ram_len {
            n if n > 16 * 1024 => usize::from((self.regs[1] >> 2) & 3),
            n if n > 8 * 1024 => usize::from((self.regs[1] >> 3) & 1),
            _ => 0,
        }
    }

    /// The 16 KiB PRG bank MMC1 shows at `addr` (`$8000-$FFFF`): the control
    /// register's bits 2-3 pick the layout, with bit 4 of the CHR bank 0
    /// register (SUROM's 256 KiB select) offsetting it. Banks mask to the image.
    pub(super) fn prg_bank(&self, addr: u16, prg_len: usize) -> usize {
        let [ctrl, chr0, _, prg] = self.regs;
        let offs = usize::from(chr0 & 0x10);
        let bank = match (ctrl & 0x0c, addr < 0xc000) {
            (0x0c, true) | (0x08, false) => usize::from(prg) + offs,
            (0x0c, false) => 0xf + offs,
            (0x08, true) => offs,
            (_, true) => usize::from(prg & !1) + offs,
            (_, false) => usize::from(prg & !1) + offs + 1,
        };
        bank & (prg_len >> 14).wrapping_sub(1) & 0x1f
    }

    // The competition board sees both CHR page selects in order; the
    // second one leaves the outer PRG bank and timer gate on the pins.
    pub(super) fn competition_pins(&self) -> [u8; 2] {
        if self.regs[0] & 16 == 0 {
            [self.regs[1] & 30, self.regs[1] | 1]
        } else {
            [self.regs[1], self.regs[2]]
        }
    }

    pub(super) fn ram_enabled(&self) -> bool {
        self.regs[3] & 0x10 == 0
    }

    pub(super) fn mirroring(&self) -> Mirroring {
        match self.regs[0] & 3 {
            0 => Mirroring::SingleScreen0,
            1 => Mirroring::SingleScreen1,
            2 => Mirroring::Vertical,
            _ => Mirroring::Horizontal,
        }
    }

    pub(super) fn chr_bank(&self, addr: u16) -> (usize, usize) {
        if self.regs[0] & 0x10 != 0 {
            let bank = self.regs[if addr & 0x1000 == 0 { 1 } else { 2 }];
            (usize::from(bank), 0x1000)
        } else {
            (usize::from(self.regs[1] >> 1), 0x2000)
        }
    }
}
