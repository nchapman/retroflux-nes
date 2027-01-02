//! Expansion voices in the 16-tick reference mix. Behavioral source:
//! FCEUmm fb919fb boards/n106.c, vrc6.c and 69.c (Xodnizel, CaH4e3,
//! GPL-2.0-or-later). The reference mixes three fixed-volume 5B tones
//! (not its envelope or noise generator) and eight N163 wavetable voices.

use crate::apu::{Apu, NESINCSIZE};
use crate::snapshot::snapshot_record;

#[derive(Clone, Debug, Default)]
pub(super) struct Expansion {
    select: u8,
    regs: [u8; 14],
    position: [u8; 8],
    phase: [i64; 8],
    cursor: [u32; 3],
    active: bool,
    saw: u8,
}
snapshot_record!(Expansion {
    select,
    regs,
    position,
    phase,
    cursor,
    active,
    saw
});

impl Expansion {
    pub(super) fn valid(&self, mapper: u16) -> bool {
        self.select < 14
            && self.cursor.iter().all(|&v| v < 16)
            // A period write need not reload the counter. Bound it by the
            // largest possible reload, not the currently programmed period.
            && self.phase.iter().enumerate().all(|(i, &phase)| match (mapper, i) {
                (19, _) => i32::try_from(phase).is_ok(), // N163 wraps signed
                (26, 0..=1) => (0..=4096 << 17).contains(&phase), // VRC6 pulse
                (26, 2) => (0..=4096 << 18).contains(&phase), // VRC6 saw
                (69, 0..=2) => (0..=4096 << 21).contains(&phase), // Sunsoft 5B
                _ => phase == 0,
            })
    }

    pub(super) fn write(&mut self, a: u16, v: u8) {
        if a < 0xe000 {
            // fb919fb 69.c uses modulo 14, not a four-bit address mask.
            self.select = v % 14;
        } else {
            self.regs[usize::from(self.select)] = v;
        }
    }

    pub(super) fn sunsoft(&mut self, apu: &mut Apu, ts: u32, frame: bool) {
        if !frame {
            self.active = true;
        }
        if !self.active {
            return;
        }
        let end = apu.expansion_end(ts);
        for i in 0..3 {
            // The mixer-control write only flushes channels A and B.
            if !frame && !matches!(self.select, 0..=5 | 7..=10) {
                continue;
            }
            let selected = match self.select {
                7 => i < 2,
                8..=10 => i + 8 == usize::from(self.select),
                _ => i == usize::from(self.select / 2),
            };
            if !frame && !selected {
                continue;
            }
            let start = std::mem::replace(&mut self.cursor[i], if frame { end & 15 } else { end });
            let volume = i64::from(self.regs[8 + i] & 15) * 6;
            if volume == 0 || self.regs[7] & (1 << i) != 0 {
                continue;
            }
            let period = u16::from_le_bytes([self.regs[i * 2], self.regs[i * 2 + 1] & 15]);
            let reload = (i64::from(period) + 1) << 21;
            for tick in start..end {
                if self.position[i] & 1 != 0 {
                    apu.expansion_add(tick, volume);
                }
                self.phase[i] -= NESINCSIZE;
                if self.phase[i] <= 0 {
                    self.phase[i] += reload;
                    self.position[i] ^= 1;
                }
            }
        }
    }

    pub(super) fn vrc6_write(&mut self, addr: u16, value: u8) {
        let index = ((addr >> 12) - 9) * 4 + (addr & 3);
        self.regs[usize::from(index)] = value;
    }

    // fb919fb commits VRC6 writes *before* running the affected channel.
    pub(super) fn vrc6(&mut self, apu: &mut Apu, ts: u32, write: Option<u16>) {
        let end = apu.expansion_end(ts);
        for i in 0..3 {
            if write.is_some_and(|a| usize::from(a >> 12) != i + 9) {
                continue;
            }
            let start = std::mem::replace(
                &mut self.cursor[i],
                if write.is_some() { end } else { end & 15 },
            );
            self.vrc6_channel(apu, i, start..end);
        }
    }

    fn vrc6_channel(&mut self, apu: &mut Apu, i: usize, ticks: std::ops::Range<u32>) {
        let r = &self.regs[4 * i..];
        if r[2] & 128 == 0 {
            return;
        }
        let period = 1 + i64::from(u16::from_le_bytes([r[1], r[2] & 15]));
        let saw = i == 2;
        let fixed = !saw && r[0] & 128 != 0;
        for tick in ticks {
            if !saw && (fixed || self.position[i] > (r[0] >> 4 & 7)) {
                apu.expansion_add(tick, i64::from(r[0] & 15) * 12);
            }
            if fixed {
                continue;
            }
            self.phase[i] -= NESINCSIZE;
            while self.phase[i] <= 0 {
                self.phase[i] += period << if saw { 18 } else { 17 };
                self.position[i] = self.position[i].wrapping_add(1) % if saw { 7 } else { 16 };
                if saw {
                    self.saw = if self.position[i] == 0 {
                        0
                    } else {
                        self.saw.wrapping_add(r[0] & 63)
                    };
                }
            }
            if saw {
                apu.expansion_add(tick, i64::from(self.saw >> 3) * 12);
            }
        }
    }

    pub(super) fn namco(&mut self, apu: &mut Apu, ts: u32, ram: &[u8], frame: bool) {
        if !frame {
            self.active = true;
        }
        if !self.active {
            return;
        }
        // Unlike 5B, N163 flushes only complete output samples.
        let end = apu.expansion_end(ts) & !15;
        let start = std::mem::replace(&mut self.cursor[0], if frame { 0 } else { end });
        let voices = usize::from((ram[127] >> 4) & 7) + 1;
        for i in 8 - voices..8 {
            let r = &ram[64 + 8 * i..];
            let frequency = u64::from(r[0]) | (u64::from(r[2]) << 8) | (u64::from(r[4] & 3) << 16);
            let volume = i64::from(r[7] & 15) * 576716;
            if frequency == 0 || volume == 0 || r[4] & 224 == 0 {
                continue;
            }
            let length = 256 - u16::from(r[4] & 252);
            // fb919fb n106.c keeps the interval and the phase in 32 bits, so a
            // slow voice wraps instead of waiting its interval out.
            let interval =
                (((48000u64 << 37) * voices as u64 * 45) / (frequency * 21477272)) as i32;
            let mut phase = self.phase[i] as i32;
            for tick in start..end {
                if phase >= interval {
                    phase = phase.wrapping_sub(interval);
                    self.position[i] = if u16::from(self.position[i]) + 1 >= length {
                        0
                    } else {
                        self.position[i] + 1
                    };
                }
                let addr = r[6].wrapping_add(self.position[i]);
                let sample = (ram[usize::from(addr / 2)] >> ((addr & 1) * 4)) & 15;
                apu.expansion_add(tick, (i64::from(sample) * volume) >> 19);
                phase = phase.wrapping_add(32768);
            }
            self.phase[i] = i64::from(phase);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkpoint_phase_bounds_follow_the_mapper_and_voice() {
        for (mapper, voice, min, max) in [
            (19, 7, i64::from(i32::MIN), i64::from(i32::MAX)),
            (26, 0, 0, 1 << 29),
            (26, 1, 0, 1 << 29),
            (26, 2, 0, 1 << 30),
            (26, 3, 0, 0),
            (69, 0, 0, 1 << 33),
            (69, 1, 0, 1 << 33),
            (69, 2, 0, 1 << 33),
            (69, 3, 0, 0),
            (18, 0, 0, 0),
        ] {
            let mut sound = Expansion::default();
            for phase in [min - 1, min, max, max + 1, i64::MIN, i64::MAX] {
                sound.phase[voice] = phase;
                assert_eq!(
                    sound.valid(mapper),
                    (min..=max).contains(&phase),
                    "mapper {mapper}, voice {voice}, phase {phase}"
                );
            }
        }
    }

    #[test]
    fn namco_phase_wraps_like_the_reference_on_a_slow_voice() {
        // One voice, frequency 5, eight samples long. Its interval overflows
        // 32 bits to a negative one, so the voice steps on every tick until
        // its phase wraps below that.
        let mut ram = [0; 128];
        ram[120] = 5;
        ram[124] = 248;
        ram[127] = 15;
        let mut sound = Expansion::default();
        let mut apu = Apu::power();
        let ts = (0..).find(|&ts| apu.expansion_end(ts) >= 16).unwrap();
        sound.namco(&mut apu, ts, &ram, false);
        assert_eq!(sound.cursor[0], 16);
        assert_eq!(sound.position[7], 2);
        assert_eq!(sound.phase[7], -1874536656);
    }
}
