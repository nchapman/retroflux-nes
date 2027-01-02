# Retroflux NES releases

[Download v0.4.0](https://github.com/nchapman/retroflux-nes/releases/tag/v0.4.0).
Choose the ZIP for Windows x86-64, Linux x86-64, Linux ARM64
(`linux-arm64` for AArch64 with glibc 2.28+), Linux ARM 32-bit
(`linux-armv7` for hard-float hosts such as the Miyoo Mini), macOS ARM64
or Android ARM64. Verify its SHA-256 against `SHA256SUMS` before extracting. Keep
the license and notices with the library. In RetroArch, put the library
in the cores directory and the `.info` file in the core info directory.
The Android library requires an arm64-v8a host (API 24+); it isn't an APK.
The release workflow checks Android and Linux ARMv7 builds statically only.

For complete corresponding source including locked dependencies, download
`retroflux-nes-0.4.0-source-vendored.tar.gz` and follow `REBUILD.txt`.
The [release workflow](.github/workflows/release.yml) builds from that archive.
GitHub's automatic source links don't include dependencies.

This product versions independently of Retroflux and other
cores. Keep the SDK and Lab at the same published Git commit; update all pin
references and the lockfile together. The current [snapshot format](src/machine.rs)
is v1, independent of the product version and libretro API v1.

## Check the actual export

On macOS and Linux the launcher installs the pinned Lab on first use.
On Windows set `RETROFLUX_LAB` to the absolute path of the corresponding
trusted executable. These commands execute native code in process.
Run from the project root:

```sh
mise run conformance
# Or inspect a specific trusted host-native release artifact:
python3 -B tools/conformance.py --core /absolute/path/to/retroflux_nes_libretro.dylib
```

`mise run check` already compares the native machine with the compiled
export. This separate task runs Lab against a locked release build for
this host or the library you specify and generates RetroArch metadata.
The probe creates an original `.nes` cartridge in a temporary directory.
It requires software video, stereo samples, save RAM, state continuation,
reset and reload.
It uses neutral input and no user data. It checks callback delivery, not
sound quality, reference accuracy or all hardware modes. On success review
`target/info/retroflux_nes_libretro.info` against the
[declarations](libretro/core-info.toml) and the actual build.

## Private verification

Start from a clean checkout. Install the [audit and coverage tools](docs/quality.md#public-checks)
and use the pinned Lab (unset `RETROFLUX_LAB`). Copy `retroflux.local.example.toml`
to `retroflux.local.toml` if missing. Check existing configurations too:
`paths.candidate` must point to `target/release/libretroflux_nes_libretro.dylib`
(`.so` on Linux), not a stale debug build. Lab uses the configured path; the
build does not rewrite it. Supply the trusted pinned reference and restore the
[private frozen workspaces](suites/gameplay/README.md#replay-offline).
Missing inputs block verification. Do not regenerate them or change pins.

`mise run release:check` runs `check`, `doctor:public`, `audit`, `coverage`
and `verify:full` in order. It does not publish or run the separate
[conformance check](#check-the-actual-export). For diagnosis:

- `mise run build:export` then `mise run doctor` checks local acceptance inputs.
- `mise run verify` builds and compares all 157 cases: 50 `ntsc`, 7 `tas`
  and 100 `shared-nes`.
- `mise run verify:tas` builds and compares just the 7 movies.
- `mise run verify:full` builds, runs the local doctor, verifies acceptance,
  then checks reset and state restore across all three acceptance suites.
  Run the separate [battery compatibility
  check](suites/gameplay/README.md#battery-compatibility) for real save RAM.

## Qualification gates

- Record the commit, SDK pin, toolchain, lock hashes, counts, conformance,
  frozen replay and lifecycle results; report skips and first differences.
  Use the [replay commands](suites/gameplay/README.md#replay-offline) to isolate a case.
- The manual [export preflight](.github/workflows/export-builds.yml) checks
  architecture and symbols only: Windows x86-64, Linux x86-64, macOS ARM64
  and Android arm64-v8a. It skips both Linux ARM targets and does not
  upload or publish.
  Test the same packaged binary in Retroflux and RetroArch on each desktop,
  plus RetroArch on Android.
  Verify controls, audio, geometry, reset, saves and state reload.
- Use `retroflux_nes_libretro` plus `.dll`, `.so` or `.dylib` for desktop
  distribution and `retroflux_nes_libretro_android.so` for Android. Pair with
  reviewed metadata. Include checksums, notices, license and complete
  corresponding source with pinned dependencies and build instructions.
  Require explicit approval before tagging or publishing: pushing a stable
  `vX.Y.Z` tag triggers publication. Manual dispatch defaults to verification
  without publishing.

The core is [GPL-2.0-only](LICENSE). Preserve the starter's MIT notice
and include all required SDK, libretro and dependency notices. Review
[provenance](PLAN.md#provenance) and the shipped dependency graph.
Do not package FCEUmm, the diagnostic host or its development dependencies
as part of the core.
