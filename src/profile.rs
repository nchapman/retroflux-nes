//! Opt-in native work counters, separate from timing and guest state.
//!
//! Counters are local to the calling thread. Run one machine synchronously
//! on that thread, clearing counters before the first frame of interest.

use std::cell::Cell;

macro_rules! counters {
    ($($id:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub(crate) enum Counter { $($id),+ }
        const NAMES: &[&str] = &[$($name),+];
    };
}

counters! {
    OpcodeWindow => "dist.cpu.opcode_fetch.window",
    OpcodeBus => "dist.cpu.opcode_fetch.bus",
    IdleBatches => "cpu.idle_batches",
    IdleCycles => "cpu.idle_cycles",
    CpuCycles => "scheduler.cpu_cycles",
    BackgroundFallback => "dist.ppu.background_row.fallback",
    BackgroundBuild => "dist.ppu.background_row.build",
    BackgroundReuse => "dist.ppu.background_row.reuse",
    ProgressiveTiles => "ppu.progressive_tiles",
    RgbRows => "ppu.rgb_converted_rows",
    SpriteRows => "ppu.sprite_pattern_rows",
    MixRuns => "apu.mix_runs",
    AudioSamples => "apu.stereo_samples",
    SequencerSteps => "apu.sequencer_steps",
    AudioHooks => "apu.hooks",
    OamTransfers => "dma.oam_transfers",
    OamBulk => "dma.oam_bulk_transfers",
    DmcBytes => "dma.dmc_bytes",
}

const EMPTY: [u64; NAMES.len()] = [0; NAMES.len()];

thread_local! {
    static COUNTS: [Cell<u64>; NAMES.len()] = const { [const { Cell::new(0) }; NAMES.len()] };
}

#[inline]
pub(crate) fn add(counter: Counter, amount: u64) {
    COUNTS.with(|counts| {
        let count = &counts[counter as usize];
        count.set(count.get().saturating_add(amount));
    });
}

/// Drain the calling thread's counts, including zeros for every counter.
/// Call once after pre-roll to discard it, then after each observed frame.
pub fn take() -> impl Iterator<Item = (&'static str, u64)> {
    let counts = COUNTS.with(|slots| {
        let mut counts = EMPTY;
        for (dst, cell) in counts.iter_mut().zip(slots) {
            *dst = cell.replace(0);
        }
        counts
    });
    NAMES.iter().copied().zip(counts)
}
