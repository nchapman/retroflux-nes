# Timing the frozen NES routes

Use the same two trusted libretro libraries for correctness and speed. Build
in release mode, then check the pins and replay **before** timing. A benchmark
by itself does not detect missing frames, incorrect audio or idle input.

```sh
cargo build --locked --release --workspace
mise run lab -- --local retroflux.local.toml doctor
mise run lab -- --local retroflux.local.toml verify --json > .retroflux/bench/verify.json
```

`mise run bench` times the candidate against the reference on the `ntsc` lock
(`mise run bench tas 3` for the movies): three fresh trials per core and
case, reference first, alternating order on paired trials. It writes the Lab's
JSON report under `.retroflux/bench`, summarizes it with
`tools/bench-summary.py` and cross-checks the lock and both core digests
against `verify.json`. Reports stay private; Git ignores `.retroflux/`.

For an A/B run by hand, set `lock` to a local frozen lock file and `reference`
and `candidate` to the same libraries authorized in the local configuration:

```sh
mise run lab -- --local retroflux.local.toml suite bench "$lock" \
  --reference "$reference" --candidate "$candidate" --trials 3 --json > "$bench_report"
python3 tools/bench-summary.py "$bench_report" --verify .retroflux/bench/verify.json
```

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
