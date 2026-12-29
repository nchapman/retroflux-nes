//! VRC7: six two-operator FM channels, mixed at the output sample rate.
//! Behavior: FCEUmm fb919fb boards/vrc7.c (CaH4e3, GPL-2.0-or-later)
//! and emu2413.c (Mitsutaka Okazaki, VRC7 modifications by Xodnizel).
//! Model each slot's changing phase, envelope and output history separately
//! from the patch parameters derived once per frame. No floating point or
//! table pointers in save states.

mod tables;
use crate::{apu::Apu, snapshot::snapshot_record};
use tables::{AMPLITUDE, ATTACK, LOG_SINE, TREMOLO, VIBRATO};

// Hardware patch bytes measured by Nuke.YKT (2019-03-19, NESdev VRC7 audio).
const INSTRUMENTS: [u64; 15] = [
    0x03210506_e8814227,
    0x1341140d_d8f62312,
    0x11110808_fab22012,
    0x31610c07_a8646127,
    0x32211e06_e1760128,
    0x02010600_a3e2f4f4,
    0x21611d07_82811107,
    0x23212217_a2720117,
    0x35112500_40737201,
    0xb5010f0f_a8a55102,
    0x17c12407_f8f82212,
    0x71231106_65741816,
    0x0102d305_c9950302,
    0x61630c00_94c033f6,
    0x21720d00_c1d55606,
];

#[derive(Clone, Debug, Default)]
pub(super) struct Synth {
    select: u8,
    active: bool,
    custom: [u8; 8],
    channels: [Channel; 6],
    vibrato: u16,
    tremolo: u16,
}
snapshot_record!(Synth {
    select,
    active,
    custom,
    channels,
    vibrato,
    tremolo
});

#[derive(Clone, Debug, Default)]
struct Channel {
    pitch: u8,
    key: u8,
    instrument: u8,
    operators: [Operator; 2],
    feedback: i32,
}
snapshot_record!(Channel {
    pitch,
    key,
    instrument,
    operators,
    feedback
});

#[derive(Clone, Debug, Default)]
struct Operator {
    phase: u32,
    envelope: u32,
    stage: u8,
    previous: i32,
}
snapshot_record!(Operator {
    phase,
    envelope,
    stage,
    previous
});

const OFF: u8 = 0;
const RISE: u8 = 1;
const DECAY: u8 = 2;
const HOLD: u8 = 3;
const FADE: u8 = 4;
const RELEASE: u8 = 5;
const SILENCE: u32 = 1 << 22;

struct Voice {
    increment: u32,
    level: u32,
    flags: u8,
    half_wave: bool,
    attack: u32,
    decay: u32,
    sustain_level: u32,
    fade: u32,
    release: u32,
}

// The OPLL divides its crystal by 72. Round to nearest at 48 kHz.
fn rescale(n: u32) -> u32 {
    ((u64::from(n) * 3_579_545 + 1_728_000) / 3_456_000) as u32
}

impl Channel {
    fn voices(&self, custom: [u8; 8]) -> [Voice; 2] {
        const MULTIPLIER: [u32; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];
        const KEY_LEVEL: [u32; 16] = [
            0, 72, 96, 111, 120, 129, 135, 141, 144, 150, 153, 156, 159, 162, 165, 168,
        ];
        let inst = usize::from(self.instrument >> 4);
        let patch = if inst == 0 {
            custom
        } else {
            INSTRUMENTS[inst - 1].to_be_bytes()
        };
        let pitch = u32::from(self.pitch) + u32::from(self.key & 1) * 256;
        let octave = u32::from(self.key >> 1 & 7);
        std::array::from_fn(|i| {
            let flags = patch[i];
            let scale = if flags & 16 != 0 {
                octave * 2 + pitch / 256
            } else {
                octave / 2
            };
            let speed = |rate: u8, attack: bool| {
                if rate == 0 {
                    return 0;
                }
                let shift = (u32::from(rate) + scale / 4).min(15);
                let base = 4 + scale % 4;
                if attack {
                    rescale((3 * base) << (shift + 1))
                } else {
                    rescale(base << (shift - 1))
                }
            };
            let kl = patch[i + 2] >> 6;
            let offset = KEY_LEVEL[pitch as usize / 32].saturating_sub(24 * (7 - octave)) / 4;
            let extra = if kl == 0 {
                0
            } else {
                (offset >> (3 - kl)) * 8 / 3
            };
            let volume = if i == 0 {
                patch[2] & 63
            } else {
                (self.instrument & 15) * 4
            };
            let attack = patch[i + 4] >> 4;
            let sustain = u32::from(patch[i + 6] >> 4);
            let tail = patch[i + 6] & 15;
            let release = if self.key & 32 != 0 {
                5
            } else if flags & 32 != 0 {
                tail
            } else {
                7
            };
            Voice {
                increment: rescale(((pitch * MULTIPLIER[usize::from(flags & 15)]) << octave) / 4),
                level: 2 * u32::from(volume) + extra,
                flags,
                half_wave: patch[3] & (8 << i) != 0,
                attack: if attack == 15 {
                    SILENCE
                } else {
                    speed(attack, true)
                },
                decay: speed(patch[i + 4] & 15, false),
                sustain_level: if sustain == 15 {
                    SILENCE
                } else {
                    sustain << 18
                },
                fade: speed(tail, false),
                release: speed(release, false),
            }
        })
    }

    fn key_change(&mut self, key: u8) {
        let old = std::mem::replace(&mut self.key, key);
        if (key ^ old) & 16 == 0 {
            return;
        }
        if key & 16 != 0 {
            for op in &mut self.operators {
                op.phase = 0;
                op.envelope = 0;
                op.stage = RISE;
            }
        } else {
            let carrier = &mut self.operators[1];
            if carrier.stage == RISE {
                carrier.envelope = carrier.attack_level() << 15;
            }
            carrier.stage = RELEASE;
        }
    }

    fn sample(&mut self, voices: &[Voice; 2], feedback: u8, pm: u32, am: u32) -> i32 {
        let [modulator, carrier] = &mut self.operators;
        let m = modulator.advance(&voices[0], pm, am);
        let c = carrier.advance(&voices[1], pm, am);
        if carrier.stage == OFF {
            return 0;
        }
        let delta = if feedback == 0 {
            0
        } else {
            self.feedback >> (8 - feedback)
        };
        self.feedback = modulator.output(&voices[0], m, delta);
        carrier.output(&voices[1], c, self.feedback)
    }
}

impl Operator {
    fn attack_level(&self) -> u32 {
        ATTACK[(self.envelope >> 15) as usize]
    }

    fn advance(&mut self, voice: &Voice, pm: u32, am: u32) -> u32 {
        let delta = if voice.flags & 64 != 0 {
            voice.increment * pm / 256
        } else {
            voice.increment
        };
        self.phase = (self.phase + delta) & 0x3ffff;
        let mut attenuation = self.envelope >> 15;
        match self.stage {
            RISE => {
                attenuation = self.attack_level();
                self.envelope += voice.attack;
                if self.envelope >= SILENCE {
                    self.envelope = 0;
                    self.stage = DECAY;
                    attenuation = 0;
                }
            }
            DECAY => {
                self.envelope += voice.decay;
                if self.envelope >= voice.sustain_level {
                    self.envelope = voice.sustain_level;
                    self.stage = if voice.flags & 32 != 0 { HOLD } else { FADE };
                }
            }
            HOLD => {
                if voice.flags & 32 == 0 {
                    self.stage = FADE;
                }
            }
            FADE | RELEASE => {
                if self.envelope >= SILENCE {
                    self.stage = OFF;
                    attenuation = 127;
                } else {
                    self.envelope += if self.stage == FADE {
                        voice.fade
                    } else {
                        voice.release
                    };
                }
            }
            _ => attenuation = 127,
        }
        2 * (voice.level + attenuation) + if voice.flags & 128 != 0 { am } else { 0 }
    }

    fn output(&mut self, voice: &Voice, level: u32, delta: i32) -> i32 {
        let phase = ((self.phase >> 9) as i32 + delta) as usize & 511;
        let negative = phase >= 256;
        let index = if phase & 128 == 0 {
            phase & 127
        } else {
            127 - (phase & 127)
        };
        let attenuation = if negative && voice.half_wave {
            255
        } else {
            usize::from(LOG_SINE[index])
        };
        let sample = if level >= 255 {
            0
        } else {
            let magnitude = AMPLITUDE
                .get(attenuation + level as usize)
                .copied()
                .unwrap_or(0);
            if negative && !voice.half_wave {
                -magnitude
            } else {
                magnitude
            }
        };
        let old = std::mem::replace(&mut self.previous, sample);
        (sample + old) >> 1
    }
}

impl Synth {
    pub(super) fn valid(&self) -> bool {
        self.channels.iter().all(|ch| {
            ch.feedback.unsigned_abs() <= 2047
                && ch.operators.iter().all(|op| {
                    op.phase < 1 << 18
                        && op.envelope <= 2 * SILENCE
                        && (op.stage != RISE || op.envelope < SILENCE)
                        && op.stage <= RELEASE
                        && op.previous.unsigned_abs() <= 2047
                })
        })
    }

    pub(super) fn write(&mut self, a: u16, value: u8) {
        if a != 0x9030 {
            if a & 0xf010 == 0x9010 {
                self.select = value & 63;
            }
            return;
        }
        self.active = true;
        let index = usize::from(self.select & 15);
        if self.select < 8 {
            self.custom[index] = value;
        } else if let Some(ch) = self.channels.get_mut(index) {
            match self.select >> 4 {
                1 => ch.pitch = value,
                2 => ch.key_change(value),
                3 => ch.instrument = value,
                _ => {}
            }
        }
    }

    pub(super) fn finish(&mut self, apu: &mut Apu, ts: u32) {
        if !self.active {
            return;
        }
        let patches = self.channels.each_ref().map(|ch| {
            let number = usize::from(ch.instrument >> 4);
            let feedback = if number == 0 {
                self.custom[3]
            } else {
                (INSTRUMENTS[number - 1] >> 32) as u8
            };
            (ch.voices(self.custom), feedback & 7)
        });
        for slot in 0..apu.expansion_end(ts) / 16 {
            self.vibrato = self.vibrato.wrapping_add(9);
            self.tremolo = self.tremolo.wrapping_add(5);
            let pm = VIBRATO[usize::from(self.vibrato >> 8)];
            let am = TREMOLO[usize::from(self.tremolo >> 8)];
            let mut sample = 32768;
            for (ch, (voices, gain)) in self.channels.iter_mut().zip(&patches) {
                sample += ch.sample(voices, *gain, pm, am);
            }
            // The reference adds a biased sample at twice native amplitude.
            // Divide evenly over four bins for the bandlimited mixer.
            for bin in 0..4 {
                apu.expansion_add(
                    slot * 16 + bin * 4,
                    i64::from((sample + (bin as i32 & 1)) / 2),
                );
            }
        }
    }
}
