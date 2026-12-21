//! Checked map for the byte already fetched and charged by `Cpu::step`.
//! FCEUmm fb919fb timing and opcode reference: src/x6502.c and src/ops.h,
//! both Copyright (C) 2002 Xodnizel, GPL-2.0-or-later.

use super::{B, Bus, C, Cpu, D, I, Modify, N, U, V, Z};

const SHIFT: [Modify; 4] = [Modify::Asl, Modify::Rol, Modify::Lsr, Modify::Ror];
const STEP: [Modify; 2] = [Modify::Dec, Modify::Inc];

// The addressing field is bits 4..2. Restore its fixed bits for families
// with only direct (zp, abs, zp indexed, abs indexed) or indirect modes.
const fn direct(m: u8) -> u8 {
    (m << 1) | 1
}

const fn indirect(i: u8) -> u8 {
    i << 2
}

const IMM: u8 = 2;
const ZP_X: u8 = 5;
const ABS_Y: u8 = 6;

impl Cpu {
    #[retroflux_cpu::decoder(8, specialize)]
    #[inline(always)]
    pub(super) fn exec(&mut self, op: u8, bus: &mut impl Bus) {
        match op {
            Ora("000 mode:b3 01") => self.read_op(bus, mode, |cpu, x| cpu.lda(cpu.a | x)),
            And("001 mode:b3 01") => self.read_op(bus, mode, |cpu, x| cpu.lda(cpu.a & x)),
            Eor("010 mode:b3 01") => self.read_op(bus, mode, |cpu, x| cpu.lda(cpu.a ^ x)),
            Adc("011 mode:b3 01") => self.read_op(bus, mode, Self::adc),
            Lda("101 mode:b3 01") => self.read_op(bus, mode, Self::lda),
            Cmp("110 mode:b3 01") => self.read_op(bus, mode, |cpu, x| cpu.cmp_reg(cpu.a, x)),
            Sbc("111 mode:b3 01") => self.read_op(bus, mode, Self::sbc),
            // No immediate STA: $89 is a two-byte NOP.
            Sta("100 m:b2 101") => self.write_op(bus, direct(m), self.a),
            StaIndirect("100 i:b1 0001") => self.write_op(bus, indirect(i), self.a),
            StaAbsY(0x99) => self.write_op(bus, ABS_Y, self.a),

            ShiftA("0 kind:r2 01010") => self.a = self.modify(SHIFT[kind], self.a),
            // Bit 0 adds the unofficial ALU operation to direct memory forms.
            ShiftMem("0 kind:r2 m:b2 11 composite:bool") => {
                self.rmw_mem(bus, direct(m), SHIFT[kind], composite)
            }
            DecInc("11 inc:r1 m:b2 11 composite:bool") => {
                self.rmw_mem(bus, direct(m), STEP[inc], composite)
            }
            Bit("0010 a:b1 100") => self.read_op(bus, direct(a), Self::bit),
            Cpy("1100 a:b1 100") => self.read_op(bus, direct(a), |cpu, x| cpu.cmp_reg(cpu.y, x)),
            Cpx("1110 a:b1 100") => self.read_op(bus, direct(a), |cpu, x| cpu.cmp_reg(cpu.x, x)),
            CpyImm(0xc0) => self.read_op(bus, IMM, |cpu, x| cpu.cmp_reg(cpu.y, x)),
            CpxImm(0xe0) => self.read_op(bus, IMM, |cpu, x| cpu.cmp_reg(cpu.x, x)),
            LdyImm(0xa0) => self.read_op(bus, IMM, Self::ldy),
            LdxImm(0xa2) => self.read_op(bus, IMM, Self::ldx),
            Ldy("101 m:b2 100") => self.read_op(bus, direct(m), Self::ldy),
            Ldx("101 m:b2 110") => self.read_y(bus, m, Self::ldx),
            Sty("1000 a:b1 100") => self.write_op(bus, direct(a), self.y),
            StyZpX(0x94) => self.write_op(bus, ZP_X, self.y),
            Stx("1000 a:b1 110") => self.write_op(bus, direct(a), self.x),
            StxZpY(0x96) => self.store_zp_y(bus, self.x),

            Brk(0x00) => self.brk(bus),
            Jsr(0x20) => self.jsr(bus),
            Rti(0x40) => self.rti(bus),
            Rts(0x60) => self.rts(bus),
            Jmp(0x4c) => self.pc = self.abs(bus),
            JmpIndirect(0x6c) => self.jmp_indirect(bus),
            Branch("flag:r2 set:bool 10000") => {
                let mask = [N, V, C, Z][flag];
                self.branch(bus, (self.p & mask != 0) == set);
            }
            Php(0x08) => self.push(bus, self.p | B | U),
            Plp(0x28) => self.p = self.pull(bus),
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
            Cli(0x58) => self.p &= !I,
            Sei(0x78) => self.p |= I,
            Clv(0xb8) => self.p &= !V,
            Cld(0xd8) => self.p &= !D,
            Sed(0xf8) => self.p |= D,

            // Only the unofficial composites have indirect and absolute-Y forms.
            CompositeIndirect("0 kind:r2 i:b1 0011") => {
                self.rmw_mem(bus, indirect(i), SHIFT[kind], true)
            }
            CompositeAbsY("0 kind:r2 11011") => self.rmw_mem(bus, ABS_Y, SHIFT[kind], true),
            DcpIsbIndirect("11 inc:r1 i:b1 0011") => {
                self.rmw_mem(bus, indirect(i), STEP[inc], true)
            }
            DcpIsbAbsY("11 inc:r1 11011") => self.rmw_mem(bus, ABS_Y, STEP[inc], true),
            Sax("1000 a:b1 111") => self.write_op(bus, direct(a), self.a & self.x),
            SaxZpY(0x97) => self.store_zp_y(bus, self.a & self.x),
            SaxIndirect(0x83) => self.write_op(bus, indirect(0), self.a & self.x),
            Shy(0x9c) => self.masked_store(bus, self.x, self.y),
            Shx(0x9e) => self.masked_store(bus, self.y, self.x),
            Ahx(0x9f) => self.masked_store(bus, self.y, self.a & self.x),
            AhxIndirect(0x93) => {
                let (base, addr) = self.iy_base(bus);
                self.store(
                    bus,
                    addr,
                    self.a & self.x & ((base >> 8) as u8).wrapping_add(1),
                );
            }
            Tas(0x9b) => {
                self.s = self.a & self.x;
                self.masked_store(bus, self.y, self.s);
            }
            Lax("101 m:b2 111") => self.read_y(bus, m, Self::lax),
            LaxIndirect("101 i:b1 0011") => self.read_op(bus, indirect(i), Self::lax),
            Las(0xbb) => self.read_op(bus, ABS_Y, |cpu, x| {
                cpu.s &= x;
                cpu.lax(cpu.s);
            }),
            Anc("00.01011") => self.read_op(bus, IMM, Self::anc),
            Alr(0x4b) => self.read_op(bus, IMM, Self::alr),
            Arr(0x6b) => self.read_op(bus, IMM, Self::arr),
            Xaa(0x8b) => self.read_op(bus, IMM, |cpu, x| cpu.lda(cpu.a & cpu.x & x)),
            Atx(0xab) => self.read_op(bus, IMM, |cpu, x| cpu.lax(cpu.a & x)),
            Axs(0xcb) => self.read_op(bus, IMM, Self::axs),
            SbcAlias(0xeb) => self.read_op(bus, IMM, Self::sbc),

            Kil("0...0010") => self.jam(),
            KilHigh("1..10010") => self.jam(),
            Nop(0xea) => (),
            NopLow("0..11010") => (),
            NopHigh("11.11010") => (),
            NopImm("100000.0") => self.nop_read(bus, IMM),
            NopImm89(0x89) => self.nop_read(bus, IMM),
            NopImmHigh("11.00010") => self.nop_read(bus, IMM),
            NopDirect("0000 a:b1 100") => self.nop_read(bus, direct(a)),
            NopZp("01.00100") => self.nop_read(bus, direct(0)),
            NopIndexed("0..1 a:b1 100") => self.nop_read(bus, direct(a + 2)),
            NopIndexedHigh("11.1 a:b1 100") => self.nop_read(bus, direct(a + 2)),
        }
    }

    #[inline(always)]
    fn read_op(&mut self, bus: &mut impl Bus, mode: u8, apply: impl FnOnce(&mut Self, u8)) {
        let value = self.alu_operand(mode, bus);
        apply(self, value);
    }

    // LDX and LAX use Y rather than X for both indexed direct modes.
    #[inline(always)]
    fn read_y(&mut self, bus: &mut impl Bus, m: u8, apply: impl FnOnce(&mut Self, u8)) {
        let addr = match m {
            0 => self.zp(bus),
            1 => self.abs(bus),
            2 => self.zpi(bus, self.y),
            _ => self.abi_rd(bus, self.y),
        };
        let value = bus.read(addr, self.ts);
        apply(self, value);
    }

    #[inline(always)]
    fn write_op(&mut self, bus: &mut impl Bus, mode: u8, value: u8) {
        let addr = self.rmw_addr(mode, bus);
        self.store(bus, addr, value);
    }

    fn store_zp_y(&mut self, bus: &mut impl Bus, value: u8) {
        let addr = self.zpi(bus, self.y);
        self.store(bus, addr, value);
    }

    #[inline(always)]
    fn nop_read(&mut self, bus: &mut impl Bus, mode: u8) {
        self.alu_operand(mode, bus);
    }
}
