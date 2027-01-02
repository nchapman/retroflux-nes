//! Whole iterations of read-only loops in immutable PRG.

use super::{CYC, Cpu};

impl Cpu {
    /// Whether `code` is a loop that leaves by itself once its register is 0.
    pub(crate) fn counts_down(code: &[u8]) -> bool {
        matches!(code, [0x88 | 0xca | 0xc8 | 0xe8, 0xd0, 0xfd, ..])
    }

    /// Called at a loop head with no interrupt pending. The caller guarantees
    /// stable code and RAM and no device event or DMA before `deadline`.
    pub(crate) fn skip_idle(
        &mut self,
        code: &[u8],
        ram: &impl crate::ram::Ram,
        open_bus: &mut u8,
        deadline: u64,
        status: Option<u8>,
    ) -> bool {
        let budget = deadline.saturating_sub(self.ts).saturating_sub(1);
        if budget < 3 {
            return false;
        }

        if Self::counts_down(code) {
            return self.skip_counter(code[0], budget, open_bus);
        }

        let mut next = self.clone();
        let (period, penalty, last) = match *code {
            [0x4c, lo, hi, ..] if u16::from_le_bytes([lo, hi]) == self.pc => (3, 0, hi),
            [0x6c, lo, hi, ..] if hi < 0x20 => {
                // Indirect JMP wraps within the pointer's page.
                let page = usize::from(hi & 7) << 8;
                let low = ram.load(page | usize::from(lo));
                let high = ram.load(page | usize::from(lo.wrapping_add(1)));
                if u16::from_le_bytes([low, high]) != self.pc {
                    return false;
                }
                (5, 0, high)
            }
            _ => {
                let (read, branch, disp) = match *code {
                    [b, 0xfe, ..] if b & 0x1f == 0x10 => (0, b, 0xfe),
                    [_, _, b, 0xfc, ..] if b & 0x1f == 0x10 => (2, b, 0xfc),
                    [_, _, _, b, 0xfb, ..] if b & 0x1f == 0x10 => (3, b, 0xfb),
                    [0xad, _, _, 0x29, _, b, 0xf9, ..] if b & 0x1f == 0x10 => (5, b, 0xf9),
                    _ => return false,
                };
                let Some(cycles) = next.idle_read(&code[..read], ram, status) else {
                    return false;
                };
                if !next.branch_taken(usize::from(branch >> 6), branch & 0x20 != 0) {
                    return false;
                }
                let fallthrough = self.pc.wrapping_add(read as u16 + 2);
                let extra = Self::branch_penalty(fallthrough, self.pc);
                (cycles + 2 + extra, extra, disp)
            }
        };
        if budget < period {
            return false;
        }
        next.ts += budget / period * period;
        // The last sound hook precedes the taken branch's extra cycles.
        next.hook_ts = next.ts - penalty;
        *open_bus = last;
        *self = next;
        true
    }

    // Fold INX/INY/DEX/DEY followed by BNE back to the register update.
    // Leave the zero result and fall-through to the normal interpreter.
    fn skip_counter(&mut self, op: u8, budget: u64, open_bus: &mut u8) -> bool {
        let increment = matches!(op, 0xc8 | 0xe8);
        let x = matches!(op, 0xca | 0xe8);
        let value = if x { self.x } else { self.y };
        let remaining = if increment {
            value.wrapping_neg()
        } else {
            value
        };
        let penalty = Self::branch_penalty(self.pc.wrapping_add(3), self.pc);
        let period = 4 + penalty;
        // Starting from zero takes a full 256 iterations.
        let count = (budget / period).min(u64::from(remaining.wrapping_sub(1)));
        if count == 0 {
            return false;
        }
        let delta = count as u8;
        let result = if increment {
            value.wrapping_add(delta)
        } else {
            value.wrapping_sub(delta)
        };
        if x {
            self.ldx(result);
        } else {
            self.ldy(result);
        }
        self.ts += count * period;
        self.hook_ts = self.ts - penalty;
        *open_bus = 0xfd;
        true
    }

    /// Each accepted instruction is idempotent and leaves its addressing
    /// registers intact, so one evaluation describes every iteration.
    fn idle_read(
        &mut self,
        insn: &[u8],
        ram: &impl crate::ram::Ram,
        status: Option<u8>,
    ) -> Option<u64> {
        // PPUSTATUS is eligible only if the caller proved there are no
        // read side effects left and capped the deadline at the next PPU event.
        match *insn {
            [0x2c, 2, 0x20] => self.bit(status?),
            [0xad, 2, 0x20] => self.lda(status?),
            [0xad, 2, 0x20, 0x29, mask] => {
                self.lda(status? & mask);
                return Some(6);
            }
            _ => return self.idle_ram(insn, ram),
        }
        Some(4)
    }

    fn idle_ram(&mut self, insn: &[u8], ram: &impl crate::ram::Ram) -> Option<u64> {
        let pointer = |zp: u8| {
            u16::from_le_bytes([
                ram.load(usize::from(zp)),
                ram.load(usize::from(zp.wrapping_add(1))),
            ])
        };
        let (base, index) = match *insn {
            [] => return Some(0),
            [0xa1 | 0xc1, zp] => (pointer(zp.wrapping_add(self.x)), 0),
            [0xb1 | 0xd1, zp] => (pointer(zp), self.y),
            [0xb4 | 0xb5 | 0xd5, zp] => (u16::from(zp.wrapping_add(self.x)), 0),
            [0xb6, zp] => (u16::from(zp.wrapping_add(self.y)), 0),
            [0xa4..=0xa6 | 0xc4 | 0xc5 | 0xe4 | 0x24, zp] => (u16::from(zp), 0),
            [0xbc | 0xbd | 0xdd, lo, hi] => (u16::from_le_bytes([lo, hi]), self.x),
            [0xb9 | 0xbe | 0xd9, lo, hi] => (u16::from_le_bytes([lo, hi]), self.y),
            [0xac..=0xae | 0xcc | 0xcd | 0xec | 0x2c, lo, hi] => (u16::from_le_bytes([lo, hi]), 0),
            _ => return None,
        };
        // Check both pages, as a crossing indexed read touches a second one.
        let addr = base.wrapping_add(u16::from(index));
        if base >= 0x2000 || addr >= 0x2000 {
            return None;
        }
        let value = ram.load(usize::from(addr & 0x7ff));
        let op = insn[0];
        match op {
            0x24 | 0x2c => self.bit(value),
            0xa4 | 0xac | 0xb4 | 0xbc => self.ldy(value),
            0xa6 | 0xae | 0xb6 | 0xbe => self.ldx(value),
            0xa0..=0xbf => self.lda(value),
            0xc4 | 0xcc => self.cmp_reg(self.y, value),
            0xe4 | 0xec => self.cmp_reg(self.x, value),
            _ => self.cmp_reg(self.a, value),
        }
        Some(u64::from(CYC[usize::from(op)]) + u64::from((base ^ addr) & 0x100 != 0))
    }
}

#[cfg(test)]
mod tests {
    use super::super::Bus;
    use super::*;

    struct LoopBus<'a> {
        pc: u16,
        code: &'a [u8],
        ram: &'a [u8; 2048],
        last: u8,
        status: Option<u8>,
    }

    impl Bus for LoopBus<'_> {
        fn read(&mut self, addr: u16, _: u64) -> u8 {
            self.last = match addr {
                0..=0x1fff => self.ram[usize::from(addr & 0x7ff)],
                0x2002 => self.status.expect("stable status only"),
                _ => self.code[usize::from(addr - self.pc)],
            };
            self.last
        }

        fn write(&mut self, _: u16, _: u8, _: u64) {
            panic!("idle loop wrote to bus");
        }

        fn sound_tick(&mut self, _: u32, _: u64) -> u32 {
            0
        }
    }

    fn start(pc: u16, p: u8) -> Cpu {
        Cpu {
            pc,
            p,
            a: 0x42,
            x: 1,
            y: 2,
            ts: 100,
            hook_ts: 98,
            reset_pending: false,
            ..Cpu::power()
        }
    }

    fn compare(cpu: Cpu, code: &[u8], ram: &[u8; 2048], instructions: usize) {
        compare_stable(cpu, code, ram, instructions, None);
    }

    fn compare_stable(
        cpu: Cpu,
        code: &[u8],
        ram: &[u8; 2048],
        instructions: usize,
        status: Option<u8>,
    ) {
        let mut bus = LoopBus {
            status,
            pc: cpu.pc,
            code,
            ram,
            last: 0x57,
        };
        let mut expected = cpu.clone();
        // Compare at every possible deadline, including exact loop boundaries.
        for deadline in cpu.ts - 1..cpu.ts + 41 {
            let mut probe = expected.clone();
            let last = bus.last;
            for _ in 0..instructions {
                probe.step(&mut bus);
            }
            if probe.pc == cpu.pc && probe.ts < deadline {
                expected = probe;
            } else {
                bus.last = last;
            }
            let mut actual = cpu.clone();
            let mut open = 0x57;
            let skipped = actual.skip_idle(code, ram, &mut open, deadline, status);
            assert_eq!(skipped, expected.ts != cpu.ts, "{code:02x?} at {deadline}");
            assert_eq!(open, bus.last);
            assert_eq!(
                format!("{actual:?}"),
                format!("{expected:?}"),
                "{code:02x?}"
            );
        }
    }

    #[test]
    fn stable_status_polling_matches_interpreter_at_deadlines_and_page_edges() {
        // The scheduler promises a stable $2002 until the deadline. Check the
        // CPU fold independently, including AND masks and branch fall-through.
        for pc in [0x8000, 0x80f9, 0x80fb] {
            for value in [0, 0x1f, 0x20, 0x40, 0x60, 0x7f] {
                for branch in [0x10, 0x50, 0x70, 0xd0, 0xf0] {
                    for op in [0x2c, 0xad] {
                        compare_stable(
                            start(pc, 0xc3),
                            &[op, 2, 0x20, branch, 0xfb],
                            &[0; 2048],
                            2,
                            Some(value),
                        );
                    }
                    for mask in [0, 1, 0x40, 0x80, 0xff] {
                        compare_stable(
                            start(pc, 0xc3),
                            &[0xad, 2, 0x20, 0x29, mask, branch, 0xf9],
                            &[0; 2048],
                            3,
                            Some(value),
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn register_delay_loops_match_steps_through_wrap_and_page_crossings() {
        for op in [0xca, 0x88, 0xc8, 0xe8] {
            for pc in [0x8000, 0x80fd, 0xfffd] {
                for value in [0, 1, 4, 127, 128, 252, 255] {
                    let mut cpu = start(pc, 0x43);
                    cpu.x = value;
                    cpu.y = value;
                    let code = [op, 0xd0, 0xfd];
                    compare(cpu.clone(), &code, &[0; 2048], 2);
                    let mut bus = LoopBus {
                        pc,
                        code: &code,
                        ram: &[0; 2048],
                        last: 0,
                        status: None,
                    };
                    let mut slow = cpu.clone();
                    let mut open = 0;
                    cpu.skip_idle(&code, bus.ram, &mut open, u64::MAX, None);
                    loop {
                        assert!(slow.ts < 100 + 256 * 6, "counter must terminate");
                        let before = slow.clone();
                        let last = bus.last;
                        slow.step(&mut bus);
                        slow.step(&mut bus);
                        if slow.pc != pc {
                            assert_eq!(format!("{cpu:?}"), format!("{before:?}"));
                            assert_eq!(open, last);
                            break;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn jumps_and_all_self_branches_match_steps() {
        let mut ram = [0; 2048];
        ram[0x7ff] = 0x34;
        ram[0x700] = 0x82;
        compare(start(0x8234, 0), &[0x4c, 0x34, 0x82], &ram, 1);
        compare(start(0x8234, 0), &[0x6c, 0xff, 0x1f], &ram, 1);
        for b in (0x10..=0xf0).step_by(32) {
            for pc in [0x8000, 0xfffe] {
                for p in [0, 0xff] {
                    compare(start(pc, p), &[b, 0xfe], &ram, 1);
                }
            }
        }
    }

    #[test]
    fn ram_tests_match_steps_with_wrapping_pointers_mirrors_and_page_crossings() {
        let mut ram = std::array::from_fn(|i| i as u8);
        ram[0xff] = 0xff;
        ram[0] = 0x0f;
        ram[1] = 0x42;
        for branch in [0xd0, 0xf0, 0x70, 0xb0, 0x30] {
            for op in [
                0xa1, 0xa4, 0xa5, 0xa6, 0xb1, 0xb4, 0xb5, 0xb6, 0xc1, 0xc4, 0xc5, 0xd1, 0xd5, 0xe4,
                0x24,
            ] {
                let zp = if matches!(op, 0xa1 | 0xc1) {
                    0xfe
                } else {
                    0xff
                };
                compare(start(0x80fc, 0x35), &[op, zp, branch, 0xfc], &ram, 2);
            }
            for op in [
                0xac, 0xad, 0xae, 0xb9, 0xbc, 0xbd, 0xbe, 0xcc, 0xcd, 0xd9, 0xdd, 0xec, 0x2c,
            ] {
                compare(
                    start(0x80fb, 0x35),
                    &[op, 0xff, 0x17, branch, 0xfb],
                    &ram,
                    2,
                );
            }
        }
    }

    #[test]
    fn refuses_unsafe_incomplete_or_non_looping_code_without_changes() {
        let mut ram = [0; 2048];
        ram[0x11] = 0x20;
        for code in [
            &[][..],
            &[0x4c, 0],
            &[0x4c, 1, 0x80],
            &[0xa5, 0, 0xf0],
            &[0xa5, 0, 0xf0, 0xfd],
            &[0x85, 0, 0xd0, 0xfc],
            &[0x2c, 2, 0x20, 0x10, 0xfb],
            &[0xad, 2, 0x38, 0xf0, 0xfb],
            &[0xbd, 0xff, 0x1f, 0xf0, 0xfb],
            &[0xbd, 0xff, 0xff, 0xf0, 0xfb],
            &[0xb1, 0x10, 0xf0, 0xfc],
        ] {
            let mut cpu = start(0x8000, 0);
            let before = format!("{cpu:?}");
            let mut open = 0x57;
            assert!(
                !cpu.skip_idle(code, &ram, &mut open, u64::MAX, None),
                "{code:02x?}"
            );
            assert_eq!(format!("{cpu:?}"), before);
            assert_eq!(open, 0x57);
        }
    }
}
