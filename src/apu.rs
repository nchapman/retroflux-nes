//! APU reference mixer, frame counter and DMC, ported from the model
//! verified sample-exact against the pinned core.
//!
//! The pipeline accumulates per-channel amplitude into 16-step slots, applies
//! the two-stage post filter, and emits the actual 48 kHz sample count for the
//! frame. Constants were measured on the reference (see `tables`).

#[cfg(feature = "profile")]
use crate::profile::{Counter, add};
use crate::snapshot::snapshot_record;
use crate::tables::{DMC_TABLE, LENGTH_TABLE, NOISE_TABLE, RECT_DUTIES, WL1_BASE, WL2_BASE};
use retroflux_dsp::round_shift;
use retroflux_sdk::StereoSample;

const SOUNDTSINC: u64 = 152_727;
pub(crate) const NESINCSIZE: i64 = 305_454;
const VMUL: i64 = 175_964;
const MUL1: i64 = 128;
const MUL2: i64 = 32;
const FHINC: i64 = 357_960;
const WAVE_SLOTS: usize = 4096;

// Optional 4x mixer: four ticks per bin, then decimate 192 -> 48 kHz.
// First half of a symmetric, unity-gain Q17 Blackman-windowed sinc:
// 64 taps, 21 kHz cutoff. Normalize each half to 65536, round to nearest,
// and correct the center pair for exact DC gain. Multiply by four on
// output to match the reference mixer's 16-tick sum.
const FIR: [i64; 32] = [
    0, 1, 5, 8, 1, -23, -57, -78, -52, 41, 181, 295, 283, 72, -316, -723, -894, -599, 208, 1275,
    2075, 2011, 733, -1555, -3986, -5232, -3991, 419, 7615, 16093, 23641, 28085,
];
const HISTORY: usize = 2 * FIR.len() - 4;

fn decimate(window: &[i64]) -> i64 {
    let mut sum = 0;
    for (i, coefficient) in FIR.iter().enumerate() {
        // Four ticks including expansion sound per bin, even with another bin's
        // worth of restored data, fit easily in i32 as a pair. This lets
        // SIMD use widening multiplies without narrowing the accumulator.
        let pair = (window[i] + window[63 - i]) as i32;
        sum += coefficient * i64::from(pair);
    }
    round_shift::<15>(sum)
}

fn wl1(index: usize) -> i64 {
    (WL1_BASE[index & 31] >> 4) as i64
}

fn wl2(index: usize) -> i64 {
    (WL2_BASE[index.min(202)] >> 4) as i64
}

fn check_freq(cf: u16, sr: u8) -> bool {
    if sr & 8 == 0 {
        let m = cf >> (sr & 7);
        if (m + cf) & 0x800 != 0 {
            return false;
        }
    }
    true
}

/// The APU: pulse / triangle / noise / DMC channels, frame counter and mixer.
#[derive(Clone, Debug)]
pub struct Apu {
    // Startup mode is checked in the machine header. The same 4096 slots
    // fit 60 history bins plus over 1000 outputs (NTSC uses about 799).
    pub(crate) bandlimited: bool,
    wave: Vec<i64>,
    // Pulse channels.
    sq_chbc: u32,
    sqacc: [i64; 2],
    duty: [u8; 2],
    duty_mode: [u8; 2],
    freq: [u16; 2],
    length: [u8; 2],
    sq_enabled: u8,
    sweep_reg: [u8; 2],
    acc1: i64,
    acc2: i64,
    // Triangle / noise / DMC output path.
    tnd_chbc: u32,
    triacc: i64,
    noiseacc: i64,
    tristep: u8,
    tcout: u8,
    nreg: u16,
    tri_period: u16,
    tri_len: u8,
    tricount: u8,
    noise_len: u8,
    noise_period: u8,
    noise_short: bool,
    dmc: u8,
    tnd_enabled: u8,
    // DMC sample playback.
    dmc_format: u8,
    dmc_period: i64,
    dmc_acc: i64,
    dmc_bits: u8,
    dmc_shift: u8,
    dmc_have_sample: bool,
    dmc_have_dma: bool,
    dmc_buf: u8,
    dmc_addr: u16,
    dmc_size: u16,
    dmc_addr_latch: u8,
    dmc_size_latch: u8,
    // Frame counter / envelope / sweep sequencer.
    fhcnt: i64,
    fcnt: u8,
    acc: u32,
    next_hook: u32,
    psg: [u8; 16],
    tri_mode: bool,
    sweep_count: [i32; 2],
    sweep_reload: [bool; 2],
    sweep_on: [bool; 2],
    env_reload: [bool; 3],
    env_decvol: [u8; 3],
    env_count: [u8; 3],
    offs: u32,
    irq_frame_mode: u8,
    frame_irq: bool,
    dmc_irq: bool,
    /// Samples produced by the most recent frame.
    pub samples: Vec<StereoSample>,
    /// MMC5 expansion sound, which the frame's output also mixes in.
    mmc5: Mmc5Sound,
}

snapshot_record!(Apu {
    wave,
    sq_chbc,
    sqacc,
    duty,
    duty_mode,
    freq,
    length,
    sq_enabled,
    sweep_reg,
    acc1,
    acc2,
    tnd_chbc,
    triacc,
    noiseacc,
    tristep,
    tcout,
    nreg,
    tri_period,
    tri_len,
    tricount,
    noise_len,
    noise_period,
    noise_short,
    dmc,
    tnd_enabled,
    dmc_format,
    dmc_period,
    dmc_acc,
    dmc_bits,
    dmc_shift,
    dmc_have_sample,
    dmc_have_dma,
    dmc_buf,
    dmc_addr,
    dmc_size,
    dmc_addr_latch,
    dmc_size_latch,
    fhcnt,
    fcnt,
    acc,
    next_hook,
    psg,
    tri_mode,
    sweep_count,
    sweep_reload,
    sweep_on,
    env_reload,
    env_decvol,
    env_count,
    offs,
    irq_frame_mode,
    frame_irq,
    dmc_irq,
    mmc5,
} skip { samples, bandlimited });

/// MMC5 expansion sound: two pulse channels without sweep, envelope decay or
/// length counter, and a PCM DAC. Each channel is flushed to the output up to
/// the sample it was last brought current to.
#[derive(Clone, Debug, Default)]
struct Mmc5Sound {
    /// Pulse timer periods (11 bits), control registers (duty in bits 6-7,
    /// volume in bits 0-3) and which pulses are running.
    wl: [u16; 2],
    env: [u8; 2],
    running: u8,
    /// PCM data (`$5011`) and control (`$5010`; bit 6 silences the DAC).
    raw: u8,
    rawcontrol: u8,
    /// Duty step and timer accumulator per pulse.
    dcount: [i32; 2],
    vcount: [i64; 2],
    /// Output position each channel (pulse 0, pulse 1, PCM) was flushed to.
    bc: [u32; 3],
}

snapshot_record!(Mmc5Sound {
    wl,
    env,
    running,
    raw,
    rawcontrol,
    dcount,
    vcount,
    bc
});

impl Default for Apu {
    fn default() -> Self {
        Self::power()
    }
}

impl Apu {
    /// Power-on state matching the reference reset.
    pub fn power() -> Self {
        let sqacc = (2048i64 << 17) / NESINCSIZE;
        let mut apu = Self {
            bandlimited: false,
            wave: vec![0; WAVE_SLOTS],
            sq_chbc: 0,
            sqacc: [sqacc, sqacc],
            duty: [0, 0],
            duty_mode: [0, 0],
            freq: [0, 0],
            length: [0, 0],
            sq_enabled: 0,
            sweep_reg: [0, 0],
            acc1: 0,
            acc2: 0,
            tnd_chbc: 0,
            triacc: 0,
            noiseacc: 0,
            tristep: 0,
            tcout: 0,
            nreg: 0x4000,
            tri_period: 0,
            tri_len: 0,
            tricount: 0,
            noise_len: 0,
            noise_period: 0,
            noise_short: false,
            dmc: 0,
            tnd_enabled: 0,
            dmc_format: 0,
            dmc_period: DMC_TABLE[0] as i64,
            dmc_acc: 1,
            dmc_bits: 0,
            dmc_shift: 0,
            dmc_have_sample: false,
            dmc_have_dma: false,
            dmc_buf: 0,
            dmc_addr: 0,
            dmc_size: 0,
            dmc_addr_latch: 0,
            dmc_size_latch: 0,
            fhcnt: FHINC,
            fcnt: 0,
            acc: 0,
            next_hook: 0,
            psg: [0; 16],
            tri_mode: false,
            sweep_count: [0, 0],
            sweep_reload: [false, false],
            sweep_on: [false, false],
            env_reload: [false, false, false],
            env_decvol: [0, 0, 0],
            env_count: [0, 0, 0],
            offs: 0,
            irq_frame_mode: 1,
            frame_irq: false,
            dmc_irq: false,
            samples: Vec::new(),
            mmc5: Mmc5Sound::default(),
        };
        apu.schedule();
        apu
    }

    /// Reset pulse, like the reference's sound reset: the frame counter, the
    /// channel timers, length counters and enable flags, the noise shift
    /// register, the DMC unit and the frame IRQ flag restart, while the
    /// register bytes, envelope and sweep units, output positions, filter,
    /// frame IRQ inhibit and the cartridge's expansion sound persist.
    pub fn reset(&mut self) {
        let sqacc = (2048i64 << 17) / NESINCSIZE;
        self.sqacc = [sqacc, sqacc];
        self.freq = [0, 0];
        self.length = [0, 0];
        self.sq_enabled = 0;
        self.sweep_on = [false, false];
        self.tristep = 0;
        self.tricount = 0;
        self.tri_len = 0;
        self.tri_mode = false;
        self.noise_len = 0;
        self.nreg = 0x4000;
        self.dmc = 0;
        self.tnd_enabled = 0;
        self.dmc_format = 0;
        self.dmc_acc = 1;
        self.dmc_bits = 0;
        self.dmc_shift = 0;
        self.dmc_have_sample = false;
        self.dmc_have_dma = false;
        self.dmc_addr = 0;
        self.dmc_size = 0;
        self.dmc_addr_latch = 0;
        self.dmc_size_latch = 0;
        self.fhcnt = FHINC;
        self.fcnt = 0;
        self.acc = 0;
        self.frame_irq = false;
        self.dmc_irq = false;
        self.schedule();
    }

    fn add_run(&mut self, start: u32, n: u32, value: i64) {
        if self.bandlimited {
            self.mix_run::<2, HISTORY>(start, n, value);
        } else {
            self.mix_run::<4, 0>(start, n, value);
        }
    }

    fn mix_run<const SHIFT: u32, const OFFSET: usize>(&mut self, start: u32, n: u32, value: i64) {
        #[cfg(feature = "profile")]
        add(Counter::MixRuns, 1);
        let mut v = start;
        let mut cnt = n;
        while cnt > 0 {
            let width = 1 << SHIFT;
            let c = (width - (v & (width - 1))).min(cnt);
            let slot = OFFSET + (v >> SHIFT) as usize;
            if let Some(w) = self.wave.get_mut(slot) {
                *w += value * c as i64;
            }
            v += c;
            cnt -= c;
        }
    }

    fn flush_squares(&mut self, ts: u32) {
        let end = ((ts as u64) << 16) / SOUNDTSINC;
        let start = self.sq_chbc as u64;
        if end <= start {
            return;
        }
        self.sq_chbc = end as u32;
        let mut inie = [0i64; 2];
        let mut amp = [0i64; 2];
        let mut thresh = [0usize; 2];
        let mut freq = [0i64; 2];
        for x in 0..2 {
            if self.sq_enabled >> x & 1 == 0 {
                continue;
            }
            if self.freq[x] < 8 || self.freq[x] > 0x7ff || self.length[x] == 0 {
                continue;
            }
            if !check_freq(self.freq[x], self.sweep_reg[x]) {
                continue;
            }
            inie[x] = NESINCSIZE;
            amp[x] = self.env_level(x) as i64;
            thresh[x] = RECT_DUTIES[self.duty_mode[x] as usize] as usize;
            freq[x] = ((self.freq[x] as i64 + 1) << 1) << 17;
        }
        let ttable = [
            std::array::from_fn::<i64, 8, _>(|y| if y < thresh[0] { amp[0] } else { 0 }),
            std::array::from_fn::<i64, 8, _>(|y| if y < thresh[1] { amp[1] } else { 0 }),
        ];
        let mix = |d0: u8, d1: u8| -> i64 {
            let idx = (ttable[0][(d0 & 7) as usize] + ttable[1][(d1 & 7) as usize]) as usize;
            wl1(idx)
        };
        let mut totalout = mix(self.duty[0], self.duty[1]);
        if inie[0] == 0 && inie[1] == 0 {
            return;
        }
        let mut v = start;
        while v < end {
            let mut n = end - v;
            for (x, &inie_x) in inie.iter().enumerate() {
                if inie_x != 0 {
                    let acc = self.sqacc[x];
                    let k = if acc <= 0 { 1 } else { (acc - 1) / inie_x + 1 };
                    if (k as u64) < n {
                        n = k as u64;
                    }
                }
            }
            self.add_run(v as u32, n as u32, totalout);
            v += n;
            for (x, &inie_x) in inie.iter().enumerate() {
                self.sqacc[x] -= n as i64 * inie_x;
            }
            for x in 0..2 {
                while inie[x] != 0 && self.sqacc[x] <= 0 {
                    self.sqacc[x] += freq[x];
                    self.duty[x] = (self.duty[x] + 1) & 7;
                    totalout = mix(self.duty[0], self.duty[1]);
                }
            }
        }
    }

    /// Bring MMC5 pulse `p` up to per-frame timestamp `ts`: its duty step
    /// gates its volume into the output until the next register write or
    /// frame end, and the timer only advances while it runs.
    fn flush_mmc5(&mut self, p: usize, ts: u32) {
        let end = ((ts as u64) << 16) / SOUNDTSINC;
        let start = u64::from(self.mmc5.bc[p]);
        if end <= start {
            return;
        }
        self.mmc5.bc[p] = end as u32;
        let m = &mut self.mmc5;
        let period = i64::from(m.wl[p]) + 1;
        let amp = i64::from(m.env[p] & 0xf) << 4;
        let rthresh = RECT_DUTIES[(m.env[p] >> 6) as usize] as i32;
        if period < 8 || m.running >> p & 1 == 0 {
            return;
        }
        let period = period << 18;
        let mut dc = m.dcount[p];
        let mut vc = m.vcount[p];
        let (shift, offset) = if self.bandlimited {
            (2, HISTORY)
        } else {
            (4, 0)
        };
        for v in start..end {
            if dc < rthresh
                && let Some(w) = self.wave.get_mut(offset + (v >> shift) as usize)
            {
                *w += amp;
            }
            vc -= NESINCSIZE;
            while vc <= 0 {
                vc += period;
                dc = (dc + 1) & 7;
            }
        }
        m.dcount[p] = dc;
        m.vcount[p] = vc;
    }

    /// Bring the MMC5 PCM DAC up to per-frame timestamp `ts`: it adds its
    /// level to the output while the data register is non-zero and bit 6 of
    /// the control register is clear.
    fn flush_pcm(&mut self, ts: u32) {
        let end = ((ts as u64) << 16) / SOUNDTSINC;
        let start = u64::from(self.mmc5.bc[2]);
        if end <= start {
            return;
        }
        self.mmc5.bc[2] = end as u32;
        let raw = self.mmc5.raw;
        if self.mmc5.rawcontrol & 0x40 == 0 && raw != 0 {
            self.add_run(start as u32, (end - start) as u32, i64::from(raw) << 1);
        }
    }

    /// An MMC5 sound register write (`reg` is `$5000-$5015` as `$00-$15`) at
    /// per-frame timestamp `ts`. The channels play up to the write first,
    /// except across the high period registers, which the reference flushes
    /// after.
    pub fn mmc5_write(&mut self, reg: u8, val: u8, ts: u32) {
        let ts = ts + self.offs;
        let p = usize::from(reg >> 2) & 1;
        match reg {
            0x10 | 0x11 => self.flush_pcm(ts),
            0x00 | 0x02 | 0x04 | 0x06 => self.flush_mmc5(p, ts),
            0x15 => {
                self.flush_mmc5(0, ts);
                self.flush_mmc5(1, ts);
            }
            _ => {}
        }
        let m = &mut self.mmc5;
        match reg {
            0x10 => m.rawcontrol = val,
            0x11 => m.raw = val,
            0x00 | 0x04 => m.env[p] = val,
            0x02 | 0x06 => m.wl[p] = m.wl[p] & 0x700 | u16::from(val),
            0x03 | 0x07 => {
                m.wl[p] = m.wl[p] & 0xff | (u16::from(val) & 7) << 8;
                m.running |= 1 << p;
            }
            0x15 => m.running &= val,
            _ => {}
        }
    }

    fn emit(&mut self, nslots: usize) {
        #[cfg(feature = "profile")]
        add(Counter::AudioSamples, nslots as u64);
        // Keep the vector local in the feedback loop, retaining its storage across frames.
        let mut samples = std::mem::take(&mut self.samples);
        samples.clear();
        samples.reserve(nslots);
        // One bit per output: start conservatively on every frame.
        let mut flat = 0u16;
        for i in 0..nslots {
            let level = if self.bandlimited {
                let window = &self.wave[4 * i..4 * i + 64];
                // Each step checks four new bins against their predecessor. After
                // 16 consecutive matches the entire window is constant, so the
                // normalized FIR reduces to its DC gain. Still advance both IIRs.
                let last = window[63];
                let same = (window[59] == last)
                    & (window[60] == last)
                    & (window[61] == last)
                    & (window[62] == last);
                flat = (flat << 1) | u16::from(same);
                if flat == u16::MAX {
                    4 * last
                } else {
                    decimate(window)
                }
            } else {
                std::mem::take(&mut self.wave[i])
            };
            let ino = level * VMUL;
            self.acc1 += round_shift::<16>((ino - self.acc1) * MUL1);
            self.acc2 += round_shift::<16>((ino - self.acc1 - self.acc2) * MUL2);
            let t = round_shift::<16>(self.acc1 - ino + self.acc2);
            let s = t.clamp(-32768, 32767) as i16;
            samples.push(StereoSample { left: s, right: s });
        }
        self.samples = samples;
    }
}

impl Apu {
    fn flush_tnd(&mut self, ts: u32) {
        let end = ((ts as u64) << 16) / SOUNDTSINC;
        let start = self.tnd_chbc as u64;
        if end <= start {
            return;
        }
        self.tnd_chbc = end as u32;
        let mut inie_t = NESINCSIZE;
        let mut inie_n = NESINCSIZE;
        let mut freq_t = self.tri_period as i64 + 1;
        if self.tnd_enabled & 4 == 0 || self.tri_len == 0 || self.tricount == 0 || freq_t <= 4 {
            inie_t = 0;
        }
        freq_t <<= 17;
        if self.tnd_enabled & 8 == 0 || self.noise_len == 0 {
            inie_n = 0;
        }
        let amp0 = self.noise_level();
        let mut noiseout = if (self.nreg >> 14) & 1 == 0 { amp0 } else { 0 };
        let nshift = if self.noise_short { 8 } else { 13 };
        if inie_n != 0 && amp0 == 0 {
            self.advance_silent_noise((end - start) as u32, nshift);
            inie_n = 0;
        }
        let mut totalout = wl2((self.tcout + noiseout as u8 + self.dmc) as usize);
        if inie_t == 0 && inie_n == 0 {
            self.add_run(start as u32, (end - start) as u32, totalout);
            return;
        }
        let mut v = start;
        while v < end {
            let mut n = end - v;
            if inie_t != 0 {
                let acc = self.triacc;
                let k = if acc <= 0 { 1 } else { (acc - 1) / inie_t + 1 };
                if (k as u64) < n {
                    n = k as u64;
                }
            }
            if inie_n != 0 {
                let acc = self.noiseacc;
                let k = if acc <= 0 { 1 } else { (acc - 1) / inie_n + 1 };
                if (k as u64) < n {
                    n = k as u64;
                }
            }
            self.add_run(v as u32, n as u32, totalout);
            v += n;
            self.triacc -= n as i64 * inie_t;
            self.noiseacc -= n as i64 * inie_n;
            while inie_t != 0 && self.triacc <= 0 {
                self.triacc += freq_t;
                self.tristep = (self.tristep + 1) & 31;
                let mut t = self.tristep & 15;
                if self.tristep & 16 == 0 {
                    t ^= 15;
                }
                self.tcout = t * 3;
                totalout = wl2((self.tcout + noiseout as u8 + self.dmc) as usize);
            }
            while inie_n != 0 && self.noiseacc <= 0 {
                self.noiseacc += (NOISE_TABLE[self.noise_period as usize] as i64) << 17;
                let feedback = ((self.nreg >> nshift) ^ (self.nreg >> 14)) & 1;
                self.nreg = ((self.nreg << 1) + feedback) & 0x7fff;
                noiseout = if (self.nreg >> 14) & 1 == 0 { amp0 } else { 0 };
                totalout = wl2((self.tcout + noiseout as u8 + self.dmc) as usize);
            }
        }
    }

    // A zero envelope silences the mixer but not the timer or shift register.
    fn advance_silent_noise(&mut self, ticks: u32, nshift: u32) {
        self.noiseacc -= i64::from(ticks) * NESINCSIZE;
        if self.noiseacc <= 0 {
            let period = i64::from(NOISE_TABLE[self.noise_period as usize]) << 17;
            let mut steps = 1 - self.noiseacc / period;
            self.noiseacc += steps * period;
            // Both taps are at least eight bits from the input. None of
            // the next eight feedback bits depend on one another.
            while steps > 0 {
                let count = steps.min(8);
                let feedback = ((self.nreg << (14 - nshift)) ^ self.nreg) & 0x7fff;
                self.nreg = ((self.nreg << count) & 0x7fff) | (feedback >> (15 - count));
                steps -= count;
            }
        }
    }

    /// Control register of envelope channel `x` (0: SQ1, 1: SQ2, 2: noise):
    /// `$4000`, `$4004` and `$400C`; the noise register does not follow the
    /// square channels' four-register stride.
    fn env_reg(&self, x: usize) -> u8 {
        self.psg[if x == 2 { 0xc } else { x << 2 }]
    }

    /// Envelope output of channel `x` (0: SQ1, 1: SQ2, 2: noise), read at flush
    /// time from the current mode: constant volume, else the decayed volume.
    fn env_level(&self, x: usize) -> u8 {
        let control = self.env_reg(x);
        if control & 0x10 != 0 {
            control & 15
        } else {
            self.env_decvol[x]
        }
    }

    /// Noise channel output before the tap bit: twice the envelope level
    /// while the length counter is nonzero, else 0.
    fn noise_level(&self) -> i64 {
        if self.noise_len != 0 {
            self.env_level(2) as i64 * 2
        } else {
            0
        }
    }
}

impl Apu {
    /// Apply an APU register write at per-frame CPU timestamp `ts`.
    pub fn write(&mut self, reg: u16, val: u8, ts: u32) {
        // $4015 and $4017 apply the cycles pending since the last sound hook
        // before touching any state. A sample fetch that came due during this
        // instruction still waits for the next one, so $4015 can cancel it.
        if matches!(reg, 0x4015 | 0x4017) {
            let c = std::mem::take(&mut self.acc);
            self.clock_sequencer(c, ts);
            self.clock_dmc(c, ts);
            self.schedule();
        }
        let per_ts = ts;
        let ts = ts + self.offs;
        match reg {
            0x4000..=0x4007 => self.flush_squares(ts),
            0x4008 | 0x400a | 0x400b | 0x400c | 0x400e | 0x400f => self.flush_tnd(ts),
            0x4010..=0x4013 => self.flush_tnd(ts),
            _ => {}
        }
        match reg {
            0x4015 => {
                self.flush_squares(ts);
                self.flush_tnd(ts);
                self.sq_enabled = val & 3;
                self.tnd_enabled = val & 0x1f;
                for x in 0..2 {
                    if val >> x & 1 == 0 {
                        self.length[x] = 0;
                    }
                }
                if val & 4 == 0 {
                    self.tri_len = 0;
                }
                if val & 8 == 0 {
                    self.noise_len = 0;
                }
                if val & 0x10 != 0 {
                    if self.dmc_size == 0 {
                        self.dmc_prep();
                    }
                } else {
                    self.dmc_size = 0;
                }
                self.dmc_irq = false;
                self.schedule();
            }
            0x4010 => {
                self.dmc_format = val;
                self.dmc_period = DMC_TABLE[(val & 15) as usize] as i64;
                // Clearing the flag drops a pending sample-end IRQ; setting it
                // again keeps the IRQ asserted until $4015 acknowledges.
                if val & 0x80 == 0 {
                    self.dmc_irq = false;
                }
            }
            0x4011 => self.dmc = val & 0x7f,
            0x4012 => self.dmc_addr_latch = val,
            0x4013 => self.dmc_size_latch = val,
            0x4001 | 0x4005 => {
                let x = ((reg - 0x4001) / 4) as usize;
                self.sweep_reg[x] = val;
                self.sweep_reload[x] = true;
                self.sweep_on[x] = val & 0x80 != 0;
            }
            0x4000 | 0x4004 => {
                let x = if reg == 0x4000 { 0 } else { 1 };
                self.duty_mode[x] = val >> 6;
                self.psg[reg as usize & 0xf] = val;
            }
            0x4002 | 0x4006 => {
                let x = if reg == 0x4002 { 0 } else { 1 };
                self.freq[x] = (self.freq[x] & 0xff00) | val as u16;
            }
            0x4003 | 0x4007 => {
                let x = if reg == 0x4003 { 0 } else { 1 };
                if self.sq_enabled >> x & 1 != 0 {
                    self.length[x] = LENGTH_TABLE[((val >> 3) & 0x1f) as usize];
                }
                self.freq[x] = (self.freq[x] & 0xff) | (((val & 7) as u16) << 8);
                self.duty[x] = 7;
                self.env_reload[x] = true;
            }
            0x4008 => {}
            0x400a => self.tri_period = (self.tri_period & 0x700) | val as u16,
            0x400b => {
                if self.tnd_enabled & 4 != 0 {
                    self.tri_len = LENGTH_TABLE[((val >> 3) & 0x1f) as usize];
                }
                self.tri_period = (self.tri_period & 0xff) | (((val & 7) as u16) << 8);
                self.tri_mode = true;
            }
            0x400c => {
                self.psg[0xc] = val;
            }
            0x400e => {
                self.noise_period = val & 15;
                self.noise_short = val & 0x80 != 0;
            }
            0x400f => {
                if self.tnd_enabled & 8 != 0 {
                    self.noise_len = LENGTH_TABLE[((val >> 3) & 0x1f) as usize];
                }
                self.env_reload[2] = true;
            }
            0x4017 => {
                self.fcnt = 0;
                if val & 0x80 != 0 {
                    self.step(per_ts);
                }
                self.fhcnt = FHINC;
                if val & 0x40 != 0 {
                    self.frame_irq = false;
                }
                self.irq_frame_mode = (val & 0xc0) >> 6;
                self.schedule();
            }
            _ => {}
        }
        if reg <= 0x400f {
            self.psg[reg as usize & 0xf] = val;
        }
    }

    /// Apply the CPU cycles accumulated since the last sound hook at per-frame
    /// timestamp `ts`, as the reference does at the end of each frame. Returns
    /// any DMC DMA stall cycles.
    pub(crate) fn sync(&mut self, ts: u32, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        let c = std::mem::take(&mut self.acc);
        self.hook(c, ts, prg)
    }

    fn dmc_prep(&mut self) {
        self.dmc_addr = 0x4000 + ((self.dmc_addr_latch as u16) << 6);
        self.dmc_size = ((self.dmc_size_latch as u16) << 4) + 1;
    }

    /// Read the $4015 status byte; clears the frame IRQ flag.
    pub fn status(&mut self) -> u8 {
        let mut s = 0u8;
        if self.length[0] != 0 {
            s |= 1;
        }
        if self.length[1] != 0 {
            s |= 2;
        }
        if self.tri_len != 0 {
            s |= 4;
        }
        if self.noise_len != 0 {
            s |= 8;
        }
        if self.dmc_size != 0 {
            s |= 0x10;
        }
        if self.frame_irq {
            s |= 0x40;
        }
        if self.dmc_irq {
            s |= 0x80;
        }
        self.frame_irq = false;
        s
    }

    /// Whether the APU is asserting the IRQ line.
    pub fn irq(&self) -> bool {
        self.frame_irq || self.dmc_irq
    }
}

impl Apu {
    fn schedule(&mut self) {
        let mut nxt = if self.fhcnt > 0 {
            ((self.fhcnt + 47) / 48) as u32
        } else {
            0
        };
        if self.dmc_size != 0 && !self.dmc_have_dma {
            nxt = 0;
        } else if self.dmc_acc < nxt as i64 {
            nxt = if self.dmc_acc > 0 {
                self.dmc_acc as u32
            } else {
                0
            };
        }
        self.next_hook = nxt;
    }

    /// One frame-counter step (envelope / length / sweep / linear counter).
    fn step(&mut self, ts: u32) {
        #[cfg(feature = "profile")]
        add(Counter::SequencerSteps, 1);
        // With the frame IRQ inhibited, the reference waits an extra period
        // after the fourth step, as its 4-step sequence does after $4017.
        if self.fcnt == 3 && self.irq_frame_mode & 2 != 0 {
            self.fhcnt += FHINC;
        }
        self.flush_squares(ts + self.offs);
        self.flush_tnd(ts + self.offs);
        let v = self.fcnt;
        if v & 1 == 0 {
            self.half_frame();
        }
        if self.tri_mode {
            self.tricount = self.psg[8] & 0x7f;
        } else if self.tricount != 0 {
            self.tricount -= 1;
        }
        if self.psg[8] & 0x80 == 0 {
            self.tri_mode = false;
        }
        self.envelopes();
        self.fcnt = (self.fcnt + 1) & 3;
        if self.fcnt == 0 && self.irq_frame_mode & 3 == 0 {
            self.frame_irq = true;
        }
    }

    fn half_frame(&mut self) {
        if self.psg[8] & 0x80 == 0 && self.tri_len > 0 {
            self.tri_len -= 1;
        }
        if self.psg[0xc] & 0x20 == 0 && self.noise_len > 0 {
            self.noise_len -= 1;
        }
        for x in 0..2 {
            if self.psg[x << 2] & 0x20 == 0 && self.length[x] > 0 {
                self.length[x] -= 1;
            }
            self.sweep(x);
        }
    }

    fn sweep(&mut self, x: usize) {
        if self.sweep_count[x] > 0 {
            self.sweep_count[x] -= 1;
        }
        if self.sweep_count[x] <= 0 {
            let sr = self.psg[(x << 2) + 1];
            let shift = sr & 7;
            let cf = self.freq[x];
            if self.sweep_on[x] && shift != 0 && cf >= 8 {
                let m = cf >> shift;
                if sr & 8 != 0 {
                    self.freq[x] = cf.wrapping_sub(m + (x as u16 ^ 1));
                } else if m + cf < 0x800 {
                    self.freq[x] = cf + m;
                }
            }
            self.sweep_count[x] = (((sr >> 4) & 7) + 1) as i32;
        }
        if self.sweep_reload[x] {
            self.sweep_count[x] = (((self.psg[(x << 2) + 1] >> 4) & 7) + 1) as i32;
            self.sweep_reload[x] = false;
        }
    }

    fn envelopes(&mut self) {
        for p in 0..3 {
            if self.env_reload[p] {
                self.env_decvol[p] = 15;
                self.env_count[p] = (self.env_reg(p) & 15) + 1;
                self.env_reload[p] = false;
                continue;
            }
            if self.env_count[p] > 0 {
                self.env_count[p] -= 1;
            }
            if self.env_count[p] == 0 {
                self.env_count[p] = (self.env_reg(p) & 15) + 1;
                if self.env_decvol[p] != 0 || self.env_reg(p) & 0x20 != 0 {
                    self.env_decvol[p] = self.env_decvol[p].wrapping_sub(1) & 15;
                }
            }
        }
    }

    fn dmc_dma(&mut self, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        if self.dmc_size != 0 && !self.dmc_have_dma {
            #[cfg(feature = "profile")]
            add(Counter::DmcBytes, 1);
            let a = 0x8000 + self.dmc_addr;
            prg(a);
            prg(a);
            prg(a);
            self.dmc_buf = prg(a);
            self.dmc_have_dma = true;
            self.dmc_addr = (self.dmc_addr + 1) & 0x7fff;
            self.dmc_size -= 1;
            if self.dmc_size == 0 {
                if self.dmc_format & 0x40 != 0 {
                    self.dmc_prep();
                } else if self.dmc_format & 0x80 != 0 {
                    self.dmc_irq = true;
                }
            }
            return 4;
        }
        0
    }

    /// Cycles from the last instruction hook to the next sound event.
    pub(crate) fn until_hook(&self) -> u32 {
        self.next_hook.saturating_sub(self.acc)
    }

    /// Sound hook at a CPU instruction boundary. `ts` is the per-frame CPU
    /// timestamp; `prg` reads cartridge PRG for DMC DMA. Returns DMA cycles.
    pub fn sound_tick(&mut self, cycles: u32, ts: u32, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        if self.accumulate(cycles) {
            self.sync(ts, prg)
        } else {
            0
        }
    }

    #[inline]
    pub(crate) fn accumulate(&mut self, cycles: u32) -> bool {
        self.acc += cycles;
        self.acc >= self.next_hook
    }

    /// Applies `c` pending CPU cycles at per-frame timestamp `ts` to the frame
    /// sequencer and DMC timers, flushing output up to each event. Returns the
    /// DMC DMA cycles the CPU owes.
    fn hook(&mut self, c: u32, ts: u32, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        #[cfg(feature = "profile")]
        add(Counter::AudioHooks, 1);
        self.clock_sequencer(c, ts);
        let dma = self.dmc_dma(prg);
        self.clock_dmc(c, ts + dma);
        self.schedule();
        dma
    }

    fn clock_sequencer(&mut self, c: u32, ts: u32) {
        self.fhcnt -= c as i64 * 48;
        if self.fhcnt <= 0 {
            self.step(ts);
            self.fhcnt += FHINC;
        }
    }

    /// Run the DMC output unit for `c` cycles ending at timestamp `ts`.
    fn clock_dmc(&mut self, c: u32, ts: u32) {
        self.dmc_acc -= c as i64;
        while self.dmc_acc <= 0 {
            if self.dmc_have_sample {
                let saved = self.offs;
                let flush_ts = ts as i64 + self.dmc_acc + saved as i64;
                if flush_ts >= 0 {
                    self.flush_tnd(flush_ts as u32);
                }
                let t = (((self.dmc_shift & 1) as i8) << 2) - 2;
                let bah = self.dmc;
                self.dmc = self.dmc.wrapping_add(t as u8);
                if self.dmc & 0x80 != 0 {
                    self.dmc = bah;
                }
            }
            self.dmc_acc += self.dmc_period;
            self.dmc_bits = (self.dmc_bits + 1) & 7;
            self.dmc_shift >>= 1;
            if self.dmc_bits == 0 {
                if !self.dmc_have_dma {
                    self.dmc_have_sample = false;
                } else {
                    self.dmc_have_sample = true;
                    self.dmc_shift = self.dmc_buf;
                    self.dmc_have_dma = false;
                }
            }
        }
    }
}

impl Apu {
    // Only a fractional output slot survives a frame. Bound the saved
    // amplitudes before the filter multiplies them, and the timer phases
    // before entering any reload loop.
    pub(crate) fn validate_snapshot(&self, mapper: u16) -> crate::snapshot::Result<()> {
        use crate::snapshot::SnapshotError;
        // The base APU and tone/wavetable expansions together produce
        // less than 4096 per tick, summed over 16 ticks per slot.
        // VRC7 adds a biased sample (at most 2 * (32768 + 6*2047))
        // on top of the APU. Bound carried FIR history accordingly.
        let max_slot = 4096 * 16
            + if mapper == 85 {
                2 * (32768 + 6 * 2047)
            } else {
                0
            };
        let max_filter = (max_slot * VMUL) as u64;
        let rem = self.sq_chbc;
        let limit = if self.bandlimited {
            max_slot / 4
        } else {
            max_slot
        };
        if rem >= 16
            || self.tnd_chbc != rem
            || self.mmc5.bc != [rem; 3]
            || self.offs != ((SOUNDTSINC * u64::from(rem)) >> 16) as u32
            || self.wave.iter().any(|&w| !(0..limit).contains(&w))
            || self.acc1.unsigned_abs() > max_filter
            || self.acc2.unsigned_abs() > max_filter
        {
            return Err(SnapshotError::Value("mixer"));
        }
        if !DMC_TABLE.iter().any(|&n| i64::from(n) == self.dmc_period)
            || !(1..=i64::from(DMC_TABLE[0])).contains(&self.dmc_acc)
            || self.dmc_bits >= 8
            || self.dmc > 127
            || self.dmc_addr > 0x7fff
            || self.dmc_size > 4081
        {
            return Err(SnapshotError::Value("DMC"));
        }
        if self.acc != 0
            || !(1..=2 * FHINC).contains(&self.fhcnt)
            || self.fcnt > 3
            || self.irq_frame_mode > 3
            || self.next_hook > DMC_TABLE[0]
            || self.env_decvol.iter().any(|&v| v > 15)
            || self.env_count.iter().any(|&v| v > 16)
            || self.sweep_count.iter().any(|v| !(0..=8).contains(v))
        {
            return Err(SnapshotError::Value("APU sequencer"));
        }
        if self.duty.iter().any(|&v| v > 7)
            || self.duty_mode.iter().any(|&v| v > 3)
            || self.freq.iter().chain(&self.mmc5.wl).any(|&v| v > 0x7ff)
            || self
                .sqacc
                .iter()
                .chain(&self.mmc5.vcount)
                .any(|v| !(0..=2048 << 18).contains(v))
            || self.mmc5.dcount.iter().any(|v| !(0..=7).contains(v))
        {
            return Err(SnapshotError::Value("pulse"));
        }
        if self.tristep > 31
            || self.tcout > 45
            || self.tri_period > 0x7ff
            || self.noise_period as usize >= NOISE_TABLE.len()
            || self.nreg > 0x7fff
            || !(0..=2048 << 17).contains(&self.triacc)
            || !(0..=i64::from(NOISE_TABLE[15]) << 17).contains(&self.noiseacc)
        {
            return Err(SnapshotError::Value("triangle/noise"));
        }
        Ok(())
    }

    /// Finish a frame of `fc` CPU cycles, producing its 48 kHz samples. The
    /// cycles still pending at the last instruction boundary are applied
    /// first, as the reference does before flushing. Returns any DMC DMA
    /// cycles that stalled the CPU at the frame boundary.
    pub fn frame_end(&mut self, fc: u32, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        let dma = self.settle(fc, prg);
        self.mix(fc + dma);
        dma
    }

    pub(crate) fn cartridge_frame_end(
        &mut self,
        fc: u32,
        cart: &mut crate::board::Cartridge,
        open_bus: &mut u8,
    ) -> u32 {
        let dma = self.settle(fc, &mut |a| cart.dmc_read(a, open_bus));
        cart.flush_audio(self, fc + dma, None);
        self.mix(fc + dma);
        dma
    }

    pub(crate) fn expansion_end(&self, ts: u32) -> u32 {
        ((u64::from(ts + self.offs) << 16) / SOUNDTSINC) as u32
    }

    pub(crate) fn expansion_add(&mut self, tick: u32, level: i64) {
        let index = if self.bandlimited {
            HISTORY + (tick >> 2) as usize
        } else {
            (tick >> 4) as usize
        };
        if let Some(w) = self.wave.get_mut(index) {
            *w += level;
        }
    }

    fn settle(&mut self, fc: u32, prg: &mut impl FnMut(u16) -> u8) -> u32 {
        let pending = std::mem::take(&mut self.acc);
        if pending != 0 {
            self.hook(pending, fc, prg)
        } else {
            0
        }
    }

    fn mix(&mut self, fc: u32) {
        let ts = fc + self.offs;
        self.flush_squares(ts);
        self.flush_tnd(ts);
        self.flush_mmc5(0, ts);
        self.flush_mmc5(1, ts);
        self.flush_pcm(ts);
        let end = ((ts as u64) << 16) / SOUNDTSINC;
        let nslots = (end >> 4) as usize;
        self.emit(nslots);
        let rem = (end & 15) as u32;
        if self.bandlimited {
            // Carry the FIR window and up to four bins of a partial output.
            let used = 4 * nslots;
            let keep = HISTORY + rem.div_ceil(4) as usize;
            self.wave.copy_within(used..used + keep, 0);
            self.wave[keep..used + keep].fill(0);
        } else {
            if rem != 0 {
                self.wave[0] = self.wave[nslots];
            }
            self.wave[nslots] = 0;
        }
        self.sq_chbc = rem;
        self.tnd_chbc = rem;
        self.mmc5.bc = [rem; 3];
        self.offs = ((SOUNDTSINC * rem as u64) >> 16) as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_prg(_: u16) -> u8 {
        0
    }

    fn write(apu: &mut Apu, reg: u16, val: u8) {
        apu.write(reg, val, 0);
    }

    /// Run one frame of `fc` cycles in one-cycle instructions, giving `during`
    /// the APU and per-frame timestamp at every instruction boundary. Returns
    /// the frame's left-channel samples.
    fn clock_frame(apu: &mut Apu, fc: u32, mut during: impl FnMut(&mut Apu, u32)) -> Vec<i16> {
        for ts in 1..=fc {
            apu.sound_tick(1, ts, &mut no_prg);
            during(apu, ts);
        }
        apu.frame_end(fc, &mut no_prg);
        apu.samples.iter().map(|s| s.left).collect()
    }

    #[test]
    fn decimation_matches_full_width_convolution() {
        // Include a prefilled snapshot bin plus a full frame's contribution
        // to that bin. Large positive lobes can overflow an i32 sum.
        let peak = 2 * (4 * 4096 - 1);
        let taps: Vec<_> = FIR.iter().chain(FIR.iter().rev()).copied().collect();
        let check = |window: &[i64]| {
            let sum: i64 = window.iter().zip(&taps).map(|(x, c)| x * c).sum();
            assert_eq!(decimate(window), round_shift::<15>(sum));
        };
        for i in 0..64 {
            let mut impulse = [0; 64];
            impulse[i] = peak;
            check(&impulse);
        }
        for positive in [false, true] {
            let window: Vec<_> = taps
                .iter()
                .map(|&c| if (c > 0) == positive { peak } else { 0 })
                .collect();
            check(&window);
        }
    }

    #[test]
    fn flat_windows_keep_full_fir_feedback_and_expansion_audio() {
        for bin in 0..4 {
            let mut apu = Apu::power();
            apu.bandlimited = true;
            apu.acc1 = 123_456_789;
            apu.acc2 = -7_654_321;
            // Long DC plateaus interrupted by an aligned step, a one-bin
            // disturbance in each possible position, and MMC5 pulse + PCM.
            apu.add_run(0, 64 * 16, 1200);
            apu.wave[HISTORY + 32 * 4 + bin] += 4096;
            apu.mmc5_write(0x11, 0x80, 4000);
            apu.mmc5_write(0x00, 0x8f, 6000);
            apu.mmc5_write(0x02, 7, 6000);
            apu.mmc5_write(0x03, 0, 6000);
            apu.flush_mmc5(0, 9000);
            apu.flush_pcm(9000);

            // Feed the unconditionally convolved levels to the same recursive
            // filter via its direct input path, including the trailing silence.
            let mut full = apu.clone();
            full.bandlimited = false;
            for i in 0..300 {
                full.wave[i] = decimate(&apu.wave[4 * i..4 * i + 64]);
            }
            full.emit(300);
            apu.emit(300);
            assert_eq!(apu.samples, full.samples);
            assert_eq!((apu.acc1, apu.acc2), (full.acc1, full.acc2));
        }
    }

    #[test]
    fn bandlimited_mixer_rejects_foldback_without_muting_treble() {
        use std::f64::consts::TAU;
        // Drive the same 16 ticks/output as the pulse and TND paths. At 48 kHz
        // both 12 kHz and the reflected 36 kHz land in the same bin.
        let amplitude = |hz: f64, filtered: bool| {
            let mut apu = Apu::power();
            apu.bandlimited = filtered;
            for tick in 0..800 * 16 {
                let phase = TAU * hz * f64::from(tick) / 768_000.0;
                apu.add_run(tick, 1, (240.0 + 200.0 * phase.sin()).round() as i64);
            }
            apu.emit(800);
            let mut bin = [0.0; 2];
            for (i, s) in apu.samples[320..].iter().enumerate() {
                let (sin, cos) = (TAU * hz * i as f64 / 48_000.0).sin_cos();
                bin[0] += f64::from(s.left) * sin;
                bin[1] += f64::from(s.left) * cos;
            }
            bin[0].hypot(bin[1]) / 240.0
        };
        for hz in [1000., 12000., 16000., 28000., 32000., 36000., 40000.] {
            let old = amplitude(hz, false);
            let new = amplitude(hz, true);
            eprintln!("{hz} Hz peak: {old:.2} -> {new:.2}");
            assert!(old > 1000.);
            if hz <= 16000. {
                assert!((8000.0..8800.0).contains(&new));
            } else {
                // Require at least 36 dB rejection including integer input
                // quantization and leakage from the DC settling transient.
                assert!(new * 64.0 < old);
            }
        }
    }

    #[test]
    fn filter_rounds_each_stage_and_clips_only_the_output() {
        // Signed half steps in both recursive updates, then in the PCM
        // conversion. Large excursions must leave the feedback wide.
        for (a, b, slot, next_a, next_b, pcm) in [
            (256, 768, 0, 256, 768, 0),
            (-256, -769, 0, -255, -768, 0),
            (0, 32784, 0, 0, 32768, 1),
            (0, -32784, 0, 0, -32768, 0),
            (0, 0, 65535, 22_523_048, 5_619_764, i16::MIN),
            (65536 * VMUL, 0, 0, 11_509_453_312, -5_619_850, i16::MAX),
        ] {
            let mut apu = Apu::power();
            apu.acc1 = a;
            apu.acc2 = b;
            apu.wave[0] = slot;
            apu.emit(1);
            assert_eq!((apu.acc1, apu.acc2), (next_a, next_b));
            assert_eq!(apu.wave[0], 0);
            let sample = &apu.samples[0];
            assert_eq!((sample.left, sample.right), (pcm, pcm));
        }
    }

    #[test]
    fn shorter_and_empty_frames_reuse_output_without_stale_samples() {
        let mut apu = Apu::power();
        apu.emit(800);
        let buffer = apu.samples.as_ptr();
        for count in [799, 0, 800] {
            apu.emit(count);
            assert_eq!(apu.samples.len(), count);
            assert_eq!(apu.samples.as_ptr(), buffer);
        }
    }

    fn first_sound(samples: &[i16]) -> Option<usize> {
        samples.iter().position(|&s| s != 0)
    }

    #[test]
    fn silent_noise_matches_individual_timer_ticks_at_every_period() {
        for short in [false, true] {
            for (index, &cycles) in NOISE_TABLE.iter().enumerate() {
                let mut apu = Apu::power();
                apu.noise_short = short;
                apu.noise_period = index as u8;
                apu.tnd_enabled = 8;
                apu.noise_len = 1;
                apu.psg[12] = 0x10;
                apu.noiseacc = NESINCSIZE;
                let mut reg = apu.nreg;
                let mut timer = apu.noiseacc;
                let mut clock = 0;
                for ts in [3, 4, 16, 37, 234, 581, 1000, 29_780] {
                    apu.flush_tnd(ts);
                    while clock < (u64::from(ts) << 16) / SOUNDTSINC {
                        clock += 1;
                        timer -= NESINCSIZE;
                        while timer <= 0 {
                            timer += i64::from(cycles) << 17;
                            let tap = if short { 8 } else { 13 };
                            let bit = (reg >> 14 ^ reg >> tap) & 1;
                            reg = (reg << 1 | bit) & 0x7fff;
                        }
                    }
                    assert_eq!(
                        (apu.noiseacc, apu.nreg),
                        (timer, reg),
                        "{short} {cycles} {ts}"
                    );
                }
            }
        }
    }

    #[test]
    fn noise_envelope_reads_its_own_control_register() {
        // $4008 belongs to the triangle; it must not reach the noise envelope.
        let run = |linear: u8| {
            let mut apu = Apu::power();
            write(&mut apu, 0x4008, linear);
            write(&mut apu, 0x400c, 0x1c); // constant volume 12
            write(&mut apu, 0x400e, 0x03);
            write(&mut apu, 0x4015, 0x08); // noise only, before its length load
            write(&mut apu, 0x400f, 0x38);
            clock_frame(&mut apu, 29_780, |_, _| {})
        };
        let a = run(0x1f);
        let b = run(0x00);
        assert!(first_sound(&a).is_some(), "the noise channel must sound");
        assert_eq!(a, b);
    }

    #[test]
    fn decaying_square_waits_for_the_envelope_reload() {
        // Volume 2 at speed 2 in decay mode starts from the decayed volume
        // (0 at power-on), so the pulse is silent until the first sequencer step.
        let mut apu = Apu::power();
        write(&mut apu, 0x4015, 0x01);
        write(&mut apu, 0x4000, 0x82);
        write(&mut apu, 0x4002, 0xfd);
        write(&mut apu, 0x4003, 0x08);
        let s = clock_frame(&mut apu, 29_780, |_, _| {});
        // Hooks run at the DMC timer's 428-cycle boundaries: the reload at the
        // first hook past 7457.5 cycles (7705) is output by the next (8133),
        // i.e. sample 8133 / 37.29 = 218.
        assert_eq!(first_sound(&s), Some(218));

        // Constant volume 2 sounds from the length load onwards.
        let mut apu = Apu::power();
        write(&mut apu, 0x4015, 0x01);
        write(&mut apu, 0x4000, 0x92);
        write(&mut apu, 0x4002, 0xfd);
        write(&mut apu, 0x4003, 0x08);
        let s = clock_frame(&mut apu, 29_780, |_, _| {});
        assert_eq!(first_sound(&s), Some(0));
    }

    #[test]
    fn frame_counter_write_restarts_its_period_at_the_write() {
        // $4017 applies the cycles pending since the last hook before resetting
        // the period, so the next step is one full period after the write and
        // the noise envelope it reloads first sounds in that very sample.
        let mut apu = Apu::power();
        write(&mut apu, 0x400c, 0x0c); // decaying volume: silent until reloaded
        write(&mut apu, 0x400e, 0x03);
        write(&mut apu, 0x4015, 0x08);
        write(&mut apu, 0x400f, 0x38);
        let s = clock_frame(&mut apu, 29_780, |apu, ts| {
            if ts == 300 {
                apu.write(0x4017, 0x00, ts);
            }
        });
        // The step lands at 300 + 7458 = 7758 cycles: sample 7758 / 37.29 = 208.
        // Leaking the 299 pending cycles would step at 7705 instead (sample 206).
        assert_eq!(first_sound(&s), Some(208));
    }

    #[test]
    fn irq_inhibit_delays_the_step_after_the_fourth() {
        // Length 6 halves in six even steps. After the $4017 reload the steps
        // fall at 0, 7458, 14915, 22373, then (inhibited) 37288, so the sixth
        // even step is at 89491 cycles: inside the fourth 29780-cycle frame.
        // Without the delay it would land at 74575, in the third.
        let mut apu = Apu::power();
        write(&mut apu, 0x4015, 0x01);
        write(&mut apu, 0x4003, 0x38);
        write(&mut apu, 0x4017, 0xff);
        for _ in 0..3 {
            clock_frame(&mut apu, 29_780, |_, _| {});
            assert_ne!(apu.status() & 0x01, 0, "length still counting");
        }
        clock_frame(&mut apu, 29_780, |_, _| {});
        assert_eq!(apu.status() & 0x01, 0, "length expired");
    }

    #[test]
    fn frame_end_counts_the_cycles_since_the_last_hook() {
        // A frame ends at the last instruction boundary. The cycles counted
        // since the last hook are applied before the sample count is derived,
        // as the reference does when flushing: ending at 29793 gives 799
        // samples, while leaving the 260 cycles since the last hook (at 29533)
        // for the next frame would give 792.
        let mut apu = Apu::power();
        for ts in 1..=29_793 {
            apu.sound_tick(1, ts, &mut no_prg);
        }
        assert_eq!(
            apu.acc,
            29_793 - 29_533,
            "the cycles since the last hook are pending"
        );
        apu.frame_end(29_793, &mut no_prg);
        assert_eq!(apu.samples.len(), 799);
    }

    #[test]
    fn frame_end_applies_cycles_pending_since_the_last_hook() {
        // One-cycle instructions leave the cycles since the last hook (29533)
        // pending at the frame end. They must count toward the sequencer: its
        // fourth step, the frame IRQ, falls at 29830: cycle 37 of frame two.
        let mut apu = Apu::power();
        write(&mut apu, 0x4017, 0x00); // 4-step sequence with the IRQ enabled
        for ts in 1..=29_793 {
            apu.sound_tick(1, ts, &mut no_prg);
        }
        assert!(!apu.irq());
        apu.frame_end(29_793, &mut no_prg);
        for ts in 1..37 {
            apu.sound_tick(1, ts, &mut no_prg);
        }
        assert!(!apu.irq());
        apu.sound_tick(1, 37, &mut no_prg);
        assert!(apu.irq());
    }

    #[test]
    fn dmc_irq_fires_when_the_sample_ends_unless_looping() {
        let run = |format: u8| {
            let mut apu = Apu::power();
            write(&mut apu, 0x4010, format); // slowest rate (428 cycles), flags as given
            write(&mut apu, 0x4012, 0x00);
            write(&mut apu, 0x4013, 0x01); // 17 bytes
            write(&mut apu, 0x4015, 0x10);
            let mut fired_at = None;
            for ts in 1..=60_000 {
                apu.sound_tick(1, ts, &mut no_prg);
                if fired_at.is_none() && apu.irq() {
                    fired_at = Some(ts);
                }
            }
            (fired_at, apu.status() & 0x80 != 0)
        };
        // The first fetch shares cycle 1 with the output unit's first tick, so
        // the second fetch follows seven periods later and each further byte
        // lasts eight: the seventeenth fetch ends the sample at cycle
        // 1 + 7 × 428 + 1 + 15 × 8 × 428 and raises the IRQ.
        let (at, flag) = run(0x80);
        assert_eq!((at, flag), (Some(2 + 7 * 428 + 15 * 8 * 428), true));
        assert_eq!(run(0x00), (None, false), "IRQ disabled");
        assert_eq!(run(0xc0), (None, false), "looping");
    }

    #[test]
    fn dmc_writes_leave_a_fetch_due_in_the_same_instruction_to_the_next() {
        // Restarting right after the buffer empties must find it still empty:
        // the restarted sample then fetches at once, not a whole byte later.
        let run = |restart_at: u32| {
            let mut fetches = Vec::new();
            let mut apu = Apu::power();
            write(&mut apu, 0x4010, 0x0f);
            write(&mut apu, 0x4013, 0x01);
            write(&mut apu, 0x4015, 0x10);
            for ts in 1..=2000 {
                if apu.sound_tick(1, ts, &mut no_prg) != 0 {
                    fetches.push(ts);
                }
                if ts == restart_at {
                    apu.write(0x4015, 0x00, ts);
                    apu.write(0x4015, 0x10, ts);
                }
            }
            fetches
        };
        let due = run(0)[1];
        assert_eq!(run(due - 1)[1], due);
        // Stopping there instead leaves nothing to fetch.
        let mut apu = Apu::power();
        write(&mut apu, 0x4010, 0x0f);
        write(&mut apu, 0x4013, 0x01);
        write(&mut apu, 0x4015, 0x10);
        for ts in 1..due {
            apu.sound_tick(1, ts, &mut no_prg);
        }
        apu.write(0x4015, 0x00, due - 1);
        assert_eq!(apu.sound_tick(1, due, &mut no_prg), 0);
    }

    #[test]
    fn dmc_irq_is_acknowledged_by_status_and_cleared_by_disabling() {
        let play = || {
            let mut apu = Apu::power();
            write(&mut apu, 0x4010, 0x80);
            write(&mut apu, 0x4012, 0x00);
            write(&mut apu, 0x4013, 0x01);
            write(&mut apu, 0x4015, 0x10);
            for ts in 1..=2 + 7 * 428 + 15 * 8 * 428 {
                apu.sound_tick(1, ts, &mut no_prg);
            }
            apu
        };
        let mut apu = play();
        assert!(apu.irq());
        write(&mut apu, 0x4010, 0x80);
        assert!(apu.irq(), "re-enabling keeps the pending IRQ");
        write(&mut apu, 0x4010, 0x00);
        assert!(!apu.irq(), "disabling drops it");
        let mut apu = play();
        assert_ne!(apu.status() & 0x80, 0, "reading $4015 reports it");
        assert!(apu.irq(), "reading $4015 does not acknowledge it");
        let mut apu = play();
        write(&mut apu, 0x4015, 0x00);
        assert!(!apu.irq(), "writing $4015 acknowledges");
    }

    #[test]
    fn frame_counter_write_steps_at_the_write_time() {
        // $4017 with bit 7 set performs a step, which flushes the channels up to
        // the write itself: the frame's 32-cycle slot offset applies once. The
        // triangle's length expires on that step, so it holds its level at the
        // write just as it does when $4015 disables it at the same cycle.
        // Flushing past the write would run it 32 cycles further first.
        let run = |reg: u16, val: u8| {
            let mut apu = Apu::power();
            write(&mut apu, 0x4008, 0xff); // loads the sequence counter at each step
            write(&mut apu, 0x400a, 0x08); // steps every 9 cycles
            write(&mut apu, 0x4015, 0x04);
            clock_frame(&mut apu, 29_780, |_, _| {});
            clock_frame(&mut apu, 29_780, |apu, ts| match ts {
                1 => {
                    write(apu, 0x4008, 0x1f); // let the length counter run
                    write(apu, 0x400b, 0x18); // length 2
                }
                // The even step at 14965 leaves length 1; this step expires it.
                15_000 => {
                    apu.write(reg, val, ts);
                }
                _ => {}
            })
        };
        let a = run(0x4017, 0x80);
        let b = run(0x4015, 0x00);
        assert!(a[..403].iter().any(|&s| s != 0), "the triangle sounds");
        assert!(a[..403] == b[..403], "shared history before the write");
        assert_eq!(a, b);
    }

    /// Output slot of the per-frame buffer covering CPU cycle `ts`.
    fn slot(ts: u32) -> usize {
        (((u64::from(ts) << 16) / SOUNDTSINC) >> 4) as usize
    }

    #[test]
    fn mmc5_pulses_play_a_fixed_volume_from_the_period_load_until_disabled() {
        // $5000 holds the duty and volume, $5002/$5003 the period, and the
        // period load starts the channel. `off_at` writes $5015 = 0.
        let run = |env: u8, off_at: Option<u32>| {
            let mut apu = Apu::power();
            let mut late = vec![0i64; 0];
            let s = clock_frame(&mut apu, 29_780, |apu, ts| match ts {
                100 => apu.mmc5_write(0x00, env, ts),
                200 => apu.mmc5_write(0x02, 0x07, ts),
                300 => apu.mmc5_write(0x03, 0x00, ts),
                ts if Some(ts) == off_at => apu.mmc5_write(0x15, 0x00, ts),
                3000 => {
                    apu.flush_mmc5(0, ts);
                    late = apu.wave[slot(1500)..slot(3000)].to_vec();
                }
                _ => {}
            });
            (s, late)
        };
        let (on, late_on) = run(0x8f, None);
        // The period load does not flush, so the channel is heard from the
        // previous flush (the $5002 write) on, as in the reference.
        assert_eq!(first_sound(&on), Some(slot(200)));
        // 16 units per slot at the volume bits (15 << 4): a 50% duty over
        // the 40 slots, within a step of the transition.
        let unit = i64::from(15u8 << 4);
        assert_eq!(late_on.len(), 40);
        assert!(
            late_on
                .iter()
                .all(|&w| w % unit == 0 && (0..=16 * unit).contains(&w))
        );
        let sum: i64 = late_on.iter().sum();
        assert!(
            ((20 - 7) * 16 * unit..=(20 + 7) * 16 * unit).contains(&sum),
            "{sum}"
        );
        let (decay, _) = run(0x9f, None);
        assert_eq!(on, decay, "bit 4 does not select a decaying envelope");
        let (off, late_off) = run(0x8f, Some(1000));
        assert_eq!(
            &off[..slot(1000)],
            &on[..slot(1000)],
            "the same until $5015"
        );
        assert!(
            late_off.iter().all(|&w| w == 0),
            "$5015 = 0 stops the channel"
        );
        // A period below 8 never sounds.
        let mut apu = Apu::power();
        let s = clock_frame(&mut apu, 29_780, |apu, ts| match ts {
            100 => apu.mmc5_write(0x04, 0x8f, ts),
            200 => apu.mmc5_write(0x06, 0x03, ts),
            300 => apu.mmc5_write(0x07, 0x00, ts),
            _ => {}
        });
        assert_eq!(first_sound(&s), None);
    }

    #[test]
    fn mmc5_pcm_adds_its_level_unless_bit_6_of_5010_is_set() {
        let run = |control: u8, data: u8| {
            let mut apu = Apu::power();
            let mut level = 0i64;
            clock_frame(&mut apu, 29_780, |apu, ts| match ts {
                100 => apu.mmc5_write(0x10, control, ts),
                200 => apu.mmc5_write(0x11, data, ts),
                500 => {
                    apu.flush_pcm(ts);
                    level = apu.wave[slot(300)];
                }
                _ => {}
            });
            level
        };
        assert_eq!(run(0x00, 0x40), i64::from(0x40u8 << 1) * 16);
        assert_eq!(run(0x40, 0x40), 0, "bit 6 silences the DAC");
        assert_eq!(run(0x00, 0x00), 0, "as does zero data");
    }

    #[test]
    fn reset_keeps_the_dmc_rate_until_it_is_rewritten() {
        fn onset(previous_rate: u8) -> usize {
            let mut apu = Apu::power();
            write(&mut apu, 0x4010, previous_rate);
            apu.reset();
            // Enable a one-byte sample without rewriting $4010. All set bits
            // raise the DAC as soon as the first byte reaches the shifter.
            write(&mut apu, 0x4015, 0x10);
            for ts in 1..=8_000 {
                apu.sound_tick(1, ts, &mut |_| 0xff);
            }
            apu.frame_end(8_000, &mut |_| 0xff);
            apu.samples.iter().position(|s| s.left != 0).unwrap()
        }
        assert!(onset(15) < onset(0));
    }

    #[test]
    fn apu_reset_restarts_the_registers_but_keeps_what_the_reference_keeps() {
        let mut apu = Apu::power();
        write(&mut apu, 0x4000, 0x8f);
        write(&mut apu, 0x4015, 0x0f);
        write(&mut apu, 0x4017, 0x40);
        apu.mmc5_write(0x00, 0x8f, 100);
        apu.mmc5_write(0x02, 0x07, 100);
        apu.mmc5_write(0x03, 0x00, 100);
        apu.mmc5_write(0x11, 0x40, 100);
        apu.fhcnt = 123;
        apu.fcnt = 4;
        apu.frame_irq = true;
        apu.dmc_irq = true;
        apu.dmc_format = 0x03;
        apu.dmc_addr = 0x1234;
        apu.nreg = 0x123;
        apu.offs = 20;
        apu.acc1 = 99;
        apu.reset();
        // Restart: the reference's sound reset.
        assert_eq!(apu.psg[0], 0x8f, "register bytes persist, but:");
        assert_eq!(apu.sq_enabled, 0);
        assert_eq!(apu.tnd_enabled, 0);
        assert_eq!(apu.fhcnt, FHINC);
        assert_eq!(apu.fcnt, 0);
        assert!(!apu.frame_irq);
        assert!(!apu.dmc_irq);
        assert_eq!(apu.dmc_format, 0);
        assert_eq!(apu.dmc_addr, 0);
        assert_eq!(apu.dmc_acc, 1);
        assert_eq!(apu.nreg, 0x4000);
        assert_eq!(apu.sqacc, [(2048i64 << 17) / NESINCSIZE; 2]);
        // Persist: the frame IRQ inhibit (set above), the filter, the output
        // position and the cartridge's expansion sound.
        assert_eq!(apu.irq_frame_mode, 1);
        assert_eq!(apu.offs, 20);
        assert_eq!(apu.acc1, 99);
        assert_eq!(apu.mmc5.env, [0x8f, 0]);
        assert_eq!(apu.mmc5.wl, [7, 0]);
        assert_eq!(apu.mmc5.running, 1, "the channel keeps running");
        assert_eq!(apu.mmc5.raw, 0x40);
    }

    #[test]
    fn snapshot_timers_accept_active_audio_but_reject_non_progress_and_invalid_indices() {
        let mut apu = Apu::power();
        for (reg, value) in [
            (0x4010, 0x4f),
            (0x4013, 0xff),
            (0x4015, 0x1f),
            (0x400c, 0x3f),
            (0x400e, 0x8f),
            (0x400f, 0xf8),
        ] {
            write(&mut apu, reg, value);
        }
        clock_frame(&mut apu, 29781, |_, _| {});
        apu.validate_snapshot(0).unwrap();
        let mut bad = apu.clone();
        bad.dmc_period = 0;
        assert!(bad.validate_snapshot(0).is_err());
        let mut bad = apu.clone();
        bad.noise_period = 16;
        assert!(bad.validate_snapshot(0).is_err());
        let mut bad = apu.clone();
        bad.mmc5.vcount[1] = i64::MIN;
        assert!(bad.validate_snapshot(0).is_err());
        apu.reset();
        apu.validate_snapshot(0).unwrap();
    }

    #[test]
    fn looping_envelope_wraps_from_zero_to_fifteen() {
        let mut apu = Apu::power();
        write(&mut apu, 0x4000, 0x20);
        apu.envelopes();
        assert_eq!(apu.env_level(0), 15);
    }
}
