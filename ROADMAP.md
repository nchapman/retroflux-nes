# Roadmap

- **L0 (here):** ROM-free machine, headless SDK checks and libretro export.
  No device implementation or playable games in the candidate yet.
- **L1 (reference):** Pinned FCEUmm with opposing directions enabled.
  Keep the [AI routes and TAS movies](suites/gameplay/README.md) separate.
  Reference self-replay is not a candidate pass.
- **L2 (first candidate):** Replace the fixture with the [NROM path](PLAN.md).
  Match all 1,920 frames of Super Mario Bros., then all 16 NROM cases.
- **L3 (coverage):** Follow the [mapper stages](PLAN.md#delivery-order) to
  50/50 short routes and 7/7 movies. Verify native/export agreement, reset,
  restore and persistence separately. Report only tested configurations
  and routes.
