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
