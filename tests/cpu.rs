//! Original 2A03 probes. Trace bus order independently of the instruction-level
//! timestamps: a read and both RMW writes need not have distinct timestamps.
use native_retroflux_nes::cpu::{Bus, Cpu};

const C: u8 = 1;
const Z: u8 = 2;
const I: u8 = 4;
const D: u8 = 8;
const V: u8 = 0x40;
const N: u8 = 0x80;

#[derive(Debug, PartialEq)]
enum Event {
    Read(u16),
    Write(u16, u8),
    Tick(u32, u64),
}
use Event::*;

struct Probe {
    ram: Vec<u8>,
    events: Vec<Event>,
    stall: u32,
}

impl Bus for Probe {
    fn read(&mut self, addr: u16, _: u64) -> u8 {
        self.events.push(Read(addr));
        self.ram[addr as usize]
    }

    fn write(&mut self, addr: u16, value: u8, _: u64) {
        self.events.push(Write(addr, value));
        self.ram[addr as usize] = value;
    }

    fn sound_tick(&mut self, cycles: u32, ts: u64) -> u32 {
        self.events.push(Tick(cycles, ts));
        std::mem::take(&mut self.stall)
    }
}

fn boot(code: &[u8]) -> (Cpu, Probe) {
    let mut bus = Probe {
        ram: vec![0; 65536],
        events: vec![],
        stall: 0,
    };
    bus.ram[0x8000..0x8000 + code.len()].copy_from_slice(code);
    bus.ram[0xfffd] = 0x80;
    let mut cpu = Cpu::power();
    cpu.step(&mut bus);
    bus.events.clear();
    (cpu, bus)
}

#[test]
fn arr_carry_is_bit_six_and_overflow_is_the_xor_of_bits_six_and_five() {
    for (a, result, flags) in [
        (0, 0, 0),
        (0x40, 0x20, V),
        (0x80, 0x40, C | V),
        (0xc0, 0x60, C),
    ] {
        let (mut cpu, mut bus) = boot(&[0x6b, 0xfc]);
        cpu.a = a | 2;
        cpu.p = I | C | V | Z;
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!((cpu.a, cpu.p), (result | N, I | N | flags), "ARR ${a:02x}");
    }
}

#[test]
fn indexed_zero_page_nops_read_memory_without_testing_or_comparing_it() {
    for op in [0x34, 0xd4, 0xf4, 0x14, 0x54, 0x74] {
        let (mut cpu, mut bus) = boot(&[op, 0xff]);
        cpu.x = 3;
        bus.ram[2] = 3; // BIT would set Z, CPX would set Z/C and CPY would set N.
        assert_eq!(cpu.step(&mut bus), 4);
        assert_eq!(cpu.p, I, "NOP ${op:02x}");
        assert_eq!(bus.events.last(), Some(&Read(2)));
    }
}

#[test]
fn sax_and_lax_index_zero_page_by_y_not_x() {
    let (mut cpu, mut bus) = boot(&[0x97, 0xfe, 0xb7, 0xff]);
    cpu.a = 0xf0;
    cpu.x = 0x9a;
    cpu.y = 4;
    bus.ram[3] = 0x80;
    assert_eq!(cpu.step(&mut bus), 4);
    assert_eq!((bus.ram[2], cpu.p), (0x90, I));
    assert_eq!(cpu.step(&mut bus), 4);
    assert_eq!((cpu.a, cpu.x, cpu.y, cpu.p), (0x80, 0x80, 4, I | N));
    assert_eq!(bus.events.last(), Some(&Read(3)));
}

#[test]
fn lax_absolute_y_charges_for_the_y_crossing() {
    let (mut cpu, mut bus) = boot(&[0xbf, 0xfe, 0x23]);
    cpu.x = 1;
    cpu.y = 3;
    bus.ram[0x2401] = 0x80;
    assert_eq!(cpu.step(&mut bus), 5);
    assert_eq!((cpu.a, cpu.x, cpu.p), (0x80, 0x80, N | I));
    assert_eq!(&bus.events[4..], [Read(0x2301), Read(0x2401)]);
}

#[test]
fn las_masks_memory_with_stack_pointer_and_updates_all_three_registers() {
    let (mut cpu, mut bus) = boot(&[0xbb, 0x34, 0x12]);
    cpu.y = 1;
    cpu.s = 0x8f;
    bus.ram[0x1235] = 0xf1;
    assert_eq!(cpu.step(&mut bus), 4);
    assert_eq!((cpu.a, cpu.x, cpu.s, cpu.p), (0x81, 0x81, 0x81, N | I));
}

#[test]
fn ahx_and_tas_mask_the_store_but_only_tas_sets_the_stack_pointer() {
    // $1234 + Y = $1236. A & X = $b5; $b5 & ($12 + 1) = $11.
    for (code, cycles, s) in [
        (&[0x93, 0xff][..], 6, 0xfd),
        (&[0x9f, 0x34, 0x12], 5, 0xfd),
        (&[0x9b, 0x34, 0x12], 5, 0xb5),
    ] {
        let (mut cpu, mut bus) = boot(code);
        cpu.a = 0xf5;
        cpu.x = 0xbf;
        cpu.y = 2;
        bus.ram[0xff] = 0x34;
        bus.ram[0] = 0x12;
        assert_eq!(cpu.step(&mut bus), cycles);
        assert_eq!(
            (bus.ram[0x1236], cpu.s, cpu.p),
            (0x11, s, I),
            "${:02x}",
            code[0]
        );
        assert!(bus.events.ends_with(&[Read(0x1236), Write(0x1236, 0x11)]));
    }
}

#[test]
fn indexed_zero_page_rmw_reads_unindexed_byte_then_wraps() {
    let (mut cpu, mut bus) = boot(&[0x16, 0xff]); // ASL $ff,X
    cpu.x = 2;
    bus.ram[1] = 0x80;
    assert_eq!(cpu.step(&mut bus), 6);
    assert_eq!(cpu.p, I | C | Z);
    assert_eq!(
        bus.events,
        [
            Read(0x8000),
            Tick(6, 6),
            Read(0x8001),
            Read(0xff),
            Read(1),
            Write(1, 0x80),
            Write(1, 0)
        ]
    );
}

#[test]
fn indexed_indirect_reads_base_then_wraps_pointer_high_byte_in_zero_page() {
    let (mut cpu, mut bus) = boot(&[0xa1, 0xfc]);
    cpu.x = 3;
    bus.ram[0xff] = 0x34;
    bus.ram[0] = 0x12;
    bus.ram[0x1234] = 0x81;
    assert_eq!(cpu.step(&mut bus), 6);
    assert_eq!((cpu.a, cpu.p), (0x81, I | N));
    assert_eq!(
        bus.events,
        [
            Read(0x8000),
            Tick(6, 6),
            Read(0x8001),
            Read(0xfc),
            Read(0xff),
            Read(0),
            Read(0x1234)
        ]
    );
}

#[test]
fn immediate_alu_edges_ignore_decimal_mode_and_preserve_unaffected_flags() {
    // opcode, accumulator, operand, flags in, result, flags out
    for (op, a, operand, before, result, after) in [
        (0x09, 0x40, 0x80, C | Z, 0xc0, C | N),  // ORA
        (0x29, 0x40, 0x80, V | N, 0, V | Z),     // AND
        (0x49, 0xff, 0xff, C | V, 0, C | V | Z), // EOR
        (0x69, 0x99, 0x01, V, 0x9a, N),          // ADC
        (0x69, 0x7f, 0, C, 0x80, N | V),
        (0x69, 0xff, 0, C | V, 0, Z | C),
        (0xe9, 0x80, 1, C, 0x7f, C | V), // SBC
        (0xe9, 0x10, 1, C, 0x0f, C),
        (0xeb, 0, 0, V, 0xff, N),      // unofficial SBC
        (0xc9, 0, 1, C | V, 0, V | N), // CMP
        (0xc9, 0xff, 0xff, N, 0xff, Z | C),
        (0x0b, 0xf0, 0x81, Z, 0x80, N | C), // ANC
        (0x2b, 0xf0, 0x0f, C, 0, Z),
        (0x4b, 0xff, 0x81, N, 0x40, C), // ALR
    ] {
        let (mut cpu, mut bus) = boot(&[op, operand]);
        cpu.a = a;
        cpu.p = I | D | before;
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(
            (cpu.a, cpu.p, cpu.pc),
            (result, I | D | after, 0x8002),
            "${op:02x} A=${a:02x}"
        );
    }
}

#[test]
fn zero_page_bit_and_compares_set_flags_unlike_their_indexed_nop_neighbors() {
    for (op, flags) in [(0x24, Z | V | N), (0xc4, Z | C), (0xe4, N)] {
        let (mut cpu, mut bus) = boot(&[op, 0x42]);
        cpu.a = 1;
        cpu.y = 0xc0;
        cpu.x = 0xbf;
        bus.ram[0x42] = 0xc0;
        assert_eq!(cpu.step(&mut bus), 3);
        assert_eq!(cpu.p, I | flags, "${op:02x}");
    }
}

#[test]
fn indexed_rmw_always_reads_twice_and_writes_old_then_new() {
    // With no carry into the page the provisional and effective reads alias.
    for (op, old, new, flags) in [
        (0x1e, 0x80, 0, C | Z), // ASL
        (0x3e, 0x40, 0x81, N),  // ROL
        (0x5e, 1, 0, C | Z),    // LSR
        (0x7e, 2, 0x81, N),     // ROR
        (0xde, 0, 0xff, C | N), // DEC
        (0xfe, 0xff, 0, C | Z), // INC
    ] {
        for (lo, dummy, addr) in [(0x10, 0x1212, 0x1212), (0xff, 0x1201, 0x1301)] {
            let (mut cpu, mut bus) = boot(&[op, lo, 0x12]);
            cpu.x = 2;
            cpu.p = I | C | V;
            bus.ram[addr as usize] = old;
            assert_eq!(cpu.step(&mut bus), 7);
            assert_eq!(cpu.p, I | V | flags, "${op:02x}");
            assert_eq!(
                &bus.events[4..],
                [Read(dummy), Read(addr), Write(addr, old), Write(addr, new)]
            );
        }
    }
}

#[test]
fn indirect_y_composites_write_the_memory_result_but_flag_the_alu_result() {
    // Start with carry set. RRA must pass the outgoing low bit to ADC.
    for (op, a, old, new, result, flags) in [
        (0x13, 0x80, 0x80, 0, 0x80, N | C),  // SLO
        (0x33, 0x80, 0x81, 3, 0, Z | C),     // RLA
        (0x53, 0x40, 0x81, 0x40, 0, Z | C),  // SRE
        (0x73, 0x80, 0, 0x80, 0, Z | V | C), // RRA
        (0x73, 0x7f, 1, 0x80, 0, Z | C),
        (0xd3, 0xff, 0, 0xff, 0xff, Z | C), // DCP
        (0xf3, 0x80, 0, 1, 0x7f, V | C),    // ISC
    ] {
        let (mut cpu, mut bus) = boot(&[op, 0xff]);
        cpu.a = a;
        cpu.p = I | C;
        cpu.y = 2;
        bus.ram[0xff] = 0xff;
        bus.ram[0] = 0x12;
        bus.ram[0x1301] = old;
        assert_eq!(cpu.step(&mut bus), 8);
        assert_eq!((cpu.a, cpu.p), (result, I | flags), "${op:02x}");
        assert_eq!(
            &bus.events[3..],
            [
                Read(0xff),
                Read(0),
                Read(0x1201),
                Read(0x1301),
                Write(0x1301, old),
                Write(0x1301, new)
            ]
        );
    }
}

#[test]
fn indirect_y_only_reads_a_provisional_address_on_crossing_or_store() {
    for (lo, target) in [(0x10, 0x1211), (0xff, 0x1300)] {
        let (mut cpu, mut bus) = boot(&[0xb1, 0x70, 0x91, 0x70]);
        cpu.y = 1;
        bus.ram[0x70] = lo;
        bus.ram[0x71] = 0x12;
        bus.ram[target as usize] = 0x77;
        if lo == 0xff {
            assert_eq!(cpu.step(&mut bus), 6);
            assert_eq!(&bus.events[5..], [Read(0x1200), Read(target)]);
        } else {
            assert_eq!(cpu.step(&mut bus), 5);
            assert_eq!(&bus.events[5..], [Read(target)]);
        }
        assert_eq!(cpu.a, 0x77);
        bus.events.clear();
        assert_eq!(cpu.step(&mut bus), 6);
        let provisional = if lo == 0xff { 0x1200 } else { target };
        assert_eq!(&bus.events[5..], [Read(provisional), Write(target, 0x77)]);
    }
}

#[test]
fn sound_hook_precedes_operands_and_accounts_for_dma_and_crossing_on_next_tick() {
    let (mut cpu, mut bus) = boot(&[0xbd, 0xff, 0xff, 0xa9, 1]);
    cpu.x = 2;
    bus.stall = 4;
    bus.ram[1] = 0x33;
    assert_eq!(cpu.step(&mut bus), 9);
    assert_eq!((cpu.ts, cpu.a), (9, 0x33));
    assert_eq!(cpu.step(&mut bus), 2);
    assert_eq!(
        bus.events,
        [
            Read(0x8000),
            Tick(4, 4),
            Read(0x8001),
            Read(0x8002),
            Read(0xff01),
            Read(1),
            Read(0x8003),
            Tick(7, 11),
            Read(0x8004)
        ]
    );
}

#[test]
fn branch_pairs_use_the_page_of_the_pc_after_the_displacement() {
    for (clear, set, flag) in [
        (0x10, 0x30, N),
        (0x50, 0x70, V),
        (0x90, 0xb0, C),
        (0xd0, 0xf0, Z),
    ] {
        for (op, taken) in [(clear, 0), (set, flag)] {
            let (mut cpu, mut bus) = boot(&[op, 0xfd]);
            cpu.p = taken ^ flag;
            assert_eq!(cpu.step(&mut bus), 2);
            assert_eq!(cpu.pc, 0x8002);
            cpu.pc = 0x8000;
            cpu.p = taken;
            assert_eq!(cpu.step(&mut bus), 4);
            assert_eq!(cpu.pc, 0x7fff);
            cpu.pc = 0x80fe;
            bus.ram[0x80fe] = op;
            bus.ram[0x80ff] = 3;
            assert_eq!(cpu.step(&mut bus), 3);
            assert_eq!((cpu.pc, cpu.p), (0x8103, taken));
        }
    }
}

#[test]
fn nmi_wins_over_irq_and_rti_unmasks_the_still_asserted_level() {
    let (mut cpu, mut bus) = boot(&[0xea]);
    bus.ram[0xfffa..=0xfffb].copy_from_slice(&[0x12, 0x90]);
    bus.ram[0xfffe..=0xffff].copy_from_slice(&[0x34, 0xa0]);
    bus.ram[0x9012] = 0x40; // RTI
    cpu.p = C | N;
    cpu.pc = 0x8042;
    cpu.nmi_pending = true;
    cpu.irq_line = true;
    assert_eq!(cpu.step(&mut bus), 7);
    assert_eq!((cpu.pc, cpu.s, cpu.p), (0x9012, 0xfa, C | N | I));
    assert!(!cpu.nmi_pending && cpu.irq_line);
    assert!(bus.events.ends_with(&[
        Write(0x1fd, 0x80),
        Write(0x1fc, 0x42),
        Write(0x1fb, 0xa1),
        Read(0xfffa),
        Read(0xfffb)
    ]));
    bus.events.clear();
    assert_eq!(cpu.step(&mut bus), 6);
    assert_eq!((cpu.pc, cpu.s, cpu.p & (C | N | I)), (0x8042, 0xfd, C | N));
    assert_eq!(&bus.events[..2], [Read(0x9012), Tick(13, 13)]);
    assert_eq!(cpu.step(&mut bus), 7);
    assert_eq!(cpu.pc, 0xa034);
    assert!(bus.events.ends_with(&[Read(0xfffe), Read(0xffff)]));
}

#[test]
fn brk_stacks_pc_after_padding_and_break_bit_even_when_irq_is_masked() {
    let (mut cpu, mut bus) = boot(&[0, 0xff]);
    cpu.irq_line = true;
    cpu.s = 0;
    bus.ram[0xffff] = 0x90;
    bus.ram[0x9000] = 0x40;
    assert_eq!(cpu.step(&mut bus), 7);
    assert_eq!((cpu.pc, cpu.s), (0x9000, 0xfd));
    assert!(bus.events.ends_with(&[
        Write(0x100, 0x80),
        Write(0x1ff, 2),
        Write(0x1fe, 0x34),
        Read(0xfffe),
        Read(0xffff)
    ]));
    assert_eq!(cpu.step(&mut bus), 6);
    assert_eq!((cpu.pc, cpu.s), (0x8002, 0));
}
