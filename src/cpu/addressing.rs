//! Data operands for the specialized opcode arms. Mode and access are constant
//! per opcode; only the bus and register values are live at execution time.

use super::{Bus, Cpu};

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Imm,
    Zp,
    ZpX,
    ZpY,
    Abs,
    AbsX,
    AbsY,
    IndirectX,
    IndirectY,
}

pub(super) enum Access {
    Read,
    Write, // includes read-modify-write
}

impl Cpu {
    #[inline(always)]
    pub(super) fn read_op(
        &mut self,
        bus: &mut impl Bus,
        mode: Mode,
        apply: impl FnOnce(&mut Self, u8),
    ) {
        let value = if matches!(mode, Mode::Imm) {
            self.fetch(bus)
        } else {
            let addr = self.address(bus, mode, Access::Read);
            bus.read(addr, self.ts)
        };
        apply(self, value);
    }

    #[inline(always)]
    pub(super) fn nop_read(&mut self, bus: &mut impl Bus, mode: Mode) {
        self.read_op(bus, mode, |_, _| {});
    }

    #[inline(always)]
    pub(super) fn write_op(&mut self, bus: &mut impl Bus, mode: Mode, value: u8) {
        let addr = self.address(bus, mode, Access::Write);
        bus.write(addr, value, self.ts);
    }

    #[inline(always)]
    pub(super) fn masked_store(&mut self, bus: &mut impl Bus, mode: Mode, value: u8) {
        let (base, addr) = self.indexed_address(bus, mode, Access::Write);
        let mask = ((base >> 8) as u8).wrapping_add(1);
        bus.write(addr, value & mask, self.ts);
    }

    #[inline(always)]
    pub(super) fn address(&mut self, bus: &mut impl Bus, mode: Mode, access: Access) -> u16 {
        match mode {
            Mode::Imm => unreachable!("immediate operand has no data address"),
            Mode::Zp => self.fetch(bus) as u16,
            Mode::ZpX => self.indexed_zp(bus, self.x),
            Mode::ZpY => self.indexed_zp(bus, self.y),
            Mode::Abs => self.abs(bus),
            Mode::IndirectX => {
                let ptr = self.indexed_zp(bus, self.x);
                self.read_pointer(bus, ptr)
            }
            Mode::AbsX | Mode::AbsY | Mode::IndirectY => self.indexed_address(bus, mode, access).1,
        }
    }

    fn indexed_zp(&mut self, bus: &mut impl Bus, index: u8) -> u16 {
        let base = self.fetch(bus);
        bus.read(base as u16, self.ts);
        base.wrapping_add(index) as u16
    }

    // Preserve the unindexed page for AHX, SHX, SHY and TAS.
    #[inline(always)]
    fn indexed_address(&mut self, bus: &mut impl Bus, mode: Mode, access: Access) -> (u16, u16) {
        let (base, index) = match mode {
            Mode::AbsX => (self.abs(bus), self.x),
            Mode::AbsY => (self.abs(bus), self.y),
            Mode::IndirectY => {
                let ptr = self.fetch(bus);
                (self.read_pointer(bus, ptr as u16), self.y)
            }
            _ => unreachable!("expected a 16-bit base plus index"),
        };
        let addr = base.wrapping_add(index as u16);
        // Stores and RMW include the read in their base cycles, even when
        // the uncorrected address is already the final address.
        if matches!(access, Access::Write) {
            bus.read(retroflux_cpu::add_in_page(base, index), self.ts);
        } else if (base ^ addr) & 0xff00 != 0 {
            // fb919fb x6502.c flips bit 8 of the final address, which is the
            // unindexed page only when that page is even.
            bus.read(addr ^ 0x100, self.ts);
            self.ts += 1;
        }
        (base, addr)
    }

    // Both zero-page pointers and JMP ($xxff) wrap within the original page.
    fn read_pointer(&self, bus: &mut impl Bus, ptr: u16) -> u16 {
        let lo = bus.read(ptr, self.ts);
        let next = retroflux_cpu::add_in_page(ptr, 1);
        let hi = bus.read(next, self.ts);
        u16::from_le_bytes([lo, hi])
    }

    pub(super) fn jmp_indirect(&mut self, bus: &mut impl Bus) {
        let ptr = self.abs(bus);
        self.pc = self.read_pointer(bus, ptr);
    }
}
