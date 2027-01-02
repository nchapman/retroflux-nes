# Retroflux NES architecture

Build one deterministic Rust NES machine. The first target is **Super Mario
Bros. from power-on through frame 1,920**, not a complete CPU in isolation or
50 games that merely boot. Frame 780 (Mario on a pipe) is a visual checkpoint,
not the pass criterion. Match the [AI routes](suites/gameplay/acceptance/ntsc.json),
[shared gameplay](suites/gameplay/acceptance/shared-nes.json)
and [imported movies](suites/gameplay/acceptance/tas.json) on video, audio,
AV settings and termination at every step.

## What to reuse

- [Retroflux GB](https://github.com/nchapman/retroflux-gb/blob/88bd91d1efbe11540123a1e20fb6581f47a930e3/docs/architecture.md)
  separates the native machine, SDK adapter and libretro export. Keep that
  boundary, timed bus operations, non-mutating inspection and transactional
  restore. Don't reuse GB's instruction-boundary pacing, boot state or clocks.
- FCEUmm is the behavioral reference, not the implementation blueprint.
  Measure power-on, first-frame timing, input sampling, palette and audio
  output on the pinned core before implementing them. Compare observations
  from small test cartridges; don't translate reference code. Prioritize the
  first observable difference, not internal resemblance to the reference.
- Use the [Retroflux SDK building blocks](https://github.com/nchapman/retroflux-sdk/blob/d8d51d9d1b6ef8e4c197e51a0093dd13b701de80/docs/authoring-patterns.md)
  for inspection, state codecs and conformance. Keep NES timing, mixing and
  mapping local. Introduce optional helpers only when their behavior fits.

## Ownership and execution

```text
Native tests ────────────────┐
libretro export → SDK adapter ┴→ Machine: power, reset, step, snapshot
                                 ├─ CPU: 2A03 bus-cycle sequencer
                                 └─ BusView: time, DMA, interrupt lines, buses
                                     ├─ CPU RAM, controllers, APU
                                     ├─ PPU: raster, OAM, palette, nametable RAM
                                     └─ Cartridge: PRG, CHR, RAM, mapper
```

`Machine` owns mutable guest state. `BusView` in `src/machine.rs` splits
borrows for a cycle; devices never call back through a global machine.
`src/board.rs` owns the cartridge, memory windows and static dispatch.
`src/board/mmc{1,3,5}.rs` own register and mapping rules for those mappers.
The export contains no emulation logic.

At a host step boundary, decode into a disposable copy and validate device
clocks and mapping before replacing live state. Snapshots retain a PRG RAM
mirror, but the SDK's live battery window takes precedence before execution.
The v1 record keeps its power-on size even for open MMC5 slots. The content
identity now distinguishes a larger CHR ROM from a smaller one with the same
concatenated payload. Earlier snapshots where CHR ROM exceeded PRG ROM may
be rejected; keep battery saves separately.

1. **One clock.** Start with a literal NTSC cycle loop and an integer master
   timestamp (12 ticks per CPU cycle, 4 per PPU dot). Give simultaneous edges
   an explicit, tested order. The CPU offers one bus operation at a time;
   DMA arbitration can delay it for sprite transfers or DMC reads. Keep the
   PPU and APU advancing during stalls. Track NMI edges separately from
   level-sensitive APU and mapper IRQs. Preserve phase across host calls.
2. **Two buses, one cartridge.** Decode CPU RAM mirrors, registers, controller
   strobes, open bus and PRG accesses on the CPU side. Route PPU pattern
   fetches and nametable mapping through the same cartridge. MMC3 follows
   the pinned reference's rendering-dependent scanline hooks, not individual
   A12 transitions. MMC5 uses a separate start-of-line hook.
   Debug peeks must not clock a mapper, clear a flag or shift a controller.
3. **Presentation is not timing.** Run the full raster including blanking,
   odd-frame timing, sprite evaluation and status races. Produce color indices
   and emphasis before palette conversion and overscan cropping. Target the
   observed 256×224 Mario output with eight rows cropped at top and bottom.
   Clock the APU and DMC together; preserve mixer, filter and fractional sample
   state. Emit the actual 48 kHz sample count, not a fixed 800 per call.
   Measure the first frame boundary and sample phase before optimizing.
4. **Host boundary.** The SDK adapter snapshots input once per step; the guest
   controls latching and serial reads. Preserve simultaneous Left+Right and
   Up+Down, including on a single step. Test both pairs explicitly against
   the pinned `fceumm_up_down_allowed=enabled` behavior. Do not retime movie
   input or infer intent from d-pad combinations. Publish pixels, stereo
   output and memory views. Distinguish power, soft reset, snapshot restore and
   host-owned battery data. Validate a versioned snapshot against content and
   mode before committing it. Include pending transfers, interrupt edges,
   partial CPU operations, mapper state and output phase. No FCEUmm state
   file compatibility is required.

## Delivery order

Counts come from the 50 distinct cartridge headers in `ntsc`, not from
filenames or a compatibility database. They measure *potential coverage*,
not passing games. The seven `tas` cases reuse six of these images. Replay
those movies as each board becomes available; do not defer all long runs
until the last stage. Check the effective configuration in each lock.

| Stage | Build and prove | AI cases in reach |
|---|---|---:|
| 0. Baseline | Preserve pins and startup observations. Reproduce the pilot offline and demonstrate a deliberate mismatch. | 0 |
| 1. NROM (0) | Validate iNES/NES 2.0 lengths, trainer, mirroring, PRG/CHR and RAM. Reject unsupported boards explicitly. Use tiny generated cartridges for reset-vector reads, bus timing, interrupts, controller shifts and DMA. Bring up background, sprites and sound together through the Mario pilot, then the other NROM routes. | 16 |
| 2. Simple banks | UxROM (2, 10), CNROM (3, 4), AxROM (7, 1). Test PRG/CHR switching, board-specific conflicts and single-screen mirroring. | 31 |
| 3. MMC1 (1) | Serial writes, adjacent-cycle behavior, bank modes and RAM gating. | 41 |
| 4. MMC3 (4) | Bank layout, rendering conditions and IRQ timing. Test scanline splits against actual fetches. | 49 |
| 5. MMC5 (5) | Isolate extended mapping, fetch-dependent graphics, IRQ and expansion audio work. Validate Castlevania III. | 50 |

No original `ntsc` header advertises battery storage. Test persistence separately with
synthetic fixtures. PAL, disk systems, extra peripherals and unrepresented
boards are outside this milestone. No game-specific execution shortcuts.

## Verification loop

Point the local candidate path at the [release export](RELEASE.md#private-verification).
From the project root:

```sh
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite ntsc --case super-mario-bros
mise run lab -- --local retroflux.local.toml suite run --suite tas --case mario-warpless
mise run verify:full
```

Record the last match and first difference. Narrow it with an optional bounded
trace of timestamp, PC, bus owner, address, value, PPU position, interrupt
lines and sample count. A candidate trace suggests a cause; it does not prove
what FCEUmm did. Add a failing synthetic test, fix the behavior, replay the
case and rerun earlier boards. Never relax channels or regenerate inputs to
clear a failure. Keep optimizations behind differential tests of the cycle loop.

**Done for this scope:** `mise run check`, native/export agreement, reset and
restore checks, and 57/57 cold matches over 307,776 frames with no blockers.
Report revision, lock digests, mismatches and exclusions. FCEUmm matching
itself proves only that the inputs reproduce. See [gameplay verification](suites/gameplay/README.md).

## Provenance

The macOS ARM64 build of [FCEUmm](https://github.com/libretro/libretro-fceumm)
reports `(SVN) fb919fb`. [Project metadata](retroflux.toml)
pins the binary SHA-256; the private lock pins effective options. Source review
is architectural only. FCEUmm is an external behavioral oracle, not linked
into the core or supplied here. The [output tables](src/tables.rs) record
measured responses, not reference source. The [probe generator](tools/measure/makeroms.py)
constructs original cartridges to exercise palette and emphasis settings;
the [measurement host](tools/measure/libretro_host.py) collects video,
audio and timing from a separately supplied trusted library.

Keep private assets and raw traces out of Git. Record exact build provenance
and review native dependencies before shipping binaries; a source revision
alone is not a reproducible build.
