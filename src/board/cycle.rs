//! CPU-clocked boards. Reference: FCEUmm fb919fb boards/{18,65,67,68,69,
//! 72,bandai,n106,vrc6,vrc7,mmc1}.c (CaH4e3, FCEUX team, Xodnizel) and 21_22_23_25.c,
//! asic_vrc2and4.c (NewRisingSun), GPL-2.0-or-later. Follow the pinned
//! IRQ thresholds, including H3001's signed counter and delayed underflow.

use super::{Cartridge, Mirroring, serial::Serial};
use crate::snapshot::snapshot_record;

#[derive(Clone, Debug, Default)]
pub(super) struct Registers {
    prg: [u8; 3],
    chr: [u16; 8],
    mirror: u8,
    nt: [u8; 4],
    mode: u8,
    command: u8,
    port: u8,
    pending_chr: [u8; 8],
    pub(super) irq: bool,
    pub(super) enabled: bool,
    count: u16,
    reload: u16,
    divider: i32,
    control: u8,
    low_next: bool,
    competition_cycles: u32,
    small: Serial,
    large: Serial,
    pub(super) sound: super::sound::Expansion,
}
snapshot_record!(Registers {
    prg,
    chr,
    mirror,
    nt,
    mode,
    command,
    port,
    pending_chr,
    irq,
    enabled,
    count,
    reload,
    divider,
    control,
    low_next,
    competition_cycles,
    small,
    large,
    sound
});

fn byte(word: &mut u16, high: bool, value: u8) {
    let mut bytes = word.to_le_bytes();
    bytes[usize::from(high)] = value;
    *word = u16::from_le_bytes(bytes);
}
fn nibble(word: &mut u16, index: u16, value: u8) {
    let shift = index * 4;
    *word = (*word & !(15 << shift)) | (u16::from(value & 15) << shift);
}

impl Registers {
    pub(super) fn power(mapper: u16, sub: u8) -> Option<Box<Self>> {
        let mut r = Self::default();
        match mapper {
            18 => {
                r.prg = [0, 1, 254];
                r.mirror = 1;
            }
            65 => {
                r.prg[2] = 254;
                r.mirror = 1;
            }
            19 => {
                r.mode = 0xc0;
                r.nt = [255; 4];
            }
            69 => r.count = 65535,
            21 | 23 | 25 if sub != 3 => {
                r.mode = 1;
                r.chr = [0, 1, 2, 3, 4, 5, 6, 7];
            }
            105 => r.enabled = true,
            16 | 26 | 85 | 67 | 68 | 72 | 153 | 157 | 159 => {}
            _ => return None,
        }
        Some(Box::new(r))
    }

    pub(super) fn valid(&self, mapper: u16) -> bool {
        (0..=341).contains(&self.divider)
            && self.small.valid()
            && self.large.valid()
            && self.sound.valid(mapper)
    }

    pub(super) fn mirroring(&self) -> Mirroring {
        match self.mirror & 3 {
            0 => Mirroring::Vertical,
            1 => Mirroring::Horizontal,
            2 => Mirroring::SingleScreen0,
            _ => Mirroring::SingleScreen1,
        }
    }

    pub(super) fn prg_page(&self, m: u16, slot: usize) -> usize {
        let first = usize::from(self.prg[0]);
        let bank = match m {
            153 => usize::from(self.chr[0] & 1) * 16 + if slot < 2 { first & 15 } else { 15 },
            157 => {
                if slot < 2 {
                    first & 15
                } else {
                    15
                }
            }
            68 => {
                if slot < 2 {
                    first & 7
                } else {
                    7
                }
            }
            16 | 67 | 72 | 159 => {
                if slot < 2 {
                    first
                } else {
                    255
                }
            }
            21 | 23 | 25 => {
                let index = if self.mode & 2 != 0 && slot & 1 == 0 {
                    slot ^ 2
                } else {
                    slot
                };
                return if index < 2 {
                    usize::from(self.prg[index] & 63)
                } else {
                    60 + index
                };
            }
            26 if slot < 2 => return first * 2 + slot,
            19 if slot == 3 => return 63,
            _ if slot == 3 => return usize::MAX,
            _ => return usize::from(self.prg[slot]),
        };
        bank * 2 + (slot & 1)
    }

    pub(super) fn chr_page(&self, m: u16, page: usize) -> usize {
        match m {
            105 | 153 | 157 => page,
            67 | 68 => usize::from(self.chr[page / 2]) * 2 + (page & 1),
            72 => usize::from(self.chr[0]) * 8 + page,
            _ => usize::from(self.chr[page] & 511),
        }
    }

    pub(super) fn remaps(&self, m: u16, a: u16) -> bool {
        match m {
            16 | 159 => a >= 0x6000 && a & 15 < 10,
            153 => a >= 0x8000 && a & 15 < 10,
            157 => a >= 0x8000 && matches!(a & 15, 8 | 9),
            18 => matches!(a, 0x8000..=0xdfff) || a & 0xf003 == 0xf002,
            19 => matches!(a, 0x8000..=0xf7ff),
            21 | 23 | 25 => (0x8000..0xf000).contains(&a),
            26 => matches!(a & 0xf003, 0x8000 | 0xb003 | 0xc000 | 0xd000..=0xe003),
            65 => matches!(a, 0x8000 | 0x9001 | 0xa000 | 0xb000..=0xb007 | 0xc000),
            67 => matches!(a >> 12, 8..=11 | 14 | 15) && a & 0x800 != 0,
            68 => a >= 0x8000,
            69 => (0xa000..0xc000).contains(&a) && self.command <= 12,
            85 => {
                matches!(a,0x8000..=0x8fff|0xa000..=0xdfff) || matches!(a & 0xf018, 0x9000 | 0xe000)
            }
            72 => a >= 0x6000,
            _ => false,
        }
    }

    // Run at the same instruction boundary as the APU hook, before writes.
    pub(super) fn tick(&mut self, m: u16, cycles: u32) {
        if m == 105 {
            self.competition_cycles = self.competition_cycles.saturating_add(cycles);
            // The reference frontend starts with all DIP switches clear.
            if self.competition_cycles >= 0x2000_0000 {
                self.competition_cycles = 0;
                self.irq = true;
            }
            return;
        }
        if matches!(m, 21 | 23 | 25 | 26 | 85) {
            for _ in 0..cycles {
                if self.control & 4 == 0 {
                    self.divider -= 3;
                    if self.divider > 0 {
                        continue;
                    }
                    self.divider += 341;
                }
                self.count = self.count.wrapping_add(1) & 255;
                if self.count == 0 {
                    self.irq = true;
                    self.count = self.reload & 255;
                }
            }
            return;
        }
        if m == 18 && self.count == 0 {
            return;
        }
        if m == 19 {
            self.count = self.count.saturating_add(cycles as u16).min(32767);
            if self.count < 32767 {
                return;
            }
        } else {
            let hit = if matches!(m, 18 | 69) {
                cycles >= u32::from(self.count)
            } else {
                // Bandai, H3001 and Sunsoft-3 all subtract into int16_t in
                // fb919fb, even for a programmed value above $7FFF.
                self.count = self.count.wrapping_sub(cycles as u16);
                let threshold = match m {
                    65 => -5,
                    67 => 0,
                    _ => -1,
                };
                (self.count as i16) <= threshold
            };
            if !hit {
                if matches!(m, 18 | 69) {
                    self.count -= cycles as u16;
                }
                return;
            }
            self.count = if m == 18 { 0 } else { 65535 };
        }
        self.irq = true;
        self.enabled = false;
    }

    pub(super) fn competition(&mut self, pins: [u8; 2]) {
        for pin in pins {
            self.enabled = pin & 16 == 0;
            if !self.enabled {
                self.competition_cycles = 0;
                self.irq = false;
            }
        }
    }

    fn enable(&mut self, on: bool) {
        self.enabled = on;
        self.irq = false;
    }

    fn bandai(&mut self, m: u16, a: u16, v: u8, ram: &mut [u8]) {
        match a & 15 {
            0 if m == 157 => {
                self.port = (v & 8) << 2;
                self.small.drive(self.port | self.mode, ram, false);
            }
            i @ 0..=7 if m != 157 => self.chr[usize::from(i)] = v.into(),
            8 => self.prg[0] = v,
            9 => self.mirror = v,
            10 => {
                self.count = self.reload;
                self.enable(v & 1 != 0);
            }
            11 | 12 => byte(&mut self.reload, a & 1 == 0, v),
            13 if m == 157 => {
                self.mode = v & !32;
                self.large.drive(v, &mut ram[256..], true);
                self.small.drive(self.port | self.mode, ram, false);
            }
            13 if m == 16 => self.large.drive(v, ram, true),
            13 if m == 159 => self.small.drive(v, ram, false),
            _ => {}
        }
    }

    fn jaleco(&mut self, a: u16, v: u8) {
        let i = usize::from(((a >> 12) & 7) * 2 + ((a >> 1) & 1));
        match a & 0xf003 {
            0x8000..=0x9001 => {
                let shift = (a & 1) * 4;
                self.prg[i] = (self.prg[i] & !(15 << shift)) | ((v & 15) << shift);
            }
            0xa000..=0xd003 => nibble(&mut self.chr[i - 4], a & 1, v),
            0xe000..=0xe003 => nibble(&mut self.reload, a & 3, v),
            0xf000 => self.count = self.reload,
            0xf001 => self.enable(v & 1 != 0),
            0xf002 => self.mirror = if v & 2 != 0 { 2 } else { v ^ 1 },
            _ => {}
        }
    }

    fn namco(&mut self, a: u16, v: u8, ram: &mut [u8]) {
        match a >> 11 {
            9 => ram[self.take_port_index()] = v,
            10 | 11 => {
                if a >= 0x5800 {
                    self.enabled = v & 128 != 0;
                }
                self.irq = false;
                byte(&mut self.count, a >= 0x5800, v);
                self.count &= 32767;
            }
            16..=23 => self.pending_chr[usize::from(a >> 11 & 7)] = v,
            24..=27 => self.nt[usize::from(a >> 11 & 3)] = v,
            28..=30 => {
                self.prg[usize::from(a >> 11 & 3)] = v & 63;
                if a >> 11 == 29 {
                    self.mode = v;
                }
            }
            31 => self.port = v,
            _ => {}
        }
        // The reference leaves the previous pattern page connected while
        // high CHR numbers are inhibited. Reapply them on a mode change.
        if matches!(a >> 11, 16..=23 | 29) {
            for (i, &bank) in self.pending_chr.iter().enumerate() {
                if bank < 224 || self.mode & (64 << (i / 4)) != 0 {
                    self.chr[i] = bank.into();
                }
            }
        }
    }

    fn take_port_index(&mut self) -> usize {
        let address = self.port;
        if address & 128 != 0 {
            self.port = self.port.wrapping_add(1) | 128;
        }
        8192 + usize::from(address & 127)
    }

    fn vrc4(&mut self, m: u16, sub: u8, a: u16, v: u8) {
        let (lo, hi) = match (m, sub) {
            (21, 1) => (2, 4),
            (21, 2) => (64, 128),
            (21, _) => (66, 132),
            (23, 1) => (1, 2),
            (23, 2) => (4, 8),
            (23, _) => (5, 10),
            (25, 1) => (2, 1),
            (25, 2) => (8, 4),
            _ => (10, 5),
        };
        let pin = u16::from(a & lo != 0) + 2 * u16::from(a & hi != 0);
        match (a >> 12, pin) {
            (8 | 10, _) => self.prg[usize::from(a >> 13 & 1)] = v,
            (9, 0) => self.mirror = v,
            (9, 2) => self.mode = v,
            (11..=14, _) => {
                let i = usize::from(((a >> 12) - 11) * 2 + pin / 2);
                if pin & 1 == 0 {
                    nibble(&mut self.chr[i], 0, v);
                } else {
                    self.chr[i] = (self.chr[i] & 15) | (u16::from(v) << 4);
                }
            }
            (15, 0 | 1) => nibble(&mut self.reload, pin, v),
            (15, 2) => {
                self.control = v;
                self.enable(v & 2 != 0);
                if self.enabled {
                    self.count = self.reload;
                    self.divider = 341;
                }
            }
            (15, 3) => self.enable(self.control & 1 != 0),
            _ => {}
        }
    }

    fn vrc6(&mut self, a: u16, v: u8) {
        let addr = (a & !3) | ((a & 1) << 1) | ((a & 2) >> 1);
        match addr & 0xf003 {
            0x8000 => self.prg[0] = v,
            0xb003 => self.mirror = v >> 2,
            0xc000 => self.prg[2] = v,
            0xd000..=0xe003 => {
                self.chr[usize::from(((addr >> 12) - 13) * 4 + (addr & 3))] = v.into()
            }
            0xf000..=0xf002 => self.konami_irq(addr & 3, v),
            _ if (0x9000..=0xb002).contains(&addr) && addr & 3 != 3 => {
                self.sound.vrc6_write(addr, v)
            }
            _ => {}
        }
    }

    fn konami_irq(&mut self, index: u16, v: u8) {
        match index {
            0 => {
                self.reload = v.into();
                self.irq = false;
            }
            1 => {
                self.control = v & 1;
                self.enable(v & 2 != 0);
                self.divider = 341;
                if self.enabled {
                    self.count = self.reload;
                }
            }
            2 => self.enable(self.control & 1 != 0),
            _ => {}
        }
    }

    fn vrc7(&mut self, a: u16, v: u8) {
        let address = (a | ((a & 8) << 1)) & 0xf010;
        match address {
            0x8000 => self.prg[0] = v,
            0x8010 => self.prg[1] = v,
            0x9000 => self.prg[2] = v,
            0xa000..=0xd010 => {
                self.chr[usize::from(((a >> 12) - 10) * 2 + ((address >> 4) & 1))] = v.into()
            }
            0xe000 => self.mirror = v,
            0xe010 => self.konami_irq(0, v),
            0xf000 => self.konami_irq(1, v),
            0xf010 => self.konami_irq(2, v),
            _ => {}
        }
    }

    fn sunsoft(&mut self, m: u16, a: u16, v: u8) {
        match (m, a >> 11) {
            (67, 17 | 19 | 21 | 23) | (68, 16..=23) => {
                self.chr[usize::from(a >> 12 & 3)] = v.into()
            }
            (67, 24 | 25) => {
                byte(&mut self.count, !self.low_next, v);
                self.low_next = !self.low_next;
            }
            (67, 27) => {
                self.low_next = false;
                self.enable(v & 16 != 0);
            }
            (68, 24..=27) => self.nt[usize::from(a >> 12 & 1)] = v | 128,
            (67, 29) | (68, 28 | 29) => self.mirror = v,
            (67, 31) | (68, 30 | 31) => self.prg[0] = v,
            (69, 16..=19) => self.command = v & 15,
            (69, 20..=23) => match self.command {
                i @ 0..=7 => self.chr[usize::from(i)] = v.into(),
                8 => self.mode = v,
                i @ 9..=11 => self.prg[usize::from(i - 9)] = v,
                12 => self.mirror = v,
                13 => self.enable(v != 0),
                i => byte(&mut self.count, i == 15, v),
            },
            (69, 24..=31) => self.sound.write(a, v),
            _ => {}
        }
    }

    pub(super) fn write(&mut self, m: u16, sub: u8, a: u16, v: u8, ram: &mut [u8]) {
        match m {
            16 | 159 if a >= 0x6000 => self.bandai(m, a, v, ram),
            19 => self.namco(a, v, ram),
            _ if a < 0x8000 && !(m == 72 && a >= 0x6000) => {}
            153 | 157 => self.bandai(m, a, v, ram),
            18 => self.jaleco(a, v),
            21 | 23 | 25 => self.vrc4(m, sub, a, v),
            26 => self.vrc6(a, v),
            85 => self.vrc7(a, v),
            65 => match a {
                0x8000 | 0xa000 | 0xc000 => self.prg[usize::from(a >> 13 & 3)] = v,
                0x9001 => self.mirror = v >> 7,
                0x9003 => self.enable(v & 128 != 0),
                0x9004 => self.count = self.reload,
                0x9005 | 0x9006 => byte(&mut self.reload, a & 1 != 0, v),
                0xb000..=0xb007 => self.chr[usize::from(a & 7)] = v.into(),
                _ => {}
            },
            67..=69 => self.sunsoft(m, a, v),
            72 => {
                if v & 128 != 0 {
                    self.prg[0] = v & 15;
                }
                if v & 64 != 0 {
                    self.chr[0] = (v & 15).into();
                }
            }
            _ => {}
        }
    }
}

impl Cartridge {
    #[inline]
    pub(crate) fn timer_running(&self) -> bool {
        self.cycle.as_ref().is_some_and(|r| r.enabled)
    }

    #[inline]
    pub(crate) fn clock_cpu(&mut self, cycles: u32) -> bool {
        if let Some(r) = &mut self.cycle
            && r.enabled
        {
            r.tick(self.mapper, cycles);
            return r.irq;
        }
        false
    }

    pub(crate) fn serial_read(&self, bus: u8) -> u8 {
        let Some(r) = &self.cycle else {
            return bus;
        };
        // No scanner input in the SDK: Datach D3 stays at its idle level.
        let mask = if self.mapper == 157 { 0xe7 } else { 0xef };
        (bus & mask) | (u8::from(r.small.output || r.large.output) << 4)
    }

    pub(super) fn namco_read(&mut self, a: u16) -> Option<u8> {
        let value = self.namco_peek(a);
        if a >> 11 == 9 {
            self.cycle.as_mut()?.take_port_index();
        }
        value
    }

    pub(super) fn namco_peek(&self, a: u16) -> Option<u8> {
        let r = self.cycle.as_ref()?;
        match a >> 11 {
            9 => Some(self.prg_ram[8192 + usize::from(r.port & 127)]),
            10 => Some(r.count as u8),
            11 => Some((r.count >> 8) as u8),
            _ => None,
        }
    }

    pub(super) fn external_nt(&self, a: u16) -> Option<usize> {
        let r = self.cycle.as_ref()?;
        let page = match self.mapper {
            19 => {
                let bank = r.nt[usize::from(a >> 10 & 3)];
                if bank >= 224 {
                    return None;
                }
                bank
            }
            68 if r.mirror & 16 != 0 => r.nt[self.nametable_offset(a, 2) >> 10] | 128,
            _ => return None,
        };
        Some(super::chr_offset(
            usize::from(page),
            1024,
            a,
            self.chr.len(),
        ))
    }

    pub(super) fn namco_ciram(&self, a: u16) -> usize {
        self.cycle.as_ref().map_or(0, |r| {
            usize::from(r.nt[usize::from(a >> 10 & 3)] & 1) * 1024
        })
    }

    pub(super) fn window(&self) -> u8 {
        self.cycle.as_ref().map_or(0, |r| r.mode)
    }

    pub(super) fn vrc4(&self) -> bool {
        matches!(self.mapper, 21 | 23 | 25) && self.cycle.is_some()
    }

    pub(super) fn vrc4_ram_disabled(&self) -> bool {
        self.vrc4()
            && (self.prg_ram.is_empty() || (self.prg_ram.len() < 8192 && self.window() & 1 == 0))
    }

    pub(crate) fn flush_audio(&mut self, apu: &mut crate::apu::Apu, ts: u32, write: Option<u16>) {
        let Some(r) = &mut self.cycle else {
            return;
        };
        match self.mapper {
            19 if write.is_none() || (write.is_some_and(|a| a >> 11 == 9) && r.port & 64 != 0) => {
                r.sound
                    .namco(apu, ts, &self.prg_ram[8192..], write.is_none());
            }
            26 if write.is_none_or(|a| (0x9000..=0xb002).contains(&a) && a & 3 != 3) => {
                r.sound.vrc6(apu, ts, write)
            }
            85 if write.is_none() => {
                if let Some(fm) = &mut self.fm {
                    fm.finish(apu, ts);
                }
            }
            69 if write.is_none_or(|a| a >= 0xe000) => r.sound.sunsoft(apu, ts, write.is_none()),
            _ => {}
        }
    }
}
