# Roadmap

- **L0:** ROM-free machine, headless SDK checks and libretro export.
- **L1 (reference):** Pinned FCEUmm with opposing directions enabled.
  Keep the [AI routes and TAS movies](suites/gameplay/README.md) separate.
  Reference self-replay is not a candidate pass.
- **L2 (first candidate):** Replace the fixture with the [NROM path](PLAN.md).
  Match all 1,920 frames of Super Mario Bros., then all 16 NROM cases.
- **L3 (here):** Follow the [mapper stages](PLAN.md#delivery-order) to
  50/50 short routes and 7/7 movies, then match all 100 `shared-nes` routes.
  Verify native/export agreement, reset,
  restore and persistence separately. Report only tested configurations
  and routes.

## Next steps when accuracy work resumes

**Before `shared-nes`: 50/50 NTSC routes and 7/7 TAS movies matching.**
[Register coverage](docs/quality.md#inspect-register-accesses-during-frozen-gameplay)
counted over 78 million OAMDATA (`$2004`) writes, including DMA, but no
reads. Only 13 of 57 routes read PPUDATA (`$2007`).

Start with an original program that writes known sprite bytes, selects an
OAM address and reads them back with rendering disabled. Compare with
pinned FCEUmm before testing reads during rendering. Follow up with
buffered PPUDATA reads. Keep all three acceptance suites intact.

## Cheat compatibility

- [x] Compare [grouped writes and Game Genie](docs/quality.md#cheats) with
  FCEUmm `fb919fb` on generated cartridges. The zero-page group agrees;
  read substitution, overlapping codes and mixed groups differ by design.
- [x] Verify [DMC open bus](tests/cheats.rs) on MMC5 with and without a
  Game Genie substitution. The sample now drives the CPU data latch.

## Open: raw cheat writes to cartridge memory

- [ ] Qualify raw writes to `$6000–$7FFF` by mapper. The [cheat parser](src/cheats.rs)
  currently rejects the entire entry, including groups. This window can expose
  battery-backed RAM, protected RAM, ROM or mapper registers. It is not an
  [internal RAM mirror](README.md#cheats).

At `ee16f40`, the `shared-nes` syntax survey found 6,272 candidate entries
out of 6,474 across 88 exact file matches. All **202 excluded entries**
(161 single, 41 grouped) targeted this window. These are format counts,
not failed gameplay tests. Recheck with SDK `state:cheats` and the same
`cheats.libretro` snapshot
`49fea458a9ec5597a0c173d281d739989be4f869ee9453860b6e111777f83d3f`.

Before enabling writes, compare pinned FCEUmm behavior on original test
cartridges. Verify bank selection, write protection, atomic group rejection
and battery persistence across restore, disable and reload through both
native and exported APIs. Rerun the survey and [frozen suites](suites/gameplay/README.md);
document any mappings that remain unsupported.
