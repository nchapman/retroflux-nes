# retroflux-nes

[Download v0.2.1](https://github.com/nchapman/retroflux-nes/releases/tag/v0.2.1) · [Core installation](RELEASE.md)

An NES emulator targeting parity with the pinned FCEUmm on 57 frozen routes (NROM, UxROM,
CNROM, AxROM, MMC1, MMC3 and MMC5). `src/machine.rs` owns deterministic state,
`src/lib.rs` adapts it to the
[Retroflux SDK](https://github.com/nchapman/retroflux/blob/b6e28c7e5c8a34e2c0f70a4aa0071c7bad9da032/CORE_SDK.md),
and `libretro/` exports the same implementation; `tests/parity.rs` runs both
side by side. No ROM or reference is required for `mise run check`.

Install mise and a C compiler/linker (on Linux also install `pkg-config`,
`libasound2-dev` and `libudev-dev`). Review `mise.toml`, then run:

```sh
mise trust
mise install
mise run check
mise run doctor:public
mise run build:export
```

Run `mise run lab -- suite list` to see gameplay suites. The first Lab run
fetches revision `b6e28c7` from GitHub, builds it with Cargo and caches it
across projects. To use a trusted development build of Lab, set
`RETROFLUX_LAB` to its executable path.

CI runs the three ROM-free gates above. `check` includes synthetic native/export
parity tests. A rejected snapshot leaves the native session and libretro
export playable with live battery data intact. The generic `LibretroSession`
loader still stops on rejection, so `tools/export-host/tests/restore.rs`
checks recovery directly through the built library's C entry points.
`doctor:public` checks project metadata and public pins, not
private files or emulator behavior. `build:export` builds the locked release
workspace. Keep `Cargo.lock` committed.
See [quality checks](docs/quality.md) for coverage, dependency audits,
advisory lints and ROM-free benchmark comparisons.
With the Retroflux frontend on PATH, try the debug build (Linux: use `.so`):

```sh
retroflux run --core target/debug/libretroflux_nes_libretro.dylib --headless --frames 60 game.nes
```

See [v0.1 release preparation](RELEASE.md) for the original test cartridge,
export checks, RetroArch metadata and remaining distribution gates.

The core uses checked CPU decoders.

## Release preflight

Use the pinned Lab (unset `RETROFLUX_LAB`). Copy `retroflux.local.example.toml`
to `retroflux.local.toml` if missing. Check **existing** configurations too:
`paths.candidate` must point to `target/release/libretroflux_nes_libretro.dylib`
(`.so` on Linux), not a stale debug build. Lab uses the configured path; the
build does not rewrite it. Supply the trusted pinned reference and restore the
[private frozen workspaces](suites/gameplay/README.md#replay-offline).

```sh
mise run release:check
```

This runs `check`, `doctor:public`, `audit`, `coverage` and `verify:full`
in order. It does not publish. For diagnosis, run these separately:

- `mise run build:export` then `mise run doctor` checks local acceptance inputs.
- `mise run verify` builds and compares all 50 NTSC routes and 7 TAS movies.
- `mise run verify:tas` builds and compares just the 7 movies.
- `mise run verify:full` builds, runs the local doctor, verifies acceptance,
  then checks reset and state restore across both acceptance suites. Neither
  contains a battery cartridge. Run the separate [battery compatibility
  check](suites/gameplay/README.md#battery-compatibility) for real save RAM.

Missing private inputs block release verification. Do not regenerate them or
change pins. Record the revision, lock digests, counts and first difference;
see the [replay commands](suites/gameplay/README.md#replay-offline) to isolate
a case. For timing after correctness checks, see [bench](docs/PERFORMANCE.md).

## Core options

Use the frontend's core options menu or pass these keys to the SDK's
`NativeSession::load_with_options` and `set_option`. Settings belong to the host:
reset and save-state restore don't change them.

| Setting | Default | Other values |
|---|---|---|
| `retroflux_nes_palette` | `reference` | `vivid`, `soft`, `grayscale`, `custom` |
| `retroflux_nes_overscan` | `cropped` (256×224) | `full` (256×240) |
| `retroflux_nes_aspect` | `reference` (8:7 pixels) | `4:3` display, `square` pixels |
| `retroflux_nes_sprite_limit` | `hardware` (8 per line) | `unlimited` (up to 64) |
| `retroflux_nes_opposing_directions` | `allowed` | `neutral` |

The startup-only `retroflux_nes_audio` option defaults to `bandlimited` in
both the native SDK and libretro to reduce high-frequency foldback from
pulse and noise.
This is an original 192 kHz intermediate mix with a 64-tap low-pass before
48 kHz output, not FCEUmm High or Very High. It adds about 0.16 ms of delay.
Restore states with the mixer that created them. For states made with the
previous default, select `reference` and reload the cartridge before
restoring. The Lab NTSC mode explicitly selects `reference` for frozen
replays; everyday audio is not expected to match FCEUmm byte for byte.

Other changes apply on the next frame. If the frontend rejects a live video mode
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
Keep binaries, firmware, content, saves, recordings and credentials private.
Loading a core runs native code; use only trusted libraries.
See [gameplay verification](suites/gameplay/README.md) for project commands.

## License

Retroflux NES is free software under the [GNU General Public License,
version 2 only](LICENSE) (`GPL-2.0-only`), without warranty. The original
Retroflux starter material retains its [MIT notice](NOTICE-Retroflux).
See [provenance](PLAN.md#provenance) and [binary release gates](RELEASE.md).
No reference core, game image or gameplay recording is included.
