# Retroflux NES v0.1 release preparation

**Unreleased.** This product versions independently of Retroflux and other
cores. Keep the SDK and Lab at the same published Git commit; update all pin
references and the lockfile together. The current [snapshot format](src/machine.rs)
is v1, independent of the product version and libretro API v1.

## Check the actual export

Use an absolute path to a trusted development Lab with `conformance` and
`core-info`. The current public Lab pin predates those commands. They execute
native code in process. Run from the project root:

```sh
export RETROFLUX_LAB=/absolute/path/to/retroflux-lab
mise run conformance
# Or inspect a specific trusted host-native release artifact:
python3 -B tools/conformance.py --core /absolute/path/to/retroflux_nes_libretro.dylib
```

Unlike the native fixture tests in `mise run check`, this separate task executes
the compiled library. The default builds a locked release export for this host. The probe generates
an original `.nes` test cartridge in a temporary directory. It requires
software video, stereo samples, save RAM, state continuation, reset and reload.
It uses neutral input and no user data. It checks callback delivery, not
sound quality, reference accuracy or all hardware modes. On success review
`target/info/retroflux_nes_libretro.info` against the
[declarations](libretro/core-info.toml) and the actual build.

## Qualification gates

- Run `mise run release:check` on a clean checkout with authorized local
  inputs. Record the commit, SDK pin, toolchain, lock hashes, conformance,
  frozen replay and lifecycle results; report skips and first differences.
- The manual [export preflight](.github/workflows/export-builds.yml) checks
  architecture and symbols only: Windows x86-64, Linux x86-64, macOS ARM64
  and Android arm64-v8a. It does not upload or publish. Test the same packaged
  binary in Retroflux and RetroArch on each desktop, plus RetroArch on Android.
  Verify controls, audio, geometry, reset, saves and state reload.
- Use `retroflux_nes_libretro` plus `.dll`, `.so` or `.dylib` for desktop
  distribution and `retroflux_nes_libretro_android.so` for Android. Pair with
  reviewed metadata. Include checksums, notices, license and complete
  corresponding source with pinned dependencies and build instructions.
  Require explicit approval before tagging or publishing.

GPL-2.0-only is the intended license, **not a current grant**. Review the
[provenance notes](PLAN.md) and confirm independence from the behavioral
reference before licensing. Do not distribute the FCEUmm reference, the
diagnostic host or its development dependencies as part of the core.
