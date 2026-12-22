# Retroflux NES changelog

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
