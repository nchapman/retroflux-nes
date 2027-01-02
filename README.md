# Retroflux NES

Play Nintendo Entertainment System cartridges in Retroflux, RetroArch or another libretro frontend.

[Releases](https://github.com/nchapman/retroflux-nes/releases) · [Installation and checksums](RELEASE.md) · [Core options](#core-options) · [Saves](#saves)

## Quick start

1. Download the core ZIP for your frontend's OS and CPU, check it against
   `SHA256SUMS` and extract it. Load only trusted cores: they run native code.
2. In RetroArch, copy the library to **Cores** and the `.info` file to **Core Info**.
   Use **Load Core** to select Retroflux NES.
3. Choose **Load Content** and open your own `.nes` cartridge image (iNES or
   NES 2.0). No BIOS is required. You can use two standard NES controllers.

The core uses NTSC timing only. It supports NROM (0), MMC1 (1), UxROM (2),
CNROM (3), MMC3 (4), MMC5 (5) and AxROM (7). It also supports
8 KiB NROM and mappers 9, 10, 13, 16, 18, 19, 21, 22, 23, 25, 26, 32,
33, 34, 48, 65–70, 72, 75–78, 80, 82, 85, 87–89, 93, 95, 96, 105, 118,
119, 140, 152–155, 157, 159, 180, 184, 185, 188, 206 and 210. For 23 and
25, NES 2.0 submapper 3 selects VRC2; submappers 0–2 select VRC4.
Mapper 119 requires 64 KiB of CHR ROM. Not every board variant or ROM size works.

Expansion audio includes N163 wavetable, VRC6B pulse and saw, VRC7 FM and
Sunsoft 5B tones (not noise or envelopes). MMC5 graphics support is partial.
The core doesn't emulate the Famicom Disk System or special peripherals.
Datach runs with the scanner idle; there is no barcode, drawing tablet or
karaoke microphone input. The competition timer uses the default DIP setting.

## Saves

The frontend manages battery-backed and EEPROM saves separately from save
states. Loading an ordinary state won't roll back the live battery data. Back up
in-game saves separately and restore states with the same cartridge and mixer.

Temporary checkpoints (`SameInstance`, `SameBinary` or `Rollback`) restore
live save RAM too. The SDK core declares `StateSupport::Deterministic` for
[corrected input replay](docs/quality.md#rollback-checkpoints) between
compatible peers. Match the context, cartridge, core revision, options,
custom palette data, enabled cheats and active AV mode. Start a new checkpoint history after
changing settings. RetroArch 1.22.2 rewind uses `Normal`, so it leaves newer
saves in place. The `.info` stays at `basic` pending frontend testing; this
is not a rollback netplay or runahead qualification.

**Mapper 118 (TxSROM) requires new save states.** Older states omitted the
last PPU page that selects the nametable, so the core rejects them. Transfer
progress with an in-game save where available. Other mappers keep the v1
machine format, including mapper 69 (Sunsoft 5B), whose long-period tones
now restore correctly in both mixers.

Libretro now wraps states in an SDK header and reserves space for storage
even for ordinary saves. The export still accepts compatible raw machine
states as ordinary saves. Older exports won't read the new wrapped states.

Bandai serial saves use 256 bytes (16), 512 bytes (157) or 128 bytes (159).
Like the pinned libretro reference, mapper 19 exposes its 8 KiB work RAM
as a battery save; its 128-byte sound RAM belongs to save states only.

**Upgrading to v0.4.0?** Older save states for four-screen MMC3 cartridges
won't load because the core now saves their extra nametable RAM. Use an
in-game save to carry progress over where available.

For states from v0.2.1, select `reference` under **Audio mixer** and reload
the cartridge before loading the state. The default changed to `bandlimited`
in v0.3.0.

## Live memory

The libretro system and video RAM IDs expose two writable 2 KiB chips. The
CPU's internal RAM repeats four times at `$0000–$1FFF`. Video RAM is the
console's physical nametable RAM (CIRAM), **not** a flat PPU bus. The
[static map](docs/quality.md#live-ram-and-address-maps) omits switched pages
and cartridge windows. Battery saves still use the separate save RAM ID.
The core makes no achievement support declaration.

## Cheats

Use RetroArch's **Emulator** cheat handler or the native session's
`set_cheat(index, true, "0011:5A")`. Join codes in one entry with
`+` or `;`, without spaces. Codes are case-insensitive. Up to 1,024 codes
can be enabled across all entries.

- Raw `AAAA:VV` writes a hexadecimal byte to internal CPU RAM or its mirrors
  (`$0000–$1FFF`). Pro Action Replay, raw comparisons, I/O and cartridge
  writes aren't supported.
- Six-letter Game Genie codes substitute one PRG ROM byte at a CPU address
  (`$8000–$FFFF`). Eight-letter codes also require the original byte in the
  currently mapped bank to match. Neither changes the cartridge image.

`0011:5A` writes `$5A` to `$11` before CPU execution each frame. The game
can overwrite it during the frame. Entries apply in increasing
index order, then left to right. The last matching code wins. One bad
component rejects the whole replacement and leaves the old entry active.
Use `set_cheat(index, false, code)` with a valid code to remove one entry,
or `clear_cheats()` to remove all. Neither undoes earlier writes.

The list survives reset and state loads, including rollback. States contain
RAM, not the list. Unloading clears it. See [compatibility and tests](docs/quality.md#cheats).

## Build and test

From the checkout root, use [mise](https://mise.jdx.dev/), Python 3, a POSIX
shell and a C compiler/linker. On Ubuntu also install `pkg-config`
and `libudev-dev`. Review [mise.toml](mise.toml), then run
these public checks without a game or reference core:

```sh
mise trust
mise install
mise run check
mise run doctor:public
mise run build:export
```

- `check` runs formatting, lints, Rust docs and tests, including [native vs.
  libretro comparisons](tests/parity.rs) on generated cartridges.
- `doctor:public` checks metadata and public pins, not gameplay. The first
  Lab run builds and caches revision `065d645` from GitHub with Cargo.
- `build:export` builds the locked release workspace under `target/release/`.
  Keep `Cargo.lock` committed.

[Linux CI](.github/workflows/ci.yml) also runs [export conformance](RELEASE.md#check-the-actual-export)
with an original test cartridge and checks [native coverage](docs/quality.md).
To try the release build with Retroflux on PATH and your own `game.nes`
(macOS example; use `.so` on Linux):

```sh
retroflux run --core target/release/libretroflux_nes_libretro.dylib --headless --frames 60 game.nes
```

## Release preflight

Public tests don't establish gameplay parity. The private acceptance suites
compare 50 original NTSC routes, 7 TAS movies and 100 [shared-nes routes](suites/gameplay/README.md#shared-gameplay)
against pinned FCEUmm. `mise run verify` checks all 157 cases using
`reference` audio, not the new playback default. List the suites with
`mise run lab -- suite list`.

Follow [private verification](RELEASE.md#private-verification) to configure
`paths.candidate` and run `mise run release:check` without publishing.
Acceptance replay does not test save persistence. Run the [battery compatibility
check](suites/gameplay/README.md#battery-compatibility) separately.
For timing after correctness checks, see [benchmarks](docs/PERFORMANCE.md).

## Core options

Use the frontend's core options menu. Native hosts can pass key/value pairs to
`NativeSession::<Core>::load(Load::content(content).options(choices))`
and use `set_option` for live changes. Reset and state restore don't change
host settings.

| Setting | Default | Other values |
|---|---|---|
| `retroflux_nes_palette` | `reference` | `vivid`, `soft`, `grayscale`, `custom` |
| `retroflux_nes_overscan` | `cropped` (256×224) | `full` (256×240) |
| `retroflux_nes_aspect` | `reference` (8:7 pixels) | `4:3` display, `square` pixels |
| `retroflux_nes_sprite_limit` | `hardware` (8 per line) | `unlimited` (up to 64) |
| `retroflux_nes_opposing_directions` | `allowed` | `neutral` |
| `retroflux_nes_audio` (reload required) | `bandlimited` | `reference` |

The band-limited mixer reduces aliasing from pulse and noise. It uses an
original 192 kHz intermediate mix with a 64-tap low-pass before 48 kHz
output, not FCEUmm High or Very High. It adds about 0.16 ms of delay.
See [Saves](#saves) before switching mixers.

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

The native [Retroflux SDK](https://github.com/nchapman/retroflux-sdk/blob/065d6457c93a141e8b6245dc41413fd97d7efe5b/CORE_SDK.md)
adapter and libretro export share one Rust machine. Read the [architecture](PLAN.md)
and [roadmap](ROADMAP.md) before implementing devices. For development only,
set `RETROFLUX_LAB` to the absolute path of a trusted Lab executable to
bypass the pin. Keep binaries, content, saves, recordings and credentials private.

## License

Retroflux NES is free software under the [GNU General Public License,
version 2 only](LICENSE) (`GPL-2.0-only`), without warranty. The original
Retroflux starter material retains its [MIT notice](NOTICE-Retroflux).
See [provenance](PLAN.md#provenance) and [binary release gates](RELEASE.md).
No reference core, game image or gameplay recording is included.
