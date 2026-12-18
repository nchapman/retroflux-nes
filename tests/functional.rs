//! Klaus Dormann 6502 functional test on a flat 64 KiB bus.
//!
//! Measurement only: the GPL-3 test binary is not committed. Point
//! `NES_FUNCTIONAL_BIN` at `6502_functional_test.bin` and run with
//! `cargo test --release --test functional -- --nocapture`. Without the
//! variable the test is a no-op so the ROM-free check stays green.
//!
//! The 2A03 has no decimal mode, so the binary-only CPU must run every
//! opcode test group and then trap at the first decimal ADC of Bruce
//! Clark's BCD test: `$99 + $99 + 1` yields `$33` instead of `$98`.

use native_retroflux_nes::cpu::{Bus, Cpu};

/// Final success trap of a BCD-capable 6502.
const SUCCESS: u16 = 0x3469;
/// First decimal-mode result check; the binary-only 2A03 stops here.
const DECIMAL_BOUNDARY: u16 = 0x3477;
/// `$99 + $99 + 1` in binary, the value the 2A03 produces at the boundary.
const BINARY_99_99_1: u8 = 0x33;

struct FlatBus {
    ram: Vec<u8>,
}

impl Bus for FlatBus {
    fn read(&mut self, addr: u16, _ts: u64) -> u8 {
        self.ram[addr as usize]
    }
    fn write(&mut self, addr: u16, value: u8, _ts: u64) {
        self.ram[addr as usize] = value;
    }
    fn sound_tick(&mut self, _cycles: u32, _ts: u64) -> u32 {
        0
    }
}

#[test]
fn klaus_dormann_functional_test() {
    let path = match std::env::var("NES_FUNCTIONAL_BIN") {
        Ok(p) => p,
        Err(_) => return,
    };
    let bin = std::fs::read(&path).expect("read functional test binary");
    assert_eq!(bin.len(), 65536, "expected a 64 KiB image");
    let mut bus = FlatBus { ram: bin };
    bus.ram[0xfffc] = 0x00;
    bus.ram[0xfffd] = 0x04;

    let mut cpu = Cpu::power();
    cpu.step(&mut bus); // service reset -> PC = $0400
    assert_eq!(cpu.pc, 0x0400);

    let success = SUCCESS;
    let mut prev = cpu.pc;
    for _ in 0..200_000_000u64 {
        cpu.step(&mut bus);
        if cpu.pc == success {
            return; // reached the success trap
        }
        if cpu.pc == DECIMAL_BOUNDARY && cpu.pc == prev {
            assert_eq!(
                cpu.a, BINARY_99_99_1,
                "2A03 must add in binary at the decimal boundary"
            );
            return; // every opcode group passed; decimal mode is absent on 2A03
        }
        if cpu.pc == prev {
            panic!(
                "functional test trapped at ${:04x} (opcode {:02x}); A={:02x} X={:02x} Y={:02x} P={:02x} S={:02x}",
                cpu.pc, bus.ram[cpu.pc as usize], cpu.a, cpu.x, cpu.y, cpu.p, cpu.s
            );
        }
        prev = cpu.pc;
    }
    panic!("functional test did not reach the success trap");
}
