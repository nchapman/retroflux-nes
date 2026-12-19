//! Cycle-accurate 2A03 CPU (6502 without decimal mode).
//!
//! Timing follows the reference: an instruction's base cycle count is added
//! before its bus accesses, the sound hook runs at that base boundary, and
//! page-cross / branch penalties are added during execution. Reset vector
//! reads cost no cycles. Interrupt sequences add seven cycles and fold into
//! the next instruction's sound hook.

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

mod idle;

use crate::snapshot::snapshot_record;

const C: u8 = 0x01;
const Z: u8 = 0x02;
const I: u8 = 0x04;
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
    jammed: bool,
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
    jammed,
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
            jammed: false,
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

    fn interrupt(&mut self, bus: &mut impl Bus, vector: u16) {
        self.ts += 7;
        let pc = self.pc;
        self.push(bus, (pc >> 8) as u8);
        self.push(bus, pc as u8);
        self.push(bus, (self.p & !B) | U);
        self.p |= I;
        let lo = bus.read(vector, self.ts) as u16;
        let hi = bus.read(vector.wrapping_add(1), self.ts) as u16;
        self.pc = lo | (hi << 8);
    }

    pub(crate) fn can_idle(&self) -> bool {
        !self.jammed
            && !self.reset_pending
            && !self.nmi_pending
            && !self.nmi_delayed
            && (!self.irq_line || self.p & I != 0)
    }

    /// Execute one instruction (or interrupt), returning cycles consumed.
    #[inline(always)]
    pub fn step(&mut self, bus: &mut impl Bus) -> u32 {
        let start = self.ts;
        if (self.reset_pending
            | self.nmi_delayed
            | self.nmi_pending
            | (self.irq_line & (self.p & I == 0)))
            && self.service_interrupt(bus)
        {
            return (self.ts - start) as u32;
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
            let lo = bus.read(0xfffc, self.ts) as u16;
            let hi = bus.read(0xfffd, self.ts) as u16;
            self.pc = lo | (hi << 8);
            self.p = I;
            self.jammed = false;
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
        } else if !self.jammed && self.nmi_pending {
            self.nmi_pending = false;
            self.interrupt(bus, 0xfffa);
            return true;
        } else if !self.jammed && self.irq_line && self.p & I == 0 {
            self.interrupt(bus, 0xfffe);
            return true;
        }
        false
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

    fn zp(&mut self, bus: &mut impl Bus) -> u16 {
        self.fetch(bus) as u16
    }

    fn zpi(&mut self, bus: &mut impl Bus, index: u8) -> u16 {
        let base = self.fetch(bus);
        bus.read(base as u16, self.ts);
        base.wrapping_add(index) as u16
    }

    /// Absolute indexed for reads: page cross adds a cycle and a dummy read.
    fn abi_rd(&mut self, bus: &mut impl Bus, index: u8) -> u16 {
        let base = self.abs(bus);
        let addr = base.wrapping_add(index as u16);
        if (addr ^ base) & 0x100 != 0 {
            bus.read((addr & 0x00ff) | (base & 0xff00), self.ts);
            self.ts += 1;
        }
        addr
    }

    /// Absolute indexed for writes/RMW: dummy read, no extra cycle.
    fn abi_wr(&mut self, bus: &mut impl Bus, index: u8) -> u16 {
        self.abi_base(bus, index).1
    }

    /// `abi_wr`, also returning the unindexed base for the unstable stores.
    fn abi_base(&mut self, bus: &mut impl Bus, index: u8) -> (u16, u16) {
        let base = self.abs(bus);
        let addr = base.wrapping_add(index as u16);
        bus.read((addr & 0x00ff) | (base & 0xff00), self.ts);
        (base, addr)
    }

    /// KIL: the reference charges the opcode plus 255 cycles and refetches it
    /// (the PC is left on the opcode); interrupts stay masked until reset.
    fn jam(&mut self) {
        self.jammed = true;
        self.pc = self.pc.wrapping_sub(1);
        self.ts += 255;
    }

    fn ix(&mut self, bus: &mut impl Bus) -> u16 {
        let ptr = self.zpi(bus, self.x) as u8;
        let lo = bus.read(ptr as u16, self.ts) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u16, self.ts) as u16;
        lo | (hi << 8)
    }

    fn iy_rd(&mut self, bus: &mut impl Bus) -> u16 {
        let ptr = self.fetch(bus);
        let lo = bus.read(ptr as u16, self.ts) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u16, self.ts) as u16;
        let base = lo | (hi << 8);
        let addr = base.wrapping_add(self.y as u16);
        if (addr ^ base) & 0x100 != 0 {
            bus.read((addr & 0x00ff) | (base & 0xff00), self.ts);
            self.ts += 1;
        }
        addr
    }

    fn iy_base(&mut self, bus: &mut impl Bus) -> (u16, u16) {
        let ptr = self.fetch(bus);
        let lo = bus.read(ptr as u16, self.ts) as u16;
        let hi = bus.read(ptr.wrapping_add(1) as u16, self.ts) as u16;
        let base = lo | (hi << 8);
        let addr = base.wrapping_add(self.y as u16);
        bus.read((addr & 0x00ff) | (base & 0xff00), self.ts);
        (base, addr)
    }

    fn branch(&mut self, bus: &mut impl Bus, cond: bool) {
        let disp = self.fetch(bus) as i8;
        if cond {
            self.ts += 1;
            let old = self.pc;
            self.pc = self.pc.wrapping_add(disp as u16);
            if (old ^ self.pc) & 0x100 != 0 {
                self.ts += 1;
            }
        }
    }
}

impl Cpu {
    fn adc(&mut self, x: u8) {
        let a = self.a as u16;
        let xx = x as u16;
        let cin = (self.p & C) as u16;
        let sum = a + xx + cin;
        self.p &= !(C | V | Z | N);
        if sum > 0xff {
            self.p |= C;
        }
        if (!(a ^ xx) & (a ^ sum) & 0x80) != 0 {
            self.p |= V;
        }
        self.a = sum as u8;
        self.set_zn(self.a);
    }

    fn sbc(&mut self, x: u8) {
        let a = self.a as u16;
        let xx = x as u16;
        let cin = ((self.p & C) ^ 1) as u16;
        let diff = a.wrapping_sub(xx).wrapping_sub(cin);
        self.p &= !(C | V | Z | N);
        if diff < 0x100 {
            self.p |= C;
        }
        if ((a ^ diff) & (a ^ xx) & 0x80) != 0 {
            self.p |= V;
        }
        self.a = diff as u8;
        self.set_zn(self.a);
    }

    fn cmp_reg(&mut self, reg: u8, x: u8) {
        let t = (reg as u16).wrapping_sub(x as u16);
        self.p &= !C;
        if t < 0x100 {
            self.p |= C;
        }
        self.set_zn(t as u8);
    }

    fn bit(&mut self, x: u8) {
        self.p &= !(Z | V | N);
        if x & self.a == 0 {
            self.p |= Z;
        }
        self.p |= x & (V | N);
    }

    #[inline(always)]
    fn alu(&mut self, kind: u8, x: u8) {
        match kind {
            0 => {
                self.a |= x;
                self.set_zn(self.a);
            }
            1 => {
                self.a &= x;
                self.set_zn(self.a);
            }
            2 => {
                self.a ^= x;
                self.set_zn(self.a);
            }
            3 => self.adc(x),
            4 => self.cmp_reg(self.a, x),
            5 => self.sbc(x),
            6 => self.bit(x),
            _ => {}
        }
    }

    #[inline(always)]
    fn rmw_op(&mut self, kind: u8, x: u8) -> u8 {
        match kind {
            0 => {
                // ASL
                self.p &= !C;
                self.p |= x >> 7;
                let r = x << 1;
                self.set_zn(r);
                r
            }
            1 => {
                // ROL
                let old = x >> 7;
                let r = (x << 1) | (self.p & C);
                self.p &= !(Z | N | C);
                self.p |= old;
                self.set_zn(r);
                r
            }
            2 => {
                // LSR
                self.p &= !(C | N | Z);
                self.p |= x & 1;
                let r = x >> 1;
                self.set_zn(r);
                r
            }
            3 => {
                // ROR
                let old = x & 1;
                let r = (x >> 1) | ((self.p & C) << 7);
                self.p &= !(Z | N | C);
                self.p |= old;
                self.set_zn(r);
                r
            }
            4 => {
                // INC
                let r = x.wrapping_add(1);
                self.set_zn(r);
                r
            }
            _ => {
                // DEC
                let r = x.wrapping_sub(1);
                self.set_zn(r);
                r
            }
        }
    }

    fn rmw_mem(&mut self, bus: &mut impl Bus, addr: u16, kind: u8) {
        let x = bus.read(addr, self.ts);
        bus.write(addr, x, self.ts);
        let r = self.rmw_op(kind, x);
        bus.write(addr, r, self.ts);
    }

    #[inline(always)]
    // Give the optimizer a constant addressing mode and operation in each
    // arm of one jump table. Keep unofficial instructions on the shared path.
    fn exec(&mut self, op: u8, bus: &mut impl Bus) {
        macro_rules! decode {
            ($($opcode:literal),* $(,)?) => {
                match op {
                    $($opcode => self.exec_group($opcode, bus),)*
                    _ => self.exec_group(op, bus),
                }
            };
        }
        decode!(
            0x00, 0x01, 0x02, 0x04, 0x05, 0x06, 0x08, 0x09, 0x0a, 0x0c, 0x0d, 0x0e, 0x10, 0x11,
            0x12, 0x14, 0x15, 0x16, 0x18, 0x19, 0x1a, 0x1c, 0x1d, 0x1e, 0x20, 0x21, 0x22, 0x24,
            0x25, 0x26, 0x28, 0x29, 0x2a, 0x2c, 0x2d, 0x2e, 0x30, 0x31, 0x32, 0x34, 0x35, 0x36,
            0x38, 0x39, 0x3a, 0x3c, 0x3d, 0x3e, 0x40, 0x41, 0x42, 0x44, 0x45, 0x46, 0x48, 0x49,
            0x4a, 0x4c, 0x4d, 0x4e, 0x50, 0x51, 0x52, 0x54, 0x55, 0x56, 0x58, 0x59, 0x5a, 0x5c,
            0x5d, 0x5e, 0x60, 0x61, 0x62, 0x64, 0x65, 0x66, 0x68, 0x69, 0x6a, 0x6c, 0x6d, 0x6e,
            0x70, 0x71, 0x72, 0x74, 0x75, 0x76, 0x78, 0x79, 0x7a, 0x7c, 0x7d, 0x7e, 0x80, 0x81,
            0x82, 0x84, 0x85, 0x86, 0x88, 0x89, 0x8a, 0x8c, 0x8d, 0x8e, 0x90, 0x91, 0x92, 0x94,
            0x95, 0x96, 0x98, 0x99, 0x9a, 0x9c, 0x9d, 0x9e, 0xa0, 0xa1, 0xa2, 0xa4, 0xa5, 0xa6,
            0xa8, 0xa9, 0xaa, 0xac, 0xad, 0xae, 0xb0, 0xb1, 0xb2, 0xb4, 0xb5, 0xb6, 0xb8, 0xb9,
            0xba, 0xbc, 0xbd, 0xbe, 0xc0, 0xc1, 0xc2, 0xc4, 0xc5, 0xc6, 0xc8, 0xc9, 0xca, 0xcc,
            0xcd, 0xce, 0xd0, 0xd1, 0xd2, 0xd4, 0xd5, 0xd6, 0xd8, 0xd9, 0xda, 0xdc, 0xdd, 0xde,
            0xe0, 0xe1, 0xe2, 0xe4, 0xe5, 0xe6, 0xe8, 0xe9, 0xea, 0xec, 0xed, 0xee, 0xf0, 0xf1,
            0xf2, 0xf4, 0xf5, 0xf6, 0xf8, 0xf9, 0xfa, 0xfc, 0xfd, 0xfe,
        );
    }

    #[inline(always)]
    fn exec_group(&mut self, op: u8, bus: &mut impl Bus) {
        let aaa = op >> 5;
        let bbb = (op >> 2) & 7;
        match op & 3 {
            1 => self.cc_alu(aaa, bbb, bus),
            2 => self.cc_rmw(aaa, bbb, bus),
            0 => self.cc_ctrl(aaa, bbb, bus),
            _ => self.cc_unoff(aaa, bbb, op, bus),
        }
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

    fn store(&mut self, bus: &mut impl Bus, addr: u16, v: u8) {
        bus.write(addr, v, self.ts);
    }

    /// Unofficial read-modify-write combining a shift with an ALU op.
    fn rmw_unoff(&mut self, bus: &mut impl Bus, addr: u16, kind: u8) {
        let x = bus.read(addr, self.ts);
        bus.write(addr, x, self.ts);
        let r = match kind {
            0 => {
                // SLO: ASL then ORA
                self.p &= !C;
                self.p |= x >> 7;
                let r = x << 1;
                self.a |= r;
                self.set_zn(self.a);
                r
            }
            1 => {
                // RLA: ROL then AND
                let old = x >> 7;
                let r = (x << 1) | (self.p & C);
                self.p &= !(Z | N | C);
                self.p |= old;
                self.a &= r;
                self.set_zn(self.a);
                r
            }
            2 => {
                // SRE: LSR then EOR
                self.p &= !(C | N | Z);
                self.p |= x & 1;
                let r = x >> 1;
                self.a ^= r;
                self.set_zn(self.a);
                r
            }
            3 => {
                // RRA: ROR then ADC
                let old = x & 1;
                let r = (x >> 1) | ((self.p & C) << 7);
                self.p &= !(Z | N | C);
                self.p |= old;
                self.adc(r);
                r
            }
            4 => {
                // DCP: DEC then CMP
                let r = x.wrapping_sub(1);
                self.cmp_reg(self.a, r);
                r
            }
            _ => {
                // ISB: INC then SBC
                let r = x.wrapping_add(1);
                self.sbc(r);
                r
            }
        };
        bus.write(addr, r, self.ts);
    }
}

impl Cpu {
    /// Fetch an ALU operand by the `bbb` addressing field (read modes).
    #[inline(always)]
    fn alu_operand(&mut self, bbb: u8, bus: &mut impl Bus) -> u8 {
        let addr = match bbb {
            0 => self.ix(bus),
            1 => self.zp(bus),
            2 => return self.fetch(bus),
            3 => self.abs(bus),
            4 => self.iy_rd(bus),
            5 => self.zpi(bus, self.x),
            6 => self.abi_rd(bus, self.y),
            _ => self.abi_rd(bus, self.x),
        };
        bus.read(addr, self.ts)
    }

    /// Effective address for RMW / store modes (`bbb` odd). `y` selects the
    /// Y-indexed variant used by STX/LDX.
    #[inline(always)]
    fn rmw_addr(&mut self, bbb: u8, bus: &mut impl Bus, y: bool) -> u16 {
        match bbb {
            0 => self.ix(bus),
            1 => self.zp(bus),
            3 => self.abs(bus),
            4 => self.iy_base(bus).1,
            5 => {
                let idx = if y { self.y } else { self.x };
                self.zpi(bus, idx)
            }
            6 => self.abi_wr(bus, self.y),
            _ => {
                let idx = if y { self.y } else { self.x };
                self.abi_wr(bus, idx)
            }
        }
    }

    /// cc=01: ORA/AND/EOR/ADC/STA/LDA/CMP/SBC.
    #[inline(always)]
    fn cc_alu(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        if aaa == 4 {
            if bbb == 2 {
                self.fetch(bus); // $89 is a NOP, not an immediate store
                return;
            }
            let addr = self.rmw_addr(bbb, bus, false);
            self.store(bus, addr, self.a);
            return;
        }
        let x = self.alu_operand(bbb, bus);
        if aaa == 5 {
            self.lda(x);
        } else {
            let kind = match aaa {
                0 => 0,
                1 => 1,
                2 => 2,
                3 => 3,
                6 => 4,
                _ => 5,
            };
            self.alu(kind, x);
        }
    }

    /// cc=10 shift group: ASL/ROL/LSR/ROR (aaa 0..3).
    #[inline(always)]
    fn cc_shift(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        match bbb {
            2 => {
                let r = self.rmw_op(aaa, self.a);
                self.a = r;
            }
            1 | 3 | 5 | 7 => {
                let addr = self.rmw_addr(bbb, bus, false);
                self.rmw_mem(bus, addr, aaa);
            }
            6 => {}
            _ => self.jam(),
        }
    }

    /// cc=10 DEC/INC and their implied DEX/NOP (aaa 6,7).
    #[inline(always)]
    fn cc_decinc(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        let kind = if aaa == 7 { 4 } else { 5 };
        match bbb {
            1 | 3 | 5 | 7 => {
                let addr = self.rmw_addr(bbb, bus, false);
                self.rmw_mem(bus, addr, kind);
            }
            2 => {
                if aaa == 6 {
                    self.x = self.x.wrapping_sub(1);
                    self.set_zn(self.x);
                }
            }
            0 => {
                self.fetch(bus);
            }
            6 => {}
            _ => self.jam(),
        }
    }

    /// cc=10 STX/LDX and register transfers (aaa 4,5).
    #[inline(always)]
    fn cc_xy(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        if aaa == 4 {
            match bbb {
                1 | 3 | 5 => {
                    let addr = self.rmw_addr(bbb, bus, true);
                    self.store(bus, addr, self.x);
                }
                7 => {
                    // SHX abs,Y (unofficial): X & (base high + 1) at the indexed address
                    let (base, addr) = self.abi_base(bus, self.y);
                    let v = self.x & ((base >> 8) as u8).wrapping_add(1);
                    self.store(bus, addr, v);
                }
                2 => {
                    self.a = self.x;
                    self.set_zn(self.a);
                }
                6 => self.s = self.x,
                0 => {
                    self.fetch(bus);
                }
                _ => self.jam(),
            }
        } else {
            match bbb {
                0 => {
                    let x = self.fetch(bus);
                    self.ldx(x);
                }
                1 | 3 | 5 | 7 => {
                    let addr = if bbb == 7 {
                        self.abi_rd(bus, self.y)
                    } else {
                        self.rmw_addr(bbb, bus, true)
                    };
                    let x = bus.read(addr, self.ts);
                    self.ldx(x);
                }
                2 => {
                    self.x = self.a;
                    self.set_zn(self.x);
                }
                6 => {
                    self.x = self.s;
                    self.set_zn(self.x);
                }
                _ => self.jam(),
            }
        }
    }

    #[inline(always)]
    fn cc_rmw(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        match aaa {
            0..=3 => self.cc_shift(aaa, bbb, bus),
            4 | 5 => self.cc_xy(aaa, bbb, bus),
            _ => self.cc_decinc(aaa, bbb, bus),
        }
    }
    /// cc=00 immediate / stack / jump group (bbb=0).
    #[inline(always)]
    fn ctrl_b0(&mut self, aaa: u8, bus: &mut impl Bus) {
        match aaa {
            0 => {
                // BRK
                self.pc = self.pc.wrapping_add(1);
                let pc = self.pc;
                self.push(bus, (pc >> 8) as u8);
                self.push(bus, pc as u8);
                self.push(bus, self.p | B | U);
                self.p |= I;
                let lo = bus.read(0xfffe, self.ts) as u16;
                let hi = bus.read(0xffff, self.ts) as u16;
                self.pc = lo | (hi << 8);
            }
            1 => {
                // JSR
                let lo = self.fetch(bus);
                let pc = self.pc;
                self.push(bus, (pc >> 8) as u8);
                self.push(bus, pc as u8);
                let hi = self.fetch(bus);
                self.pc = (lo as u16) | ((hi as u16) << 8);
            }
            2 => {
                // RTI
                self.p = self.pull(bus);
                let lo = self.pull(bus) as u16;
                let hi = self.pull(bus) as u16;
                self.pc = lo | (hi << 8);
            }
            3 => {
                // RTS
                let lo = self.pull(bus) as u16;
                let hi = self.pull(bus) as u16;
                self.pc = (lo | (hi << 8)).wrapping_add(1);
            }
            4 => {
                self.fetch(bus);
            }
            5 => {
                let x = self.fetch(bus);
                self.ldy(x);
            }
            6 => {
                let x = self.fetch(bus);
                self.cmp_reg(self.y, x);
            }
            _ => {
                let x = self.fetch(bus);
                self.cmp_reg(self.x, x);
            }
        }
    }

    /// cc=00 zero-page group (bbb=1 or 5).
    #[inline(always)]
    fn ctrl_zp(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        let addr = if bbb == 5 {
            self.zpi(bus, self.x)
        } else {
            self.zp(bus)
        };
        match aaa {
            1 if bbb == 1 => {
                let x = bus.read(addr, self.ts);
                self.bit(x);
            }
            4 => self.store(bus, addr, self.y),
            5 => {
                let x = bus.read(addr, self.ts);
                self.ldy(x);
            }
            6 if bbb == 1 => {
                let x = bus.read(addr, self.ts);
                self.cmp_reg(self.y, x);
            }
            7 if bbb == 1 => {
                let x = bus.read(addr, self.ts);
                self.cmp_reg(self.x, x);
            }
            _ => {
                bus.read(addr, self.ts);
            }
        }
    }

    /// cc=00 absolute group (bbb=3 or 7).
    #[inline(always)]
    fn ctrl_abs(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        if bbb == 7 {
            let addr = if aaa == 4 {
                // SHY abs,X (unofficial): a store, so no page-cross cycle.
                let (base, addr) = self.abi_base(bus, self.x);
                let v = self.y & ((base >> 8) as u8).wrapping_add(1);
                self.store(bus, addr, v);
                return;
            } else {
                self.abi_rd(bus, self.x)
            };
            match aaa {
                4 => {}
                5 => {
                    let x = bus.read(addr, self.ts);
                    self.ldy(x);
                }
                _ => {
                    bus.read(addr, self.ts);
                }
            }
            return;
        }
        match aaa {
            2 => {
                let a = self.abs(bus);
                self.pc = a;
            }
            3 => {
                // JMP indirect with the $xxFF page-wrap bug
                let ptr = self.abs(bus);
                let lo = bus.read(ptr, self.ts) as u16;
                let hi_addr = (ptr & 0xff00) | (ptr.wrapping_add(1) & 0x00ff);
                let hi = bus.read(hi_addr, self.ts) as u16;
                self.pc = lo | (hi << 8);
            }
            1 => {
                let a = self.abs(bus);
                let x = bus.read(a, self.ts);
                self.bit(x);
            }
            4 => {
                let a = self.abs(bus);
                self.store(bus, a, self.y);
            }
            5 => {
                let a = self.abs(bus);
                let x = bus.read(a, self.ts);
                self.ldy(x);
            }
            6 => {
                let a = self.abs(bus);
                let x = bus.read(a, self.ts);
                self.cmp_reg(self.y, x);
            }
            7 => {
                let a = self.abs(bus);
                let x = bus.read(a, self.ts);
                self.cmp_reg(self.x, x);
            }
            _ => {
                let a = self.abs(bus);
                bus.read(a, self.ts);
            }
        }
    }

    /// cc=00 implied register / flag ops (bbb=2 or 6).
    #[inline(always)]
    fn ctrl_impl(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        if bbb == 2 {
            match aaa {
                0 => self.push(bus, self.p | B | U),
                1 => self.p = self.pull(bus),
                2 => self.push(bus, self.a),
                3 => {
                    self.a = self.pull(bus);
                    self.set_zn(self.a);
                }
                4 => {
                    self.y = self.y.wrapping_sub(1);
                    self.set_zn(self.y);
                }
                5 => {
                    self.y = self.a;
                    self.set_zn(self.y);
                }
                6 => {
                    self.y = self.y.wrapping_add(1);
                    self.set_zn(self.y);
                }
                _ => {
                    self.x = self.x.wrapping_add(1);
                    self.set_zn(self.x);
                }
            }
        } else {
            match aaa {
                0 => self.p &= !C,
                1 => self.p |= C,
                2 => self.p &= !I,
                3 => self.p |= I,
                4 => {
                    self.a = self.y;
                    self.set_zn(self.a);
                }
                5 => self.p &= !V,
                6 => self.p &= !0x08,
                _ => self.p |= 0x08,
            }
        }
    }

    #[inline(always)]
    fn cc_ctrl(&mut self, aaa: u8, bbb: u8, bus: &mut impl Bus) {
        match bbb {
            0 => self.ctrl_b0(aaa, bus),
            1 | 5 => self.ctrl_zp(aaa, bbb, bus),
            3 | 7 => self.ctrl_abs(aaa, bbb, bus),
            2 | 6 => self.ctrl_impl(aaa, bbb, bus),
            _ => {
                let cond = match aaa {
                    0 => self.p & N == 0,
                    1 => self.p & N != 0,
                    2 => self.p & V == 0,
                    3 => self.p & V != 0,
                    4 => self.p & C == 0,
                    5 => self.p & C != 0,
                    6 => self.p & Z == 0,
                    _ => self.p & Z != 0,
                };
                self.branch(bus, cond);
            }
        }
    }

    /// SAX shares STX addressing. AHX and TAS also mask the stored byte
    /// with the unindexed page plus one, as for SHX and SHY.
    fn unoff_store(&mut self, bbb: u8, bus: &mut impl Bus) {
        let value = self.a & self.x;
        let (base, addr) = match bbb {
            4 => self.iy_base(bus), // AHX (zp),Y
            6 | 7 => {
                if bbb == 6 {
                    // TAS abs,Y
                    self.s = value;
                }
                self.abi_base(bus, self.y)
            }
            _ => {
                let addr = self.rmw_addr(bbb, bus, true);
                self.store(bus, addr, value);
                return;
            }
        };
        self.store(bus, addr, value & ((base >> 8) as u8).wrapping_add(1));
    }

    /// Immediate-mode unofficial operations (bbb=2).
    fn unoff_imm(&mut self, aaa: u8, bus: &mut impl Bus) {
        let x = self.fetch(bus);
        match aaa {
            0 | 1 => {
                // ANC
                self.a &= x;
                self.set_zn(self.a);
                self.p &= !C;
                self.p |= self.a >> 7;
            }
            2 => {
                // ALR: AND then LSR A
                self.a &= x;
                self.p &= !(C | N | Z);
                self.p |= self.a & 1;
                self.a >>= 1;
                self.set_zn(self.a);
            }
            3 => {
                // ARR: AND then ROR A with unusual flags
                let t = self.a & x;
                let r = (t >> 1) | ((self.p & C) << 7);
                self.a = r;
                self.set_zn(r);
                self.p &= !(C | V);
                self.p |= (r >> 6) & 1;
                self.p |= (r ^ (r << 1)) & V;
            }
            4 => {
                // XAA (unstable): A <- A & X & imm
                self.a &= self.x & x;
                self.set_zn(self.a);
            }
            5 => {
                // ATX / LAX imm (unstable): A,X <- A & imm
                let r = self.a & x;
                self.a = r;
                self.x = r;
                self.set_zn(r);
            }
            6 => {
                // AXS: X <- (A & X) - imm
                let t = (self.a & self.x) as u16;
                let d = t.wrapping_sub(x as u16);
                self.x = d as u8;
                self.p &= !C;
                if d < 0x100 {
                    self.p |= C;
                }
                self.set_zn(self.x);
            }
            _ => self.sbc(x),
        }
    }

    fn cc_unoff(&mut self, aaa: u8, bbb: u8, _op: u8, bus: &mut impl Bus) {
        if bbb == 2 {
            self.unoff_imm(aaa, bus);
            return;
        }
        if aaa == 4 {
            self.unoff_store(bbb, bus);
            return;
        }
        if aaa == 5 {
            // LAX uses Y for both directly indexed modes. LAS also masks
            // the loaded byte with S and copies the result back to S.
            let addr = match bbb {
                4 => self.iy_rd(bus),
                6 | 7 => self.abi_rd(bus, self.y),
                _ => self.rmw_addr(bbb, bus, true),
            };
            let mut x = bus.read(addr, self.ts);
            if bbb == 6 {
                x &= self.s;
                self.s = x;
            }
            self.a = x;
            self.x = x;
            self.set_zn(x);
            return;
        }
        let kind = match aaa {
            0 => 0,
            1 => 1,
            2 => 2,
            3 => 3,
            6 => 4,
            _ => 5,
        };
        let addr = self.rmw_addr(bbb, bus, false);
        self.rmw_unoff(bus, addr, kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct RamBus {
        ram: Vec<u8>,
        ticks: u32,
    }

    impl RamBus {
        fn new() -> Self {
            Self {
                ram: vec![0; 65536],
                ticks: 0,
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
        fn read(&mut self, addr: u16, _ts: u64) -> u8 {
            self.ram[addr as usize]
        }
        fn write(&mut self, addr: u16, value: u8, _ts: u64) {
            self.ram[addr as usize] = value;
        }
        fn sound_tick(&mut self, cycles: u32, _ts: u64) -> u32 {
            self.ticks += cycles;
            0
        }
    }

    fn boot(code: &[u8]) -> (Cpu, RamBus) {
        let mut bus = RamBus::new();
        bus.load(0x8000, code);
        bus.reset_vector(0x8000);
        let mut cpu = Cpu::power();
        cpu.step(&mut bus); // service reset
        (cpu, bus)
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
