# retroflux-nes

An NES emulator matching the pinned FCEUmm on 57 frozen routes (NROM, UxROM,
CNROM, AxROM, MMC1, MMC3 and MMC5). `src/machine.rs` owns deterministic state,
`src/lib.rs` adapts it to the
[Retroflux SDK](https://github.com/nchapman/retroflux/blob/e80aacb6fea08b72042d3a9702f03b9db8f9b959/CORE_SDK.md),
and `libretro/` exports the same implementation; `tests/parity.rs` runs both
side by side. No ROM or reference is required for `mise run check`.

Install mise and a C compiler/linker (on Linux also install `pkg-config`,
`libasound2-dev` and `libudev-dev`). Review `mise.toml`, then run:

```sh
mise trust
mise install
mise run check
```

Run `mise run lab -- suite list` to see gameplay suites. The first Lab run
builds the pinned release with Cargo and caches it across projects. No global
install or sibling checkout is needed. For a trusted development build, set
`RETROFLUX_LAB` to its executable path.

The first check resolves dependencies. Commit the resulting `Cargo.lock`.
`mise run lint:complexity` and `mise run lint:strict` are advisory reviews.
With the Retroflux frontend on PATH, try the debug build (Linux: use `.so`):

```sh
retroflux run --core target/debug/libretroflux_nes_libretro.dylib --headless --frames 60 game.nes
```

Read [PLAN.md](PLAN.md) and [ROADMAP.md](ROADMAP.md) before implementing devices.
Copy `retroflux.local.example.toml` to `retroflux.local.toml` for private paths.
Keep binaries, firmware, content, saves, recordings and credentials private.
Loading a core runs native code; use only trusted libraries.
See [gameplay verification](suites/gameplay/README.md) for project commands.

`NOTICE-Retroflux` covers the Retroflux starter material, not your emulator.
Choose and document a license for your work separately. Review dependencies,
reference provenance and redistribution rights before copying or publishing
anything. Both packages start with publishing disabled.
