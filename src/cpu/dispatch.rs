//! Checked map for the byte already fetched and charged by `Cpu::step`.
//! FCEUmm fb919fb timing and opcode reference: src/x6502.c and src/ops.h,
//! both Copyright (C) 2002 Xodnizel, GPL-2.0-or-later.

use super::Mode::{Abs, AbsX, AbsY, Imm, IndirectX, IndirectY, Zp, ZpX, ZpY};
use super::{B, Bus, C, Cpu, D, I, Interrupt, Mode, Modify, U, V};

const SHIFT: [Modify; 4] = [Modify::Asl, Modify::Rol, Modify::Lsr, Modify::Ror];
const STEP: [Modify; 2] = [Modify::Dec, Modify::Inc];

// Bits 4..2 for group 01. Other families encode only a subset; LDX/LAX
// substitute Y for X in both indexed direct forms.
const ALU: [Mode; 8] = [IndirectX, Zp, Imm, Abs, IndirectY, ZpX, AbsY, AbsX];
const DIRECT: [Mode; 4] = [Zp, Abs, ZpX, AbsX];
const DIRECT_Y: [Mode; 4] = [Zp, Abs, ZpY, AbsY];
const INDIRECT: [Mode; 2] = [IndirectX, IndirectY];

impl Cpu {
    #[retroflux_cpu::decoder(8, specialize)]
    #[inline(always)]
    pub(super) fn exec(&mut self, op: u8, bus: &mut impl Bus) {
        match op {
            Ora("000 m:r3 01") => self.read_op(bus, ALU[m], |cpu, x| cpu.lda(cpu.a | x)),
            And("001 m:r3 01") => self.read_op(bus, ALU[m], |cpu, x| cpu.lda(cpu.a & x)),
            Eor("010 m:r3 01") => self.read_op(bus, ALU[m], |cpu, x| cpu.lda(cpu.a ^ x)),
            Adc("011 m:r3 01") => self.read_op(bus, ALU[m], Self::adc),
            Lda("101 m:r3 01") => self.read_op(bus, ALU[m], Self::lda),
            Cmp("110 m:r3 01") => self.read_op(bus, ALU[m], |cpu, x| cpu.cmp_reg(cpu.a, x)),
            Sbc("111 m:r3 01") => self.read_op(bus, ALU[m], Self::sbc),
            // No immediate STA: $89 is a two-byte NOP.
            Sta("100 m:r2 101") => self.write_op(bus, DIRECT[m], self.a),
            StaIndirect("100 i:r1 0001") => self.write_op(bus, INDIRECT[i], self.a),
            StaAbsY(0x99) => self.write_op(bus, AbsY, self.a),

            ShiftA("0 kind:r2 01010") => self.a = self.modify(SHIFT[kind], self.a),
            // Bit 0 adds the unofficial ALU operation to direct memory forms.
            ShiftMem("0 kind:r2 m:r2 11 composite:bool") => {
                self.rmw_mem(bus, DIRECT[m], SHIFT[kind], composite)
            }
            DecInc("11 inc:r1 m:r2 11 composite:bool") => {
                self.rmw_mem(bus, DIRECT[m], STEP[inc], composite)
            }
            Bit("0010 a:r1 100") => self.read_op(bus, DIRECT[a], Self::bit),
            Cpy("1100 a:r1 100") => self.read_op(bus, DIRECT[a], |cpu, x| cpu.cmp_reg(cpu.y, x)),
            Cpx("1110 a:r1 100") => self.read_op(bus, DIRECT[a], |cpu, x| cpu.cmp_reg(cpu.x, x)),
            CpyImm(0xc0) => self.read_op(bus, Imm, |cpu, x| cpu.cmp_reg(cpu.y, x)),
            CpxImm(0xe0) => self.read_op(bus, Imm, |cpu, x| cpu.cmp_reg(cpu.x, x)),
            LdyImm(0xa0) => self.read_op(bus, Imm, Self::ldy),
            LdxImm(0xa2) => self.read_op(bus, Imm, Self::ldx),
            Ldy("101 m:r2 100") => self.read_op(bus, DIRECT[m], Self::ldy),
            Ldx("101 m:r2 110") => self.read_op(bus, DIRECT_Y[m], Self::ldx),
            Sty("1000 a:r1 100") => self.write_op(bus, DIRECT[a], self.y),
            StyZpX(0x94) => self.write_op(bus, ZpX, self.y),
            Stx("1000 a:r1 110") => self.write_op(bus, DIRECT[a], self.x),
            StxZpY(0x96) => self.write_op(bus, ZpY, self.x),

            Brk(0x00) => self.enter_interrupt(bus, Interrupt::Brk),
            Jsr(0x20) => self.jsr(bus),
            Rti(0x40) => {
                self.p = self.pull(bus);
                self.pc = self.pull_pc(bus);
            }
            Rts(0x60) => self.pc = self.pull_pc(bus).wrapping_add(1),
            Jmp(0x4c) => self.pc = self.abs(bus),
            JmpIndirect(0x6c) => self.jmp_indirect(bus),
            Branch("flag:r2 set:bool 10000") => self.branch(bus, flag, set),
            Php(0x08) => self.push(bus, self.p | B | U),
            Plp(0x28) => {
                let status = self.pull(bus);
                self.set_status_late(status);
            }
            Pha(0x48) => self.push(bus, self.a),
            Pla(0x68) => {
                let x = self.pull(bus);
                self.lda(x);
            }
            Dey(0x88) => self.ldy(self.y.wrapping_sub(1)),
            Dex(0xca) => self.ldx(self.x.wrapping_sub(1)),
            Iny(0xc8) => self.ldy(self.y.wrapping_add(1)),
            Inx(0xe8) => self.ldx(self.x.wrapping_add(1)),
            Tay(0xa8) => self.ldy(self.a),
            Tax(0xaa) => self.ldx(self.a),
            Tya(0x98) => self.lda(self.y),
            Txa(0x8a) => self.lda(self.x),
            Tsx(0xba) => self.ldx(self.s),
            Txs(0x9a) => self.s = self.x,
            Clc(0x18) => self.p &= !C,
            Sec(0x38) => self.p |= C,
            Cli(0x58) => self.set_status_late(self.p & !I),
            Sei(0x78) => self.set_status_late(self.p | I),
            Clv(0xb8) => self.p &= !V,
            Cld(0xd8) => self.p &= !D,
            Sed(0xf8) => self.p |= D,

            // Only the unofficial composites have indirect and absolute-Y forms.
            CompositeIndirect("0 kind:r2 i:r1 0011") => {
                self.rmw_mem(bus, INDIRECT[i], SHIFT[kind], true)
            }
            CompositeAbsY("0 kind:r2 11011") => self.rmw_mem(bus, AbsY, SHIFT[kind], true),
            DcpIsbIndirect("11 inc:r1 i:r1 0011") => {
                self.rmw_mem(bus, INDIRECT[i], STEP[inc], true)
            }
            DcpIsbAbsY("11 inc:r1 11011") => self.rmw_mem(bus, AbsY, STEP[inc], true),
            Sax("1000 a:r1 111") => self.write_op(bus, DIRECT[a], self.a & self.x),
            SaxZpY(0x97) => self.write_op(bus, ZpY, self.a & self.x),
            SaxIndirect(0x83) => self.write_op(bus, IndirectX, self.a & self.x),
            Shy(0x9c) => self.masked_store(bus, AbsX, self.y),
            Shx(0x9e) => self.masked_store(bus, AbsY, self.x),
            Ahx(0x9f) => self.masked_store(bus, AbsY, self.a & self.x),
            AhxIndirect(0x93) => self.masked_store(bus, IndirectY, self.a & self.x),
            Tas(0x9b) => {
                self.s = self.a & self.x;
                self.masked_store(bus, AbsY, self.s);
            }
            Lax("101 m:r2 111") => self.read_op(bus, DIRECT_Y[m], Self::lax),
            LaxIndirect("101 i:r1 0011") => self.read_op(bus, INDIRECT[i], Self::lax),
            Las(0xbb) => self.read_op(bus, AbsY, |cpu, x| {
                cpu.s &= x;
                cpu.lax(cpu.s);
            }),
            Anc("00.01011") => self.read_op(bus, Imm, Self::anc),
            Alr(0x4b) => self.read_op(bus, Imm, Self::alr),
            Arr(0x6b) => self.read_op(bus, Imm, Self::arr),
            Xaa(0x8b) => self.read_op(bus, Imm, |cpu, x| cpu.lda(cpu.a & cpu.x & x)),
            Atx(0xab) => self.read_op(bus, Imm, |cpu, x| cpu.lax(cpu.a & x)),
            Axs(0xcb) => self.read_op(bus, Imm, Self::axs),
            SbcAlias(0xeb) => self.read_op(bus, Imm, Self::sbc),

            Kil("0...0010") => self.jam(),
            KilHigh("1..10010") => self.jam(),
            Nop(0xea) => (),
            NopLow("0..11010") => (),
            NopHigh("11.11010") => (),
            NopImm("100000.0") => self.nop_read(bus, Imm),
            NopImm89(0x89) => self.nop_read(bus, Imm),
            NopImmHigh("11.00010") => self.nop_read(bus, Imm),
            NopDirect("0000 a:r1 100") => self.nop_read(bus, DIRECT[a]),
            NopZp("01.00100") => self.nop_read(bus, Zp),
            NopIndexed("0..1 a:r1 100") => self.nop_read(bus, DIRECT[a + 2]),
            NopIndexedHigh("11.1 a:r1 100") => self.nop_read(bus, DIRECT[a + 2]),
        }
    }
}
