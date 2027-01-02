# Retroflux NES changelog

## Unreleased

- **Mapper 118 (TxSROM) needs new save states.** Older states lack the
  nametable selection needed to resume correctly. Use an in-game save
  where available. Also fix long-period Sunsoft 5B tones after restore.
- [Temporary checkpoints](README.md#saves) restore battery RAM; ordinary
  states leave it alone. Older libretro exports can't read newly wrapped
  states. Back up saves before upgrading.
- Expose live CPU and nametable RAM and support [internal RAM freezes and
  Game Genie codes](README.md#cheats) through the SDK and libretro.
- Leave the fetched DMC sample on the CPU data bus for unmapped reads.

## 0.4.0 — 2027-01-01

- Correct sprite and scanline timing, DMC fetches, mapper interrupts and reset behavior.
- Emulate the extra nametable RAM on four-screen MMC3 cartridges. Older save states for these cartridges no longer load.
- Update the Retroflux SDK and Lab to `d8d51d9` and add Linux ARM64 builds (glibc 2.28+).

## 0.3.0 — 2026-12-29

- Expand mapper coverage, add expansion audio and MMC5 extended backgrounds, and correct IRQ polling. Select the reference mixer before loading v0.2.1 states.
- Link the Android ARM64 library for 16 KB memory pages.

## 0.2.1 — 2026-12-22

- Add a Linux ARM 32-bit (ARMv7 hard-float) libretro build for devices
  such as the Miyoo Mini. Emulator code and SDK pin are unchanged.

## 0.2.0 — 2026-12-21

- Reset the DMC rate timer and identify unsupported boards at load.
- Reject invalid snapshots without ending the native or exported session.
  Keep in-game battery saves separate from machine state.

## 0.1.0 — 2026-12-19

- Native Nintendo Entertainment System core and libretro export, with battery saves
  and [machine snapshots](src/machine.rs) (format v1).
- Frozen acceptance and lifecycle checks, original `.nes` export probe
  and RetroArch metadata generation.

See [release preparation](RELEASE.md) for qualification and distribution
requirements. Desktop binaries and corresponding source are available on the release page.
