# Checking retroflux-nes

The SDK adapter in `src/lib.rs` maps `src/options.rs` onto the machine in
`src/machine.rs`. Start there for bus timing and CPU stalls. Despite its name,
`src/board.rs` owns the cartridge and mapper dispatch, not the CPU scheduler.
`src/rom.rs` parses images; `src/snapshot.rs` handles state encoding.
Keep host battery bytes separate from volatile mapper RAM. The NROM benchmark
increments zero-page RAM with rendering both enabled and disabled. The
`nrom/cpu-indexed` probe keeps rendering off and branches through a page
of indexed read-modify-writes, storing transformed bytes in a second page.

The `retroflux-state` cursors encode directly into the SDK buffer. Keep v1
field order, 64-bit little-endian indices and MMC5 open-slot padding stable.
`machine::tests::v1_snapshot_wire_bytes` checks full images against the old
encoder. `tests/persistence.rs` checks native/export checkpoint bytes and
live host saves independently, alongside the configured and default probes.
`mise run check` also runs the diagnostic and benchmark example tests.

Only mapper 118 (TxSROM) uses machine format v2. It appends one byte to the
cartridge record: the last observed 1 KiB PPU page (0–7). Restore checks it
before rebuilding the nametable mapping from the MMC3 registers. Reject v1
for this mapper rather than guessing which page the next `$2007` write uses.

Expansion phases remain signed 64-bit fields. Check the range by chip and
voice: N163 wraps in signed 32 bits; Sunsoft 5B can count down from 2³³,
VRC6 pulses from 2²⁹ and its saw from 2³⁰. Unused phases must be zero.
The generated TxSROM and 5B probes in `src/machine.rs` compare continuation
from fresh and previously used machines in both mixers across frame boundaries.

A rejected snapshot leaves the native session and libretro export playable
with live battery data intact. The generic `LibretroSession` loader still
stops on rejection, so [the restore probe](../tools/export-host/tests/restore.rs)
checks recovery directly through the built library's C entry points.

## Cheats

The [code formats](../README.md#cheats) follow
[FCEUmm fb919fb](https://github.com/libretro/libretro-fceumm/tree/fb919fb6fa881aaa6279b765d480220579e5c606/src)
(`drivers/libretro/libretro.c` and `FCEUI_DecodeGG` in `cheat.c`; FCE Ultra,
Xodnizel © 2002–2003, GPL-2.0-or-later). Intentional differences from that source:

- We write all internal RAM freezes after input, before guest execution.
  FCEUmm schedules zero-page writes there (`fceu.c`) but normally substitutes
  reads above zero page. In the SDK `state:cheat-oracle` overwrite probe,
  the guest stores zero at `$0211` before reading it: we return zero,
  whereas FCEUmm returns the substituted `$40`.
- FCEUmm carries the periodic-write mode of a zero-page code over to a
  following Game Genie code. We classify each `+` or `;` part independently.
- FCEUmm keeps the first substitution per address even if its comparison
  fails. Here the last match against the original bank byte wins.
- FCEUmm hooks reads by address, even when MMC5 maps RAM there. Game Genie
  codes here affect only PRG ROM reads.
- FCEUmm truncates input to 1,023 bytes and installs up to 256 substitutions.
  We allow 1,024 enabled codes total and reject malformed or oversized groups
  atomically rather than skipping or truncating parts.

We build CPU views at 8 KiB bank boundaries so data reads, instruction
fetches and operands agree. Physical ROM and mapper bus conflicts remain
unpatched. Views come from the current list and mapping, not the save state.

Like FCEUmm's `X6502_DMR` in `x6502.c`, DMC reads leave the sample byte on
the CPU data bus. In the MMC5 probe the next instruction fetch is unmapped:
both cores execute NOP for sample `$EA` and BRK for `$00`, including when
Game Genie changes the sample from `$EA` to `$00`.

[RetroArch 26292d0e9](https://github.com/libretro/RetroArch/blob/26292d0e9/cheat_manager.c)
(Hans-Kristian Arntzen and Daniel De Matteis, GPL-3.0-or-later) clears
and replays enabled emulator entries when applying its list. That's a
frontend policy, not a requirement on callers. Unlike the pinned FCEUmm
adapter, we honor sparse replacements and explicit disable. These sources
informed behavior only; no reference code is included.

[Native tests](../tests/cheats.rs) check priority, group rejection, rollback,
bank comparisons, bus conflicts, MMC5 and mirrored opcode fetches. The [cdylib probe](../tools/export-host/tests/restore.rs) calls
`retro_cheat_set` and `retro_cheat_reset` directly and checks reset, restore
and reload. Both use the generated counter's `INC $00` to distinguish a
CPU-visible write from a post-frame edit. Lab `065d645` has no `cheats`
field in its strict core-info schema; the generated `.info` makes no claim.

## Live RAM and address maps

Native hosts should retain `let map = session.memory_map()?;` for one load
and reacquire `let view = map.view(&session)?;` between steps. Use
`view.system_ram().bytes()` and `view.video_ram().bytes()` for snapshots.
The legacy `session.system_ram()` and `session.video_ram()` slices are empty:
borrowed bytes cannot safely alias writable SDK cells. The default standalone
`Ppu::power()` still exposes `vram` as a `[u8; 2048]`.

| Space | Range | Backing |
| --- | --- | --- |
| `""` | `$0000–$1FFF` | System RAM; select `$1E000`, disconnect `$1800`, index `address & $07FF` |
| `CIRAM` | `$10000–$107FF` | Video RAM; subtract `$10000` for the physical offset, not a PPU address |

Both descriptors have offset zero and share their live allocation with the
corresponding libretro memory ID. Only access these bytes on the owner thread
between calls, from load until unload. Reset keeps both chips; a successful
restore writes their saved bytes in place. `src/ram.rs` detaches machine
clones so even a late rejection cannot publish partial writes. Neither chip
adds fields to the state format.

FCEUmm `fb919fb` exposes CPU RAM via the standard ID and NTARAM via a
descriptor, not a video ID. Here the explicit `CIRAM` space avoids guessing
how the board maps PPU pages. It excludes extra four-screen RAM, ExRAM,
pattern tables, palettes and OAM. No switched CPU window, including a
cartridge save window, is advertised. RetroArch `826f279` copies descriptors
in `runloop.c`; its cheat search sees one system RAM range, not four copies.
Its `memdesc_find` ignores space names. The synthetic CIRAM base and the
CPU mask's extra bit make both chips reachable by numeric address.
A partial map can leave gaps for achievement clients that prefer descriptors
over standard IDs. This is not an achievement compatibility claim.

`tests/headless.rs` uses generated cartridges to check host writes through a
CPU mirror, buffered PPUDATA reads, live display changes with warm row caches
and retained handles through reset, option changes and good and bad restores.
The parity tests compare both RAM IDs against native views each frame.

## Rollback checkpoints

Native `Rollback` bytes are the fixed-width little-endian machine record
followed by the SDK's live battery window, not the libretro wrapper. Mapper
registers and writable memory travel with the machine; bank pages and drawing
caches are rebuilt or invalidated. Both mixers use integer arithmetic and
save their filter history. Floating-point frame rate and aspect ratio are AV
metadata, not guest clocks. Restoring does not roll back host options or
renegotiate video. Match settings and initial storage across peers; a custom
palette requires identical file contents, not just the same option name.

`cargo test --locked --test rollback` pins full native BLAKE3 digests after
8 Right inputs on the original counter. For each mixer, `Checks::rollback`
and `rollback_from` replace three retained A predictions with corrected
inputs in Replay, then resume ordinary steps. They compare output, system
RAM, battery and checkpoint bytes against uninterrupted peers at every
matching boundary. A separate test checks that A changes RAM and battery on
steps 61–63 of the neutral conformance route. `tests/headless.rs` also
checks MMC5 open-slot padding and ordinary versus temporary save behavior.
The counter test pins the full 125,467-byte rollback image by digest at 60
neutral steps (default settings). In the pilot this checkpoint was exchanged
both ways between macOS ARM64 and wasm32. After three incorrect predictions,
corrected replay and continuation matched uninterrupted execution through
step 72 in state bytes, system RAM, battery, pixels and audio. This covers the
counter, not every mapper, a big-endian host or frontend network behavior.

## Audio qualification

- **Hardware fidelity.** Keep the reference mix for compatibility checks. Do not treat either the reference or the band-limited output as a measurement of a particular console or RF path. Independent hardware captures are still needed.
- **Signal integrity.** In `src/apu.rs` check rejection of foldback without muting treble and rounding at both filter stages. Compare each audio mode with its own baseline; the enhanced mix intentionally differs.
- **Playback quality.** Capture the 48,000 Hz guest output before host conversion. Check queue depth, underruns, drops and latency separately on desktop and handheld. Level-matched listening during pause, resume and rate changes is still needed.

For an output-preserving change require identical sample counts, PCM digests
and restored output, and no new steady-state allocations. The historical
[paired calibration](https://github.com/nchapman/retroflux/blob/c3f47c0b7dec7b9ec516ce0c4f8c6b4bda75ba4e/docs/dsp.md#post-review-calibration)
measured 49,479 ns p95 per synthetic frame on `nrom/render`.
Use that result as a reference, not a portable time limit. Recalibrate with
identical builds on the test host, then alternate base and candidate.
Investigate repeatable slowdowns outside the same-build noise on each
workload. Record intentional sound changes against a separate audio baseline.

## Public checks

Start with `mise run check`. The two lint reviews, `mise run lint:strict`
and `mise run lint:complexity`, are advisory. Inspect panic paths and large
functions in context. Explain surprising timing constants with a regression
test. For a fast path, compare against simple execution both inside its safe
window and at the first event that must stop it.

- `mise run coverage` requires at least 90% total native line coverage from
  library and integration tests with default features. CI installs `cargo-llvm-cov` 0.9.1 and
  `mise exec -- rustup component add llvm-tools-preview`. Inline tests
  contribute to the total. Look for missed branches in image validation,
  restore and device scheduling, not a target percentage.
- `mise run audit` needs `cargo-deny` (tested with 0.22.3) and current
  RustSec data. It checks advisories, licenses, duplicate versions and
  sources, including development dependencies. Inspect warnings and review
  [the policy](../deny.toml) on lockfile changes. The [export check](../tools/audit_export.py)
  separately
  reviews exact license expressions for the locked normal/build dependencies
  on all targets, including the SDK. It does not clear the core's own sources,
  native libraries or binary distribution rights.

Install both tools before `mise run release:check`, which also needs trusted
private inputs. A public check cannot establish frozen gameplay parity.

## Inspect register accesses during frozen gameplay

From this checkout with private [acceptance inputs](../suites/gameplay/README.md):

```sh
umask 077
mkdir -p target
mise run coverage:registers > target/registers.json
jq '.routes[] | {suite, id, frames, addresses: (.registers | length)}' target/registers.json
jq '.io.registers[] | select(.writes.count > 0 and .reads.count == 0)' target/registers.json
```

Pinned Lab verifies the complete group and pipes the private workload to
the [native runner](../examples/registers.rs). It rechecks input identities
and plays every step from a fresh load with `retroflux_nes_audio=reference`.
All four native workload runners also accept legacy empty option lists as
reference audio and reject any other overrides. Register reports list the
actual SDK defaults and effective per-route overrides. No reference core,
new recordings, external saves or decision server. Keep reports private:
they include case and input identities. Use only successful output. The
runner rejects incomplete rosters, workloads over 512 KiB
and groups over 750,000 steps. Use trusted, immutable files: the runner
preflights file sizes (64 MiB each) and limits ROMs to 64 MiB. Archive replay
requires the exact exported member name and content identity. Lab's archive
and recording readers reopen paths; don't modify inputs during verification
or replay.

PPU mirrors in `$2000–$3fff` fold to `$2000–$2007`; CPU I/O uses
`$4000–$4017`. Includes modeled dummy reads, both read-modify-write
stores and OAM DMA source reads in range and writes to `$2004`. During
capture, status polling and RAM-to-OAM transfers take the individual bus
paths instead of folding the reads or writes. Excludes instruction bytes,
renderer traffic, cartridge registers and internal updates. The acceptance
group includes `ntsc`, `tas` and `shared-nes`.

In `retroflux-nes.register-coverage.v1`, each route lists sorted numeric
addresses. `io.registers` combines all routes. Each direction has a `count`
and byte masks `seen_zero` and `seen_one` (bits observed clear or set at
least once). Reads include open bus; writes include ignored values. Missing
rows mean unobserved, not unused. These candidate-only observations prove
neither device effects nor reference parity. They do not affect the Rust
line coverage gate. The `registers` feature is off in ordinary builds.

## Find the last writer of one CPU RAM byte

Use a trusted, verified **single** route with the same reference audio settings.
Replace `CASE_ID` with a public case in the selected suite. Pipe Lab's
private export directly to the runner; don't publish workloads or reports.

```sh
set -o pipefail
sh tools/lab.sh suite workload --suite ntsc --case CASE_ID --json |
  cargo run --release --locked --features watch --example watch -- 0x12 120
```

Arguments are a physical `cpu-ram` offset (decimal or `0x`, `0..2047`) and
an inclusive, one-based frame. The runner verifies the entire recording,
then plays from power-on. `value` is the final byte, read without touching the
bus. `watch.last_store` includes no-op stores; `watch.last_change` requires
different before/after bytes. Each includes the logical CPU address, step,
one-based store index and executing instruction PC (null for interrupt
entry). Addresses `$0000–$1fff` share 2 KiB of storage. Only actual CPU
stores there count, including both writes of a read-modify-write; cartridge
RAM, device registers, power-on initialization and DMA reads are excluded.
A missing observation says nothing outside this scope. The `watch` feature
is off by default and observed steps bypass loop folding and bulk DMA.

## Comparing throughput

From the root of a trusted Git checkout with a committed lockfile:

```sh
cargo run --release --locked --example bench
mise run bench:compare -- HEAD --pairs 4
# Optional private run, filtered to a verified subset:
sh tools/lab.sh suite workload --suite ntsc --case CASE_ID --json |
  cargo run --release --locked --example bench -- --workload
sh tools/lab.sh suite workload --suite ntsc --case CASE_ID --json |
  mise run bench:compare -- --base HEAD --workload - --pairs 4 --timeout 600 --json
```

Lab’s `bench-compare` executes both revisions. Use Python 3.9+, Git and tar
on an idle machine. The same [example](../examples/bench.rs) and both
`examples/compat/` modules are built in separate release directories. The base
must pin a compatible SDK benchmark API and support the reference mixer option.
The driver alternates order and reports median paired change (negative is faster), frame percentiles and slowest
windows. Synthetic NROM cases warm up for 30 steps and time 600 more;
recordings time every step from power-on. Replay accepts filtered NTSC
workloads with the register runner's limits, archive selection and mixer.
Synthetic cases also select reference audio to keep historical digests
comparable. These timings do not measure the band-limited default.

Each SDK trial counts video/audio submissions during timing, then replays
on a fresh machine to hash video, audio, AV modes, final state and battery.
The driver requires matching case names, frame counts and full digests.
This checks repeatability, not reference parity. Use `bench:suite` on
authorized, verified routes for gameplay timing.
