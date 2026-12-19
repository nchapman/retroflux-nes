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

## Core options

Use the frontend's core options menu or pass these keys to the SDK's
`NativeSession::load_with_options` and `set_option`. The defaults match the
frozen NTSC routes. Settings belong to the host: reset and save-state
restore don't change them.

| Setting | Default | Other values |
|---|---|---|
| `retroflux_nes_palette` | `reference` | `vivid`, `soft`, `grayscale`, `custom` |
| `retroflux_nes_overscan` | `cropped` (256×224) | `full` (256×240) |
| `retroflux_nes_aspect` | `reference` (8:7 pixels) | `4:3` display, `square` pixels |
| `retroflux_nes_sprite_limit` | `hardware` (8 per line) | `unlimited` (up to 64) |
| `retroflux_nes_opposing_directions` | `allowed` | `neutral` |

Changes apply on the next frame. If the frontend rejects a live video mode
change, reload the cartridge with the new settings. Cropping hides eight
lines each at the top and bottom. Unlimited sprites can reduce flicker but
may expose graphics a game intended to hide; the hardware overflow flag
still fires. Neutral cancels each conflicting axis independently for both
players. Leave opposing directions allowed for movie playback.

For a custom palette, set `RETROFLUX_NES_PALETTE` to the path of a raw
192-byte file (64 red, green, blue triples in NES index order) before
starting the frontend, then choose `custom`. An unreadable file or wrong
length falls back to the reference palette. Switch away and back to reload
an edited file.

## Development

Read [PLAN.md](PLAN.md) and [ROADMAP.md](ROADMAP.md) before implementing devices.
Copy `retroflux.local.example.toml` to `retroflux.local.toml` for private paths.
Keep binaries, firmware, content, saves, recordings and credentials private.
Loading a core runs native code; use only trusted libraries.
See [gameplay verification](suites/gameplay/README.md) for project commands.

`NOTICE-Retroflux` covers the Retroflux starter material, not your emulator.
Choose and document a license for your work separately. Review dependencies,
reference provenance and redistribution rights before copying or publishing
anything. Both packages start with publishing disabled.
