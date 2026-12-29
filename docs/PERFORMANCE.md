# Timing the frozen NES routes

Use the same two trusted libretro libraries for correctness and speed. Build
in release mode, then check the pins and replay **before** timing. A benchmark
by itself does not detect missing frames, incorrect audio or idle input.

```sh
mise run build:export
mise run doctor
mkdir -p .retroflux/bench
mise run lab -- --local retroflux.local.toml verify --json > .retroflux/bench/verify.json
```

`mise run bench` times the candidate against the reference on the `ntsc` lock
(`mise run bench tas 3` for the movies): three fresh trials per core and
case, reference first, alternating order on paired trials. It writes the Lab's
JSON report under `.retroflux/bench`, summarizes it with
`tools/bench-summary.py` and cross-checks the lock and both core digests
against `verify.json`. This lock-based benchmark measures the band-limited
playback default. Matching binary hashes do not verify that mix: the frozen
suites select reference audio. Reports stay private; Git ignores `.retroflux/`.

For an A/B run by hand, set `lock` to a local frozen lock file and `reference`
and `candidate` to the same libraries authorized in the local configuration:

```sh
mise run lab -- --local retroflux.local.toml suite bench "$lock" \
  --reference "$reference" --candidate "$candidate" --trials 3 --json > "$bench_report"
python3 tools/bench-summary.py "$bench_report" --verify .retroflux/bench/verify.json
```

To measure the verified mix instead, add `--candidate-option retroflux_nes_audio=reference`.
The named-suite form (`suite bench --suite ntsc`) times the candidate alone.
Use all 50 `ntsc` cases from frame 1 through their endpoints (96,000 frames)
for the standard battery; the seven `tas` cases add 211,776 frames of long
runs. Compare aggregate elapsed time, not the arithmetic mean of per-game FPS.
The summary ranks cases by candidate minus reference elapsed time per trial
to find the most time to recover, and prints each case's slowest 60-frame
window. For profiling, select one `--case` at a time and use its
`slowest_window` to choose `--from-frame` and `--frames`; earlier inputs still
run from power-on, and `--wait-for-profiler` holds the worker after pre-roll.
A sampler that attaches and waits, such as Instruments, can attach to the
printed PID right away; `sample` on macOS starts its countdown immediately, so
press Enter first and sample a second later. The measured loop then runs from
power-on at full speed, so a long `tas` case gives the most time to sample.
Recheck the full suite after a change.

For a combined speed ratio, sum `aggregate.reference.elapsed_ns` across both
reports and divide by the corresponding candidate sum (same trials and frame
counts). Check tail latency separately: compare each case's pooled
`summary.candidate.p99_ns` against `summary.reference.p99_ns`, lower is better.
Don't average percentiles. A lead of only a few percent can shift between runs.

## What can be skipped

- The CPU stops for NMI, mapper IRQ clocks and frame boundaries. Before
  device I/O the bus processes raster events through the **last completed**
  instruction, then timestamps the access itself. DMA from internal RAM can
  transfer a whole page while still charging all 512 cycles. Device pages
  retain the individual bus accesses.
- `src/cpu/idle.rs` folds only whole iterations of
  read-only loops in a single immutable PRG window, stopping before the
  next sound hook or possible wake-up. Register delay loops stop before
  the terminating zero result so the CPU still executes the final branch.
  Status reads require an additional check that the latches and raster
  cannot change. Tests compare registers, bus values and timestamps with
  single stepping.
- `src/board.rs` resolves PRG, pattern and nametable pages on bank changes.
  MMC5 RAM and unmapped slots never supply instruction windows. Restoring
  a snapshot rebuilds the tables rather than reading cached offsets from it.
  The CPU can look ahead two operand bytes in the same immutable bank, but
  only bytes actually fetched drive the bus. RAM and bank edges use normal
  reads, including the split operand reads around JSR's stack writes.
- Sprite evaluation indexes the first eight rows of each sprite by scanline.
  For tall sprites the PPU also checks the mask from eight rows earlier.
  OAM writes, DMA and snapshot restore discard the index.
- A silent noise channel still advances its timer. The APU computes up to
  eight feedback bits together because neither noise tap can observe a
  newly inserted bit within that span.
- `src/ppu/rows.rs` reuses uninterrupted background rows only when both
  nametable rows, attributes, palette, scroll address and pattern mapping
  still match. On a miss, both captured pages form a 64-tile ring; the
  renderer reads the mapped pattern bytes directly and retains both
  lookahead tiles. Fine X selects a slice of the cached pixels. CHR RAM edits
  invalidate the cache; split lines use progressive rendering. Tests in
  `src/ppu/differential.rs` compare against scalar fetches. Final RGB rows
  are reused only if the composed indices and emphasis match, and never
  across a reset or restore.

## Correctness checks for the fast paths

- `src/machine.rs` and `src/board.rs` time mapper writes, MMC3 hooks and MMC5
  scanline IRQs against the reference's CPU timestamps and PPU dots. A
  throughput gain must not move the cycle at which a line is flushed or an
  interrupt line changes.
- `src/ppu.rs` checks mid-line address changes, the line-end scroll, sprite
  zero hits and the odd-frame dot skip; `src/apu.rs` checks wave output after
  a flush and the frame's actual sample count.
- `tests/parity.rs` keeps the native core and the libretro export identical
  frame by frame, including after reset, snapshot restore and battery restore.
- `mise run check` runs all of these; `verify` and `suite transitions` are the
  differential tests against the pinned FCEUmm.

## Band-limited FIR audit (baseline `f22311c`)

A temporary counter scanned all 64 post-mix bins at each output on the six
fast frozen inputs (13,727 frames). Of 10,962,898 windows, 5,028,678 (45.87%)
were constant, including only 628,011 (5.73%) at zero. Eligibility varied from
23.0% to 62.7% by input. These are upper bounds, not measured skips. The
arm64 release export already used widening SIMD multiplies and a slice range
check per window, not bounds checks per tap.

The shortcut tests the four arriving bins and their predecessor, recording one
bit per output. Sixteen successive matches prove all 64 bins are equal, even
when a step lands exactly between groups. Resetting the mask at each frame
can only miss opportunities. The symmetric taps sum to 131,072, so shifting
the convolution by 15 returns exactly four times the common bin. Only the FIR
is skipped: expansion sound is already mixed and both feedback stages still
run, including during silence.

Compare release exports in fresh Lab bench workers with
`retroflux_nes_audio=bandlimited` explicitly selected. Replay from power-on,
alternate A/B and B/A by input and sweep, sum elapsed times over all six
inputs and divide by total frames. Report the median paired percentage change
and its median absolute deviation (MAD), not the ratio of median times.

On arm64 with Rust 1.99.0, the first 36 paired sweeps under concurrent build
load were inconclusive (-0.24%, MAD 8.47 percentage points). Three repeat
batches of 16, 20 and 20 sweeps gave -0.61%, -1.81% and -1.56% respectively.
Across those repeats the whole core took 70.72 vs 69.55 microseconds/frame
(medians), with a paired change of -1.50% (MAD 0.93 points, faster in 47/56).
Including the noisy batches gives -1.26% (MAD 2.08 points, faster in 66/92).
Keep the shortcut for this aggregate win; the two least constant inputs had
changes smaller than their MADs. This is not evidence for a universal speedup.

Separate audio probes compared every PCM byte and the complete report
(including BLAKE3 digest, rate and pair count) against baseline. Both
`bandlimited` and `reference` matched on all six inputs at 48,000 Hz,
10,962,898 stereo pairs per mode. The acceptance suite checks `reference`;
it cannot establish equivalence of the enhanced mix.

## Native frame profiles

For work counters alongside per-frame **native SDK** times, use existing
frozen inputs (no model or new recording). For example, after the local
preflight and gameplay verification above, use the pinned Lab (unset
`RETROFLUX_LAB`):

```sh
mise run profile -- --suite ntsc --case super-mario-bros --first 721 --frames 120 \
  --output target/profiles/mario
mise run lab -- profile breakdown --input target/profiles/mario/capture.json \
  --counter dist.ppu.background_row.reuse
```

The task runs the pinned Lab’s `profile capture` with `retroflux.local.toml`
and the NES positional protocol. Lab writes `capture.json`, `report.json`,
`report.md` and `index.html` into a new private `--output` **directory**.
Add `--base HEAD` to pair with a trusted compatible revision (both execute
native code), or `--sample` on a single `--case` for stacks with macOS
`sample` or Linux `perf`. Increase `--repeat` for short windows. The offline
analyzer does not load either core or need the frozen inputs.

`--suite tas` selects the frozen movies instead of the default `ntsc`.
Omit `--case` for a suite map, `--first` to start at frame 1, or `--frames`
to run through each selected route's end. `--trials` defaults to 3.

Each trial starts at power-on and replays any pre-roll. Only native SDK
steps in the selected interval are timed, using counting sinks, in a
release build **without** the `profile` feature. A separate release build
with `--features profile` measures work in the same window. Both passes
use the pinned SDK benchmark's full-replay AV/state digest and reject any
disagreement. Timing, counters and digest replay all select reference audio,
including for legacy workloads without an explicit mixer option.
Neither a matching digest nor faster frame times replace reference replay.

The `profile` feature is off by default. Its counters are thread-local,
not guest state, and compiled out with the feature off. Each series
contains one count per observed frame, including zeros. Work counts are
not wall time:

- `dist.cpu.opcode_fetch.{window,bus}` partitions actual opcode fetches
  by whether they use an immutable PRG window (not operand reads or folded
  iterations). `cpu.idle_batches` counts successful loop folds;
  `cpu.idle_cycles` counts the guest cycles those folds represent.
  `scheduler.cpu_cycles` is the per-frame CPU timestamp delta, including
  folded cycles and DMA charges.
- `dist.ppu.background_row.{reuse,build,fallback}` partitions visible
  row finishes: cached row hit, row built and cached, or row finish without
  using that cache path (including blank or partially rendered lines).
  `ppu.progressive_tiles` counts tiles actually fetched by incremental
  rendering, including lookahead but not backdrop fills or cache builds.
  `ppu.sprite_pattern_rows` counts sprite row fetches (including extras in
  unlimited mode), and `ppu.rgb_converted_rows` excludes cropped or reused
  RGB rows.
- `apu.hooks` counts scheduler hook calls, `apu.sequencer_steps` counts
  frame-counter advances (including immediate register effects),
  `apu.mix_runs` counts constant-amplitude spans passed to the mixer
  (including zero amplitude), and `apu.stereo_samples` counts emitted pairs.
- `dma.oam_transfers` counts completed 256-byte transfers;
  `dma.oam_bulk_transfers` is the subset copied from internal RAM in bulk.
  `dma.dmc_bytes` counts sample bytes fetched, not the four charged cycles
  per byte.
