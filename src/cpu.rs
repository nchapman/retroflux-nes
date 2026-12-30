//! Cycle-accurate 2A03 CPU (6502 without decimal mode).
//!
//! Timing follows the reference: an instruction's base cycle count is added
//! before its bus accesses, the sound hook runs at that base boundary, and
//! page-cross / branch penalties are added during execution. Reset vector
//! reads cost no cycles. Interrupt sequences add seven cycles and fold into
//! the next instruction's sound hook.
//!
//! Control flow reference: FCEUmm fb919fb src/x6502.c and src/ops.h,
//! both Copyright (C) 2002 Xodnizel, GPL-2.0-or-later.

/// Bus operations the CPU performs. The machine implements this over RAM,
/// registers, the PPU, the APU and the cartridge.
pub trait Bus {
    /// Scope store attribution to instruction execution, excluding interrupt entry.
    #[cfg(feature = "watch")]
    fn instruction_pc(&mut self, _pc: Option<u16>) {}
    /// Read a byte at `addr`; `ts` is the current CPU cycle timestamp.
    fn read(&mut self, addr: u16, ts: u64) -> u8;
    /// Start an instruction; a bus may also look ahead in immutable memory.
    fn opcode(&mut self, pc: u16, ts: u64) -> u8 {
        self.read(pc, ts)
    }
    /// Fetch one operand byte at its normal bus timestamp.
    fn operand_byte(&mut self, pc: u16, ts: u64) -> u8 {
        self.read(pc, ts)
    }
    /// Fetch consecutive operand bytes, with wrap at the end of the address space.
    fn operand_word(&mut self, pc: u16, ts: u64) -> u16 {
        u16::from_le_bytes([self.read(pc, ts), self.read(pc.wrapping_add(1), ts)])
    }
    /// Write a byte at `addr`.
    fn write(&mut self, addr: u16, value: u8, ts: u64);
    /// Accumulate `cycles` since the last hook at timestamp `ts`. Returns the
    /// CPU cycles consumed by any DMC DMA fetch triggered inside the hook.
    fn sound_tick(&mut self, cycles: u32, ts: u64) -> u32;
}

mod addressing;
mod dispatch;
mod idle;

use crate::snapshot::snapshot_record;
use addressing::{Access, Mode};
use retroflux_cpu::Word;

const C: u8 = 0x01;
const Z: u8 = 0x02;
const I: u8 = 0x04;
const D: u8 = 0x08;
const B: u8 = 0x10;
const U: u8 = 0x20;
const V: u8 = 0x40;
const N: u8 = 0x80;

/// Base cycle counts per opcode, matching the reference table.
#[rustfmt::skip]
const CYC: [u8; 256] = [
    7,6,2,8,3,3,5,5,3,2,2,2,4,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
    6,6,2,8,3,3,5,5,4,2,2,2,4,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
    6,6,2,8,3,3,5,5,3,2,2,2,3,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
    6,6,2,8,3,3,5,5,4,2,2,2,5,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
    2,6,2,6,3,3,3,3,2,2,2,2,4,4,4,4,
    2,6,2,6,4,4,4,4,2,5,2,5,5,5,5,5,
    2,6,2,6,3,3,3,3,2,2,2,2,4,4,4,4,
    2,5,2,5,4,4,4,4,2,4,2,4,4,4,4,4,
    2,6,2,8,3,3,5,5,2,2,2,2,4,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
    2,6,2,8,3,3,5,5,2,2,2,2,4,4,6,6,
    2,5,2,8,4,4,6,6,2,4,2,7,4,4,7,7,
];

enum Interrupt {
    Nmi,
    Irq,
    Brk,
}

// A jammed CPU and a late mask change are mutually exclusive. Preserve the
// v1 jam flag's byte and its original 0/1 meanings in existing snapshots.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Boundary {
    Ready = 0,
    Jammed = 1,
    MaskChanged = 2,
}

impl crate::snapshot::Pack for Boundary {
    fn size(&self) -> usize {
        1
    }
    fn put(&self, w: &mut crate::snapshot::Writer) -> crate::snapshot::Result<()> {
        (*self as u8).put(w)
    }
    fn get(&mut self, r: &mut crate::snapshot::Reader) -> crate::snapshot::Result<()> {
        *self = match r.read::<u8>()? {
            0 => Self::Ready,
            1 => Self::Jammed,
            2 => Self::MaskChanged,
            _ => return Err(crate::snapshot::SnapshotError::Value("CPU boundary")),
        };
        Ok(())
    }
}

/// The 2A03 register file and timing state.
#[derive(Clone, Debug)]
pub struct Cpu {
    /// Accumulator.
    pub a: u8,
    /// X index.
    pub x: u8,
    /// Y index.
    pub y: u8,
    /// Stack pointer.
    pub s: u8,
    /// Processor status flags.
    pub p: u8,
    /// Program counter.
    pub pc: u16,
    /// CPU cycle timestamp since power-on; it only ever grows (`hook_ts` tracks it).
    pub ts: u64,
    pub(crate) hook_ts: u64,
    /// Edge-triggered NMI request from the PPU.
    pub nmi_pending: bool,
    /// NMI requested by enabling it during vblank: one more instruction runs first.
    pub nmi_delayed: bool,
    /// Level-sensitive IRQ line (APU frame counter and mapper).
    pub irq_line: bool,
    reset_pending: bool,
    boundary: Boundary,
}

impl Default for Cpu {
    fn default() -> Self {
        Self::power()
    }
}

snapshot_record!(Cpu {
    a,
    x,
    y,
    s,
    p,
    pc,
    ts,
    hook_ts,
    nmi_pending,
    nmi_delayed,
    irq_line,
    reset_pending,
    boundary,
});

impl Cpu {
    /// Power-on state: registers cleared, S=$FD, reset asserted.
    pub fn power() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            s: 0xfd,
            p: 0,
            pc: 0,
            ts: 0,
            hook_ts: 0,
            nmi_pending: false,
            nmi_delayed: false,
            irq_line: false,
            reset_pending: true,
            boundary: Boundary::Ready,
        }
    }

    /// Assert a soft reset (serviced on the next step).
    pub fn reset(&mut self) {
        self.reset_pending = true;
    }

    fn set_zn(&mut self, value: u8) {
        self.p &= !(Z | N);
        if value == 0 {
            self.p |= Z;
        }
        self.p |= value & N;
    }

    fn push(&mut self, bus: &mut impl Bus, value: u8) {
        bus.write(0x0100 | self.s as u16, value, self.ts);
        self.s = self.s.wrapping_sub(1);
    }

    fn pull(&mut self, bus: &mut impl Bus) -> u8 {
        self.s = self.s.wrapping_add(1);
        bus.read(0x0100 | self.s as u16, self.ts)
    }

    fn push_pc(&mut self, bus: &mut impl Bus) {
        let [hi, lo] = self.pc.to_be_bytes();
        self.push(bus, hi);
        self.push(bus, lo);
    }

    fn pull_pc(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = self.pull(bus);
        let hi = self.pull(bus);
        u16::from_le_bytes([lo, hi])
    }

    fn load_vector(&mut self, bus: &mut impl Bus, vector: u16) {
        let lo = bus.read(vector, self.ts);
        let hi = bus.read(vector + 1, self.ts);
        self.pc = u16::from_le_bytes([lo, hi]);
    }

    fn enter_interrupt(&mut self, bus: &mut impl Bus, source: Interrupt) {
        let (vector, status) = match source {
            Interrupt::Nmi => (0xfffa, self.p & !B),
            Interrupt::Irq => (0xfffe, self.p & !B),
            Interrupt::Brk => {
                // The opcode already paid seven cycles. Skip the padding byte
                // without a read and mark only the stacked copy of P.
                self.pc = self.pc.wrapping_add(1);
                (0xfffe, self.p | B)
            }
        };
        self.push_pc(bus);
        self.push(bus, status | U);
        self.p |= I;
        self.load_vector(bus, vector);
    }

    // CLI, SEI and PLP change I after the interrupt poll. Only a transition
    // matters: for one boundary, sample the opposite of the live bit. RTI
    // restores P early enough to use its new mask immediately.
    fn set_status_late(&mut self, status: u8) {
        if (self.p ^ status) & I != 0 {
            self.boundary = Boundary::MaskChanged;
        }
        self.p = status;
    }

    #[inline]
    fn irq_pending(&self) -> bool {
        self.irq_line & ((self.p & I == 0) ^ (self.boundary == Boundary::MaskChanged))
    }

    // A delayed NMI needs a boundary even before it takes the vector.
    #[inline]
    fn needs_poll(&self) -> bool {
        self.reset_pending | self.nmi_delayed | self.nmi_pending | self.irq_pending()
    }

    pub(crate) fn can_idle(&self) -> bool {
        self.boundary == Boundary::Ready && !self.needs_poll()
    }

    /// Execute one instruction (or interrupt), returning cycles consumed.
    #[inline(always)]
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let start = self.ts;
        if self.needs_poll() && self.service_interrupt(bus) {
            return (self.ts - start) as u32;
        }
        if self.boundary == Boundary::MaskChanged {
            self.boundary = Boundary::Ready;
        }
        let op = bus.opcode(self.pc, self.ts);
        let base = CYC[op as usize] as u64;
        self.ts += base;
        let temp = self.ts.saturating_sub(self.hook_ts);
        self.hook_ts = self.ts;
        let dma = bus.sound_tick(temp as u32, self.ts);
        if dma != 0 {
            self.ts += dma as u64;
        }
        #[cfg(feature = "watch")]
        bus.instruction_pc(Some(self.pc));
        self.pc = self.pc.wrapping_add(1);
        self.exec(op, bus);
        #[cfg(feature = "watch")]
        bus.instruction_pc(None);
        (self.ts - start) as u32
    }

    #[inline(never)]
    fn service_interrupt(&mut self, bus: &mut impl Bus) -> bool {
        if self.reset_pending {
            self.load_vector(bus, 0xfffc);
            self.p = I;
            self.boundary = Boundary::Ready;
            // The reference's reset replaces every pending interrupt request.
            self.nmi_pending = false;
            self.nmi_delayed = false;
            self.reset_pending = false;
            return true;
        }
        if self.nmi_delayed {
            // Converted to a plain NMI request; the instruction still executes.
            self.nmi_delayed = false;
            self.nmi_pending = true;
            return false;
        }
        if self.boundary == Boundary::Jammed {
            return false;
        }
        let source = if std::mem::take(&mut self.nmi_pending) {
            Interrupt::Nmi
        } else {
            // The only remaining reason for needs_poll() is an unmasked IRQ.
            debug_assert!(self.irq_pending());
            Interrupt::Irq
        };
        // No sound hook until the handler's first opcode.
        self.ts += 7;
        self.boundary = Boundary::Ready;
        self.enter_interrupt(bus, source);
        true
    }

    #[inline(always)]
    fn fetch(&mut self, bus: &mut impl Bus) -> u8 {
        let v = bus.operand_byte(self.pc, self.ts);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    #[inline(always)]
    fn abs(&mut self, bus: &mut impl Bus) -> u16 {
        let word = bus.operand_word(self.pc, self.ts);
        self.pc = self.pc.wrapping_add(2);
        word
    }

    /// KIL: the reference charges the opcode plus 255 cycles and refetches it
    /// (the PC is left on the opcode); interrupts stay masked until reset.
    fn jam(&mut self) {
        self.boundary = Boundary::Jammed;
        self.pc = self.pc.wrapping_sub(1);
        self.ts += 255;
    }

    fn branch_taken(&self, flag: usize, set: bool) -> bool {
        let mask = [N, V, C, Z][flag];
        (self.p & mask != 0) == set
    }

    fn branch_penalty(fallthrough: u16, target: u16) -> u64 {
        1 + u64::from((fallthrough ^ target) & 0xff00 != 0)
    }

    fn branch(&mut self, bus: &mut impl Bus, flag: usize, set: bool) {
        // Keep the operand read even on fall-through: it drives open bus.
        let disp = self.fetch(bus) as i8;
        if self.branch_taken(flag, set) {
            let target = self.pc.wrapping_add_signed(i16::from(disp));
            self.ts += Self::branch_penalty(self.pc, target);
            self.pc = target;
        }
    }
}

#[derive(Clone, Copy)]
enum Modify {
    Asl,
    Rol,
    Lsr,
    Ror,
    Dec,
    Inc,
}

impl Cpu {
    fn set_carry(&mut self, carry: bool) {
        self.p = (self.p & !C) | u8::from(carry);
    }

    fn arithmetic(&mut self, value: u8, carry: bool, overflow: bool) {
        self.set_carry(carry);
        self.p = (self.p & !V) | if overflow { V } else { 0 };
        self.lda(value);
    }

    // D is stored but the 2A03 always uses binary arithmetic.
    fn adc(&mut self, x: u8) {
        let sum = self.a.add_flags(x, self.p & C != 0, 0);
        self.arithmetic(sum.value, sum.carry, sum.overflow);
    }

    fn sbc(&mut self, x: u8) {
        // C means no borrow on both input and output.
        let diff = self.a.sub_flags(x, self.p & C == 0, 0);
        self.arithmetic(diff.value, !diff.borrow, diff.overflow);
    }

    // AXS also writes the comparison result to X.
    fn compare(&mut self, reg: u8, x: u8) -> u8 {
        let diff = reg.sub_flags(x, false, 0);
        self.set_carry(!diff.borrow);
        self.set_zn(diff.value);
        diff.value
    }

    fn cmp_reg(&mut self, reg: u8, x: u8) {
        self.compare(reg, x);
    }

    fn bit(&mut self, x: u8) {
        let (nv, zero) = bit_flags(self.a, x);
        self.p = (self.p & !(Z | V | N)) | nv | if zero { Z } else { 0 };
    }

    #[inline(always)]
    fn modify(&mut self, kind: Modify, x: u8) -> u8 {
        let incoming = match kind {
            Modify::Rol | Modify::Ror => self.p & C,
            _ => 0,
        };
        let result = match kind {
            Modify::Asl | Modify::Rol => {
                self.set_carry(x.high_bit());
                (x << 1) | incoming
            }
            Modify::Lsr | Modify::Ror => {
                self.set_carry(x & 1 != 0);
                (x >> 1) | (incoming << 7)
            }
            Modify::Dec => x.wrapping_sub(1),
            Modify::Inc => x.wrapping_add(1),
        };
        self.set_zn(result);
        result
    }

    #[inline(always)]
    fn rmw_mem(&mut self, bus: &mut impl Bus, mode: Mode, kind: Modify, composite: bool) {
        let addr = self.address(bus, mode, Access::Write);
        let x = bus.read(addr, self.ts);
        bus.write(addr, x, self.ts);
        let result = self.modify(kind, x);
        if composite {
            // RRA feeds ROR's outgoing carry into ADC. INC leaves C for ISB.
            match kind {
                Modify::Asl => self.lda(self.a | result),    // SLO
                Modify::Rol => self.lda(self.a & result),    // RLA
                Modify::Lsr => self.lda(self.a ^ result),    // SRE
                Modify::Ror => self.adc(result),             // RRA
                Modify::Dec => self.cmp_reg(self.a, result), // DCP
                Modify::Inc => self.sbc(result),             // ISB
            }
        }
        bus.write(addr, result, self.ts);
    }

    fn lda(&mut self, x: u8) {
        self.a = x;
        self.set_zn(x);
    }

    fn ldx(&mut self, x: u8) {
        self.x = x;
        self.set_zn(x);
    }

    fn ldy(&mut self, x: u8) {
        self.y = x;
        self.set_zn(x);
    }

    fn jsr(&mut self, bus: &mut impl Bus) {
        let lo = self.fetch(bus);
        // The return address points at the high operand. Stack writes can
        // alias it, so the second fetch must wait until after both pushes.
        self.push_pc(bus);
        let hi = self.fetch(bus);
        self.pc = u16::from_le_bytes([lo, hi]);
    }

    fn anc(&mut self, x: u8) {
        self.lda(self.a & x);
        self.set_carry(self.a.high_bit());
    }

    fn alr(&mut self, x: u8) {
        self.a = self.modify(Modify::Lsr, self.a & x);
    }

    fn arr(&mut self, x: u8) {
        // ARR takes C from result bit 6 and V from bit 6 XOR bit 5.
        self.a = self.modify(Modify::Ror, self.a & x);
        self.set_carry(self.a & 0x40 != 0);
        self.p = (self.p & !V) | ((self.a ^ (self.a << 1)) & V);
    }

    fn axs(&mut self, x: u8) {
        self.x = self.compare(self.a & self.x, x);
    }

    fn lax(&mut self, x: u8) {
        self.x = x;
        self.lda(x);
    }
}

// BIT copies N and V directly from memory; only Z sees the masked byte.
fn bit_flags<W: Word<Bits = u8> + Clone>(a: W, operand: W) -> (W, W::Flag) {
    let nv = operand.clone() & W::constant(N | V);
    (nv, (a & operand).is_zero())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq)]
    enum Event {
        Read(u16, u64),
        Write(u16, u8, u64),
        Tick(u32, u64),
    }
    use Event::{Read, Tick, Write};

    struct RamBus {
        ram: Vec<u8>,
        ticks: u32,
        dma: u32,
        events: Vec<Event>,
    }

    impl RamBus {
        fn new() -> Self {
            Self {
                ram: vec![0; 65536],
                ticks: 0,
                dma: 0,
                events: Vec::new(),
            }
        }
        fn load(&mut self, addr: u16, code: &[u8]) {
            for (i, &b) in code.iter().enumerate() {
                self.ram[addr as usize + i] = b;
            }
        }
        fn reset_vector(&mut self, addr: u16) {
            self.ram[0xfffc] = addr as u8;
            self.ram[0xfffd] = (addr >> 8) as u8;
        }
    }

    impl Bus for RamBus {
        fn read(&mut self, addr: u16, ts: u64) -> u8 {
            self.events.push(Read(addr, ts));
            self.ram[addr as usize]
        }
        fn write(&mut self, addr: u16, value: u8, ts: u64) {
            self.events.push(Write(addr, value, ts));
            self.ram[addr as usize] = value;
        }
        fn sound_tick(&mut self, cycles: u32, ts: u64) -> u32 {
            self.events.push(Tick(cycles, ts));
            self.ticks += cycles;
            std::mem::take(&mut self.dma)
        }
    }

    fn boot(code: &[u8]) -> (Cpu, RamBus) {
        let mut bus = RamBus::new();
        bus.load(0x8000, code);
        bus.reset_vector(0x8000);
        let mut cpu = Cpu::power();
        cpu.step(&mut bus); // service reset
        bus.events.clear();
        (cpu, bus)
    }

    fn zn(value: u8) -> u8 {
        match value {
            0 => Z,
            1..=127 => 0,
            _ => N,
        }
    }

    #[test]
    fn binary_adc_and_sbc_ignore_decimal_and_replace_all_four_flags() {
        let mut cpu = Cpu::power();
        for (a, x, p) in retroflux_cpu::byte_cases([0, C, !C, u8::MAX]) {
            let carry = i16::from(p & C);
            let (lhs, rhs) = (i16::from(a), i16::from(x));
            let (sa, sx) = (i16::from(a as i8), i16::from(x as i8));
            for (subtract, wide, signed_result) in [
                (false, lhs + rhs + carry, sa + sx + carry),
                (true, lhs - rhs - (1 - carry), sa - sx - (1 - carry)),
            ] {
                cpu.a = a;
                cpu.p = p;
                if subtract {
                    cpu.sbc(x);
                } else {
                    cpu.adc(x);
                }
                let result = wide as u8;
                let mut flags = (p & !(C | V | Z | N)) | zn(result);
                let carry_out = if subtract { wide >= 0 } else { wide > 255 };
                if carry_out {
                    flags |= C;
                }
                if !(-128..=127).contains(&signed_result) {
                    flags |= V;
                }
                assert_eq!(
                    (cpu.a, cpu.p),
                    (result, flags),
                    "a={a} x={x} p={p} subtract={subtract}"
                );
            }
        }
    }

    #[test]
    fn sed_and_cld_only_change_the_stored_decimal_flag() {
        let (mut cpu, mut bus) = boot(&[0xf8, 0x69, 0x07, 0x38, 0xe9, 0x01, 0xd8]);
        cpu.a = 0x09;
        for (a, p) in [
            (0x09, I | D),     // SED
            (0x10, I | D),     // ADC #7, no decimal adjustment
            (0x10, I | D | C), // SEC
            (0x0f, I | D | C), // SBC #1
            (0x0f, I | C),     // CLD
        ] {
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!((cpu.a, cpu.p), (a, p));
        }
    }

    #[test]
    fn compare_and_axs_ignore_carry_and_preserve_overflow() {
        let mut cpu = Cpu::power();
        for (a, x, p) in retroflux_cpu::byte_cases([0, u8::MAX]) {
            let result = a.wrapping_sub(x);
            let flags = (p & !(C | N | Z)) | zn(result) | u8::from(a >= x);
            cpu.a = a;
            cpu.p = p;
            cpu.cmp_reg(a, x);
            assert_eq!((cpu.a, cpu.p), (a, flags), "CMP {a} - {x} p={p}");
            cpu.x = 0xff;
            cpu.p = p;
            cpu.axs(x);
            assert_eq!(
                (cpu.a, cpu.x, cpu.p),
                (a, result, flags),
                "AXS {a} - {x} p={p}"
            );
        }
    }

    #[test]
    fn bit_copies_memory_sign_and_overflow_even_when_the_masked_byte_is_zero() {
        use retroflux_cpu::record::Expr;

        let (nv, zero) = bit_flags(Expr::Input(0), Expr::Input(1));
        for (op, addr, next, cycles) in [(0x24, 0xff, 0x8002, 3), (0x2c, 0x12ff, 0x8003, 4)] {
            let (mut cpu, mut bus) = boot(&[op, 0xff, 0x12]);
            for (a, operand, p) in retroflux_cpu::byte_cases([0, u8::MAX]) {
                bus.events.clear();
                bus.ram[addr] = operand;
                cpu.pc = 0x8000;
                cpu.a = a;
                cpu.p = p;
                let elapsed = cpu.step(&mut bus);

                let expected_nv = [0, V, N, N | V][usize::from(operand >> 6)];
                let expected_z = zn(a & operand) & Z;
                let expected_p = (p & !(N | V | Z)) | expected_nv | expected_z;
                assert_eq!(
                    (cpu.a, cpu.p, cpu.pc, elapsed),
                    (a, expected_p, next, cycles),
                    "BIT ${op:02x} a={a:02x} operand={operand:02x} p={p:02x} {:?}",
                    bus.events
                );
                let read = |i| [a, operand][i];
                assert_eq!(
                    (nv.eval(read), zero.eval(read)),
                    (expected_nv, expected_z != 0),
                    "recorded BIT a={a:02x} operand={operand:02x}"
                );
            }
        }
    }

    #[test]
    fn shifts_and_rotates_use_the_outgoing_bit_for_carry() {
        let (mut cpu, mut bus) = boot(&[0]);
        for a in 0..=u8::MAX {
            for p in [0, C, !C, u8::MAX] {
                let carry = p & C;
                for (op, result, outgoing) in [
                    (0x0a, a.wrapping_mul(2), a >= 128),
                    (0x2a, a.wrapping_mul(2) + carry, a >= 128),
                    (0x4a, a / 2, a & 1 != 0),
                    (0x6a, a / 2 + 128 * carry, a & 1 != 0),
                ] {
                    bus.ram[0x8000] = op;
                    cpu.pc = 0x8000;
                    cpu.a = a;
                    cpu.p = p;
                    assert_eq!(cpu.step(&mut bus), 2);
                    let flags = (p & !(C | N | Z)) | zn(result) | u8::from(outgoing);
                    assert_eq!((cpu.a, cpu.p), (result, flags), "${op:02x} a={a} p={p}");
                }
            }
        }
    }

    #[test]
    fn all_branch_selectors_test_only_their_flag_in_both_directions() {
        for (clear, set, flag) in [
            (0x10, 0x30, N),
            (0x50, 0x70, V),
            (0x90, 0xb0, C),
            (0xd0, 0xf0, Z),
        ] {
            for (op, taken_flags) in [(clear, !flag), (set, flag)] {
                for (p, target, cycles) in [(taken_flags, 0x7fff, 4), (!taken_flags, 0x8002, 2)] {
                    let (mut cpu, mut bus) = boot(&[op, 0xfd]);
                    cpu.p = p;
                    assert_eq!(cpu.step(&mut bus), cycles, "${op:02x} p={p}");
                    assert_eq!((cpu.pc, cpu.p, bus.ticks), (target, p, 2));
                }
            }
        }
    }

    #[test]
    fn tsx_sets_zn_but_txs_preserves_all_flags() {
        for value in [0, 0x7f, 0x80, 0xff] {
            let (mut cpu, mut bus) = boot(&[0x9a, 0xba]);
            cpu.x = value;
            cpu.s = !value;
            cpu.p = u8::MAX;
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!((cpu.x, cpu.s, cpu.p), (value, value, u8::MAX));
            cpu.x = !value;
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!((cpu.x, cpu.s, cpu.p), (value, value, !(Z | N) | zn(value)));
        }
    }

    #[test]
    fn unofficial_composites_write_old_then_modified_byte_and_use_the_result() {
        for (base, memory, a, flags) in [
            (0x00, 2, 0x42, C),        // SLO
            (0x20, 2, 2, C),           // RLA
            (0x40, 0x40, 2, C),        // SRE
            (0x60, 0x40, 0x83, N | V), // RRA uses the outgoing bit
            (0xc0, 0x80, 0x42, N),     // DCP
            (0xe0, 0x82, 0xbf, N | V), // ISB
        ] {
            for (mode, address, cycles) in [
                (0x03, 0x1234, 8),
                (0x07, 0x20, 5),
                (0x0f, 0x1220, 6),
                (0x13, 0x1237, 8),
                (0x17, 0x22, 6),
                (0x1b, 0x1223, 7),
                (0x1f, 0x1222, 7),
            ] {
                let op = base | mode;
                let (mut cpu, mut bus) = boot(&[op, 0x20, 0x12]);
                cpu.a = 0x42;
                cpu.x = 2;
                cpu.y = 3;
                cpu.p = I | D;
                bus.load(0x20, &[0x34, 0x12, 0x34, 0x12]);
                bus.ram[address] = 0x81;
                assert_eq!(u64::from(cpu.step(&mut bus)), cycles, "${op:02x}");
                let addr = address as u16;
                let writes = bus.events.iter().filter(|event| matches!(event, Write(..)));
                assert!(
                    writes.eq(&[Write(addr, 0x81, cycles), Write(addr, memory, cycles)]),
                    "${op:02x} {:?}",
                    bus.events
                );
                assert_eq!(
                    (bus.ram[address], cpu.a, cpu.p),
                    (memory, a, I | D | flags),
                    "${op:02x}"
                );
            }
        }
    }

    #[test]
    fn unofficial_indexed_stores_and_loads_use_the_right_mask_and_stack() {
        for (op, address, value, stack) in [
            (0x97, 0x23, 0xb5, 0xf0),
            (0x93, 0x1223, 0x11, 0xf0),
            (0x9f, 0x1223, 0x11, 0xf0),
            (0x9b, 0x1223, 0x11, 0xb5),
            (0xbb, 0x1223, 0xac, 0xa0),
        ] {
            let (mut cpu, mut bus) = boot(&[op, 0x20, 0x12]);
            cpu.a = 0xf5;
            cpu.x = 0xbf;
            cpu.y = 3;
            cpu.s = 0xf0;
            bus.load(0x20, &[0x20, 0x12]);
            bus.ram[address] = 0xac;
            cpu.step(&mut bus);
            assert_eq!((bus.ram[address], cpu.s), (value, stack), "${op:02x}");
            if op == 0xbb {
                assert_eq!((cpu.a, cpu.x, cpu.p & (N | Z)), (stack, stack, N));
            }
        }
    }

    #[test]
    fn every_opcode_charges_for_its_bus_sequence() {
        // With no crossing or DMA, each memory instruction consumes one base
        // cycle per access (including dummy reads and both RMW writes). Stack
        // and implied operations also have cycles with no guest bus callback.
        for op in 0..=u8::MAX {
            let (mut cpu, mut bus) = boot(&[op, 0, 0]);
            let cycles = cpu.step(&mut bus);
            let accesses = bus
                .events
                .iter()
                .filter(|event| !matches!(event, Tick(..)))
                .count() as u32;
            let internal = match op {
                0x60 => 3,                      // RTS
                0x28 | 0x40 | 0x68 => 2,        // PLP, RTI, PLA
                0x00 | 0x08 | 0x20 | 0x48 => 1, // BRK, PHP, JSR, PHA
                _ => u32::from(accesses == 1),
            };
            assert_eq!(
                bus.ticks,
                accesses + internal,
                "base ${op:02x}: {cpu:?} {:?}",
                bus.events
            );
            let (extra, jammed) = match op {
                0x10 | 0x50 | 0x90 | 0xd0 => (1, false), // taken with reset flags
                0x02 | 0x12 | 0x22 | 0x32 | 0x42 | 0x52 | 0x62 | 0x72 | 0x92 | 0xb2 | 0xd2
                | 0xf2 => (255, true), // KIL
                _ => (0, false),
            };
            assert_eq!(
                (cycles, cpu.boundary == Boundary::Jammed),
                (bus.ticks + extra, jammed),
                "penalty/jam ${op:02x}: {cpu:?} {:?}",
                bus.events
            );
        }
    }

    #[test]
    fn nop_aliases_keep_their_operand_width_and_page_penalty() {
        for (ops, len, cycles) in [
            (&[0xea, 0x1a, 0x3a, 0x5a, 0x7a, 0xda, 0xfa][..], 1, 2),
            (&[0x80, 0x82, 0x89, 0xc2, 0xe2], 2, 2),
            (&[0x04, 0x44, 0x64], 2, 3),
            (&[0x14, 0x34, 0x54, 0x74, 0xd4, 0xf4], 2, 4),
            (&[0x0c], 3, 4),
            (&[0x1c, 0x3c, 0x5c, 0x7c, 0xdc, 0xfc], 3, 5),
        ] {
            for &op in ops {
                let (mut cpu, mut bus) = boot(&[op, 0xff, 0x23]);
                cpu.x = 1;
                cpu.a = 0x52;
                assert_eq!(cpu.step(&mut bus), cycles, "cycles ${op:02x}");
                assert_eq!(cpu.pc, 0x8000 + len, "length ${op:02x}");
                assert_eq!((cpu.a, cpu.x, cpu.y, cpu.p), (0x52, 1, 0, I), "${op:02x}");
            }
        }
    }

    #[test]
    fn unofficial_immediates_use_the_accumulator_and_consume_one_operand() {
        // Initial A=$83, X=$7e and carry set. In particular, XAA and ATX
        // retain the guest's existing unstable-op model rather than ORing $ee.
        for (op, a, x, flags) in [
            (0x0b, 0x81, 0x7e, N | C), // ANC and its alias
            (0x2b, 0x81, 0x7e, N | C),
            (0x4b, 0x40, 0x7e, C),         // ALR
            (0x6b, 0xc0, 0x7e, N | V | C), // ARR
            (0x8b, 0x00, 0x7e, Z | C),     // XAA
            (0xab, 0x81, 0x81, N | C),     // ATX
            (0xcb, 0x83, 0x61, 0),         // AXS: $02 - $a1
            (0xeb, 0xe2, 0x7e, N),         // SBC alias
        ] {
            let (mut cpu, mut bus) = boot(&[op, 0xa1]);
            cpu.a = 0x83;
            cpu.x = 0x7e;
            cpu.p = I | C;
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!(cpu.pc, 0x8002);
            assert_eq!((cpu.a, cpu.x, cpu.p), (a, x, I | flags), "${op:02x}");
        }
    }

    #[test]
    fn reset_loads_vector_and_sets_i() {
        let (cpu, _bus) = boot(&[0xea]);
        assert_eq!(cpu.pc, 0x8000);
        assert_eq!(cpu.p, I);
        assert_eq!(cpu.s, 0xfd);
    }

    #[test]
    fn lda_imm_sets_flags_and_cycles() {
        let (mut cpu, mut bus) = boot(&[0xa9, 0x00]);
        let cycles = cpu.step(&mut bus);
        assert_eq!(cpu.a, 0);
        assert_ne!(cpu.p & Z, 0);
        assert_eq!(cycles, 2);
    }

    #[test]
    fn adc_sets_carry_and_overflow() {
        // LDA #$50 ; ADC #$50 -> A=$A0, V set, C clear
        let (mut cpu, mut bus) = boot(&[0xa9, 0x50, 0x69, 0x50]);
        cpu.step(&mut bus);
        cpu.step(&mut bus);
        assert_eq!(cpu.a, 0xa0);
        assert_ne!(cpu.p & V, 0);
        assert_eq!(cpu.p & C, 0);
    }

    #[test]
    fn sta_absolute_then_lda_reads_back() {
        let (mut cpu, mut bus) = boot(&[0xa9, 0x42, 0x8d, 0x00, 0x02, 0xad, 0x00, 0x02]);
        cpu.step(&mut bus); // lda #$42
        cpu.step(&mut bus); // sta $0200
        cpu.step(&mut bus); // lda $0200
        assert_eq!(cpu.a, 0x42);
        assert_eq!(bus.ram[0x0200], 0x42);
    }

    #[test]
    fn branch_taken_page_cross_costs_four() {
        // PC=$8000: BNE +$7F lands at $8081 (no cross, 3); use a cross case.
        // LDA #$01 (2) at $8000 -> PC=$8002; BNE -$03 -> $8001 no cross.
        // Instead place branch near page edge via org $80F0.
        let mut bus = RamBus::new();
        bus.load(0x80f0, &[0xd0, 0x10]); // BNE +$10 : $80F2 -> $8102 cross
        bus.reset_vector(0x80f0);
        let mut cpu = Cpu::power();
        cpu.step(&mut bus); // reset
        cpu.p &= !Z; // ensure taken
        let cycles = cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x8102);
        assert_eq!(cycles, 4);
    }

    #[test]
    fn jsr_rts_round_trip() {
        // $8000 JSR $8005 ; $8003 LDA #$07 ; $8005 RTS
        let (mut cpu, mut bus) = boot(&[0x20, 0x05, 0x80, 0xa9, 0x07, 0x60]);
        cpu.step(&mut bus); // JSR
        assert_eq!(cpu.pc, 0x8005);
        cpu.step(&mut bus); // RTS
        assert_eq!(cpu.pc, 0x8003);
        cpu.step(&mut bus); // LDA #$07
        assert_eq!(cpu.a, 7);
    }

    #[test]
    fn indirect_y_wraps_the_pointer_and_charges_crossing_after_the_dummy_read() {
        let (mut cpu, mut bus) = boot(&[0xb1, 0xff, 0xea]); // LDA ($ff),Y; NOP
        cpu.y = 2;
        bus.ram[0xff] = 0xff;
        bus.ram[0] = 0xff;
        bus.ram[1] = 0x42;
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!(cpu.a, 0x42);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(
            bus.events,
            [
                Read(0x8000, 0),
                Tick(5, 5),
                Read(0x8001, 5),
                Read(0xff, 5),
                Read(0, 5),
                Read(0x0101, 5),
                Read(1, 6),
                Read(0x8002, 6),
                Tick(3, 8)
            ]
        );
    }

    #[test]
    fn indirect_x_indexes_before_reading_the_wrapped_pointer() {
        let (mut cpu, mut bus) = boot(&[0x81, 0xfe]); // STA ($fe,X)
        cpu.x = 1;
        cpu.a = 0x37;
        bus.ram[0xff] = 0x34;
        bus.ram[0] = 0x12;
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!(
            bus.events,
            [
                Read(0x8000, 0),
                Tick(6, 6),
                Read(0x8001, 6),
                Read(0xfe, 6),
                Read(0xff, 6),
                Read(0, 6),
                Write(0x1234, 0x37, 6)
            ]
        );
    }

    #[test]
    fn zero_page_y_dummies_at_the_base_before_wrapping() {
        for op in [0xb6, 0xb7] {
            // LDX, LAX
            let (mut cpu, mut bus) = boot(&[op, 0xff]);
            cpu.y = 3;
            bus.ram[2] = 0x57;
            assert_eq!(cpu.step(&mut bus), 4);
            assert_eq!(cpu.x, 0x57);
            assert_eq!(
                bus.events,
                [
                    Read(0x8000, 0),
                    Tick(4, 4),
                    Read(0x8001, 4),
                    Read(0xff, 4),
                    Read(2, 4)
                ]
            );
        }
    }

    #[test]
    fn absolute_indexed_rmw_always_dummies_before_read_and_both_writes() {
        for (lo, dummy, addr) in [(0x10, 0x2011, 0x2011), (0xff, 0x2000, 0x2100)] {
            let (mut cpu, mut bus) = boot(&[0xfe, lo, 0x20]); // INC abs,X
            cpu.x = 1;
            bus.ram[addr as usize] = 0x71;
            assert_eq!(cpu.step(&mut bus), 7);
            assert_eq!(
                bus.events,
                [
                    Read(0x8000, 0),
                    Tick(7, 7),
                    Read(0x8001, 7),
                    Read(0x8002, 7),
                    Read(dummy, 7),
                    Read(addr, 7),
                    Write(addr, 0x71, 7),
                    Write(addr, 0x72, 7)
                ]
            );
        }
    }

    #[test]
    fn indirect_y_masked_store_uses_unindexed_page_after_dummy_read() {
        let (mut cpu, mut bus) = boot(&[0x93, 0x20]); // AHX ($20),Y
        cpu.x = 0xff;
        cpu.a = 0xff;
        cpu.y = 1;
        bus.load(0x20, &[0xff, 0x12]);
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!(
            bus.events,
            [
                Read(0x8000, 0),
                Tick(6, 6),
                Read(0x8001, 6),
                Read(0x20, 6),
                Read(0x21, 6),
                Read(0x1200, 6),
                Write(0x1300, 0x13, 6)
            ]
        );
    }

    #[test]
    fn absolute_y_fetch_wraps_pc_and_reads_the_original_page_before_crossing() {
        for op in [0xbe, 0xbf] {
            // LDX, LAX
            let (mut cpu, mut bus) = boot(&[]);
            cpu.pc = 0xfffe;
            cpu.y = 2;
            bus.load(0xfffe, &[op, 0xff]);
            bus.ram[0] = 0x20;
            bus.ram[0x2101] = 0x74;
            assert_eq!(cpu.step(&mut bus), 5);
            assert_eq!((cpu.pc, cpu.x), (1, 0x74));
            assert_eq!(
                bus.events,
                [
                    Read(0xfffe, 0),
                    Tick(4, 4),
                    Read(0xffff, 4),
                    Read(0, 4),
                    Read(0x2001, 4),
                    Read(0x2101, 5)
                ]
            );
        }
    }

    #[test]
    fn a_crossing_read_dummies_at_the_final_address_with_bit_8_flipped() {
        for (hi, dummy, addr) in [(0x20, 0x2001, 0x2101), (0x21, 0x2301, 0x2201)] {
            let (mut cpu, mut bus) = boot(&[0xbd, 0xff, hi]); // LDA abs,X
            cpu.x = 2;
            assert_eq!(cpu.step(&mut bus), 5);
            assert_eq!(bus.events[4..], [Read(dummy, 4), Read(addr, 5)]);
        }
    }

    #[test]
    fn abs_x_read_page_cross_adds_cycle() {
        // LDX #$01 ; LDA $80FF,X -> reads $8100, page cross => 5 cycles
        let (mut cpu, mut bus) = boot(&[0xa2, 0x01, 0xbd, 0xff, 0x80]);
        bus.ram[0x8100] = 0x99;
        cpu.step(&mut bus); // ldx
        let cycles = cpu.step(&mut bus);
        assert_eq!(cpu.a, 0x99);
        assert_eq!(cycles, 5);
    }

    #[test]
    fn abs_x_write_no_extra_cycle() {
        // LDX #$01 ; STA $80FF,X -> write $8100, 5 cycles (base incl. dummy)
        let (mut cpu, mut bus) = boot(&[0xa2, 0x01, 0x9d, 0xff, 0x80]);
        cpu.a = 0x55;
        cpu.step(&mut bus);
        let cycles = cpu.step(&mut bus);
        assert_eq!(bus.ram[0x8100], 0x55);
        assert_eq!(cycles, 5);
    }

    #[test]
    fn jmp_indirect_page_wrap_bug() {
        // JMP ($80FF): low at $80FF, high at $8000 (not $8100)
        let mut bus = RamBus::new();
        bus.load(0x8200, &[0x6c, 0xff, 0x80]);
        bus.reset_vector(0x8200);
        let mut cpu = Cpu::power();
        cpu.step(&mut bus);
        bus.ram[0x80ff] = 0x34;
        bus.ram[0x8000] = 0x12;
        bus.ram[0x8100] = 0xff;
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x1234);
    }

    #[test]
    fn branch_reads_after_dma_and_charges_dma_and_penalties_at_the_next_hook() {
        for (pc, p, disp, target, cycles) in [
            (0x8000, Z, 0x80, 0x8002, 6), // BNE not taken
            (0x8000, 0, 0x7f, 0x8081, 7),
            (0xfffd, 0, 0x01, 0x0000, 8),
            (0xfffe, 0, 0x80, 0xff80, 8),
        ] {
            let (mut cpu, mut bus) = boot(&[]);
            cpu.pc = pc;
            cpu.p = p;
            bus.load(pc, &[0xd0, disp]);
            bus.ram[target as usize] = 0xea;
            bus.dma = 4;
            assert_eq!(cpu.step(&mut bus), cycles);
            assert_eq!((cpu.pc, cpu.hook_ts), (target, 2));
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!(
                bus.events,
                [
                    Read(pc, 0),
                    Tick(2, 2),
                    Read(pc + 1, 6),
                    Read(target, u64::from(cycles)),
                    Tick(cycles, u64::from(cycles + 2)),
                ]
            );
        }
    }

    #[test]
    fn jsr_fetches_high_byte_after_both_pushes_and_rts_wraps_the_return_address() {
        let (mut cpu, mut bus) = boot(&[]);
        cpu.pc = 0xfffd;
        cpu.s = 0;
        bus.load(0xfffd, &[0x20, 0x34, 0x12]);
        bus.ram[0x1234] = 0x60;
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!((cpu.pc, cpu.s), (0x1234, 0xfe));
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!((cpu.pc, cpu.s), (0, 0));
        assert_eq!(
            bus.events,
            [
                Read(0xfffd, 0),
                Tick(6, 6),
                Read(0xfffe, 6),
                Write(0x100, 0xff, 6),
                Write(0x1ff, 0xff, 6),
                Read(0xffff, 6),
                Read(0x1234, 6),
                Tick(6, 12),
                Read(0x1ff, 12),
                Read(0x100, 12),
            ]
        );
    }

    #[test]
    fn brk_skips_padding_and_rti_restores_the_exact_stacked_status() {
        let (mut cpu, mut bus) = boot(&[0x00, 0x42, 0xea]);
        bus.load(0xfffe, &[0x34, 0x92]);
        bus.ram[0x9234] = 0x40;
        cpu.p = D | C;
        cpu.s = 1;
        assert_eq!(cpu.step(&mut bus), 7);
        assert_eq!((cpu.pc, cpu.p, cpu.s), (0x9234, D | C | I, 0xfe));
        cpu.irq_line = true;
        assert!(cpu.can_idle(), "BRK masks the pending IRQ");
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!((cpu.pc, cpu.p, cpu.s), (0x8002, 0x39, 1));
        assert!(!cpu.can_idle());
        assert_eq!(
            bus.events,
            [
                Read(0x8000, 0),
                Tick(7, 7),
                Write(0x101, 0x80, 7),
                Write(0x100, 2, 7),
                Write(0x1ff, 0x39, 7),
                Read(0xfffe, 7),
                Read(0xffff, 7),
                Read(0x9234, 7),
                Tick(6, 13),
                Read(0x1ff, 13),
                Read(0x100, 13),
                Read(0x101, 13),
            ]
        );
        assert_eq!(cpu.step(&mut bus), 7, "RTI unmasks IRQ at the next poll");
        assert_eq!(bus.ram[0x1ff], 0x29, "hardware entry clears stacked B");
    }

    #[test]
    fn delayed_nmi_beats_irq_and_the_handler_hook_includes_branch_and_entry_cycles() {
        let (mut cpu, mut bus) = boot(&[0xd0, 0xfd]); // BNE $7fff
        cpu.p = B | C;
        cpu.irq_line = true;
        cpu.nmi_delayed = true;
        bus.load(0xfffa, &[0x34, 0x92]);
        bus.load(0xfffe, &[0x78, 0x96]);
        bus.ram[0x9234] = 0x40;
        assert!(!cpu.can_idle());
        assert_eq!(cpu.step(&mut bus), 4);
        assert!(!cpu.can_idle());
        assert_eq!(cpu.step(&mut bus), 7);
        assert_eq!((cpu.pc, cpu.ts, cpu.hook_ts), (0x9234, 11, 2));
        assert!(cpu.can_idle());
        assert_eq!(cpu.step(&mut bus), 6);
        assert_eq!((cpu.pc, cpu.p), (0x7fff, 0x21));
        assert_eq!(cpu.step(&mut bus), 7);
        assert_eq!(cpu.pc, 0x9678);
        assert_eq!(
            bus.events,
            [
                Read(0x8000, 0),
                Tick(2, 2),
                Read(0x8001, 2),
                Write(0x1fd, 0x7f, 11),
                Write(0x1fc, 0xff, 11),
                Write(0x1fb, 0x21, 11),
                Read(0xfffa, 11),
                Read(0xfffb, 11),
                Read(0x9234, 11),
                Tick(15, 17),
                Read(0x1fb, 17),
                Read(0x1fc, 17),
                Read(0x1fd, 17),
                Write(0x1fd, 0x7f, 24),
                Write(0x1fc, 0xff, 24),
                Write(0x1fb, 0x21, 24),
                Read(0xfffe, 24),
                Read(0xffff, 24),
            ]
        );
    }

    #[test]
    fn idle_stops_before_the_deadline_and_preserves_branch_lag_across_irq_entry() {
        let code = [0xd0, 0xfe]; // BNE $80fe across a page boundary
        let (mut cpu, mut bus) = boot(&[]);
        bus.load(0x80fe, &code);
        bus.load(0xfffe, &[0x34, 0x92]);
        bus.ram[0x9234] = 0xea;
        cpu.pc = 0x80fe;
        cpu.p = 0;
        let mut open = 0;
        assert!(cpu.can_idle());
        assert!(cpu.skip_idle(&code, &[0; 2048], &mut open, 12, None));
        assert_eq!((cpu.ts, cpu.hook_ts, open), (8, 6, 0xfe));
        // The machine has advanced sound to hook_ts for the folded steps.
        cpu.irq_line = true;
        assert!(!cpu.can_idle());
        assert_eq!(cpu.step(&mut bus), 7);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(bus.events.last(), Some(&Tick(11, 17)));
    }

    // Keep the inlined decoder out of the test stack frame.
    #[inline(never)]
    fn step_once(cpu: &mut Cpu, bus: &mut RamBus) -> u32 {
        cpu.step(bus)
    }

    #[test]
    fn cli_before_rti_does_not_vector_a_masked_frame_irq() {
        let (mut cpu, mut bus) = boot(&[0x58, 0x40]);
        cpu.irq_line = true;
        cpu.s = 0xfa;
        bus.load(0x1fb, &[I, 0x34, 0x92]);
        assert_eq!(step_once(&mut cpu, &mut bus), 2);
        assert_eq!(
            step_once(&mut cpu, &mut bus),
            6,
            "RTI runs before the new mask is polled"
        );
        assert_eq!(cpu.pc, 0x9234);
        assert!(cpu.can_idle());
    }

    #[test]
    fn late_irq_mask_changes_last_one_poll_and_survive_restore() {
        use crate::snapshot::{Pack, Reader};
        for op in [0x58, 0x28] {
            let (mut cpu, mut bus) = boot(&[op, 0xea]);
            bus.ram[0x1fe] = 0;
            step_once(&mut cpu, &mut bus);
            let state = cpu.record();
            let mut restored = Cpu::power();
            restored.get(&mut Reader::new(&state)).unwrap();
            restored.irq_line = true;
            assert_eq!(step_once(&mut restored, &mut bus), 2);
            assert_eq!(step_once(&mut restored, &mut bus), 7);
        }
        let (mut cpu, mut bus) = boot(&[0x78, 0xea]);
        cpu.p = 0;
        step_once(&mut cpu, &mut bus);
        cpu.irq_line = true;
        assert_eq!(step_once(&mut cpu, &mut bus), 7, "IRQ sampled during SEI");
    }

    #[test]
    fn delayed_nmi_lets_one_instruction_run_first() {
        let (mut cpu, mut bus) = boot(&[0xea, 0xea]);
        bus.ram[0xfffa] = 0x00;
        bus.ram[0xfffb] = 0x90;
        cpu.nmi_delayed = true;
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(cpu.pc, 0x8001, "the instruction executes");
        assert!(!cpu.nmi_delayed && cpu.nmi_pending, "now a plain request");
        assert_eq!(cpu.step(&mut bus), 7);
        assert_eq!(cpu.pc, 0x9000);
    }

    #[test]
    fn reset_discards_a_delayed_nmi() {
        let (mut cpu, mut bus) = boot(&[0xea, 0xea]);
        bus.ram[0xfffa] = 0x00;
        bus.ram[0xfffb] = 0x90;
        cpu.nmi_delayed = true;
        cpu.nmi_pending = true;
        cpu.reset();
        cpu.step(&mut bus);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(cpu.pc, 0x8001, "the NOP runs instead of an NMI");
    }

    #[test]
    fn nmi_pushes_and_vectors() {
        let (mut cpu, mut bus) = boot(&[0xea]);
        bus.ram[0xfffa] = 0x00;
        bus.ram[0xfffb] = 0x90;
        cpu.nmi_pending = true;
        let cycles = cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x9000);
        assert_eq!(cycles, 7);
        assert_ne!(cpu.p & I, 0);
        assert_eq!(cpu.s, 0xfa);
    }

    #[test]
    fn ldy_abs_x_loads_y_and_leaves_x_alone() {
        // $8000 LDY $0217,X with X=1 reads $0218 and must not touch X.
        let (mut cpu, mut bus) = boot(&[0xbc, 0x17, 0x02, 0xea]);
        cpu.x = 1;
        bus.ram[0x0218] = 0x82;
        let cycles = cpu.step(&mut bus);
        assert_eq!(cpu.y, 0x82);
        assert_eq!(cpu.x, 1);
        assert_ne!(cpu.p & N, 0);
        assert_eq!(cpu.p & Z, 0);
        assert_eq!(cycles, 4);
        assert_eq!(cpu.pc, 0x8003);
    }

    #[test]
    fn inc_and_dec_memory_step_in_their_own_directions() {
        // $8000 INC $10 ; $8002 DEC $10
        let (mut cpu, mut bus) = boot(&[0xe6, 0x10, 0xc6, 0x10]);
        bus.ram[0x0010] = 0x7e;
        cpu.step(&mut bus);
        assert_eq!(bus.ram[0x0010], 0x7f, "INC must add one");
        cpu.step(&mut bus);
        assert_eq!(bus.ram[0x0010], 0x7e, "DEC must subtract one");
    }

    #[test]
    fn sta_indirect_modes_are_two_byte_instructions() {
        // $8000 STA ($20),Y ; $8002 STA ($21,X) ; $8004 NOP
        let (mut cpu, mut bus) = boot(&[0x91, 0x20, 0x81, 0x21, 0xea]);
        cpu.a = 0x5a;
        cpu.y = 3;
        bus.ram[0x0020] = 0x00;
        bus.ram[0x0021] = 0x02;
        cpu.step(&mut bus);
        assert_eq!(
            bus.ram[0x0203], 0x5a,
            "STA (zp),Y stores through the pointer"
        );
        assert_eq!(cpu.pc, 0x8002, "STA (zp),Y has no third byte");
        cpu.x = 1;
        bus.ram[0x0022] = 0x00;
        bus.ram[0x0023] = 0x03;
        cpu.step(&mut bus);
        assert_eq!(
            bus.ram[0x0300], 0x5a,
            "STA (zp,X) reads the pointer at zp+X"
        );
        assert_eq!(cpu.pc, 0x8004);
    }

    #[test]
    fn shy_and_shx_mask_with_the_base_page_and_never_cross_charge() {
        // SHY $80FF,X with X = 1, Y = $FF: $FF & ($80 + 1) goes to $8100 in 5 cycles.
        let (mut cpu, mut bus) = boot(&[0x9c, 0xff, 0x80]);
        cpu.x = 1;
        cpu.y = 0xff;
        let cycles = cpu.step(&mut bus);
        assert_eq!((cycles, bus.ram[0x8100]), (5, 0x81));
        assert_eq!(bus.ram[0x80ff], 0, "the wrapped dummy read is not a write");

        // SHX $80FF,Y with Y = 2, X = $7e: $7e & $81 goes to $8101 in 5 cycles.
        let (mut cpu, mut bus) = boot(&[0x9e, 0xff, 0x80]);
        cpu.y = 2;
        cpu.x = 0x7e;
        let cycles = cpu.step(&mut bus);
        assert_eq!((cycles, bus.ram[0x8101]), (5, 0x7e & 0x81));
    }

    #[test]
    fn kil_refetches_its_opcode_burning_cycles_and_masking_interrupts() {
        let (mut cpu, mut bus) = boot(&[0x02, 0xea]);
        assert_eq!(cpu.step(&mut bus), 257);
        assert_eq!(cpu.pc, 0x8000, "the opcode is fetched again");
        assert!(!cpu.can_idle(), "jammed refetches cannot be batched");
        cpu.nmi_pending = true;
        cpu.irq_line = true;
        cpu.p &= !I;
        assert_eq!(cpu.step(&mut bus), 257);
        assert_eq!(cpu.pc, 0x8000);
        assert!(cpu.nmi_pending, "the NMI waits");
        // A reset releases the jam.
        cpu.nmi_pending = false;
        cpu.irq_line = false;
        cpu.reset_pending = true;
        bus.reset_vector(0x8001);
        cpu.step(&mut bus);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(cpu.pc, 0x8002, "execution resumes after the reset");
    }
}
