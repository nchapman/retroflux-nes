# NES gameplay verification

The oracle is the stock macOS ARM64 libretro **FCEUmm `(SVN) fb919fb`**
from the [Libretro buildbot](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/).
The nightly URL changes: check the actual binary SHA-256 in
[`retroflux.toml`](../../retroflux.toml) before loading it. All suites use
`fceumm_up_down_allowed=enabled` with other options at the pinned defaults.
The candidate allows opposing directions by default. Lab's `ntsc` mode
sets `retroflux_nes_audio=reference` for all suites, including battery,
instead of the band-limited playback default. No reference core
patches, input offsets or game-specific settings are required.

| Acceptance suite | Inputs | Steps | First case to try |
|---|---|---:|---|
| [ntsc](acceptance/ntsc.json) | 50 model playthroughs, 1,920 steps each | 96,000 | `super-mario-bros` |
| [tas](acceptance/tas.json) | 7 imported TASVideos movies on 6 of those games | 211,776 | `donkey-kong` |
| [shared-nes](acceptance/shared-nes.json) | 100 shared gameplay routes | 307,824 | `super-mario-bros` |

These counts describe frozen coverage, not a pass by the current candidate.
All three require video, audio, AV configuration and termination to match from cold power-on. A
milestone documents observed gameplay; it does not replace comparison.

## Replay offline

Keep trusted paths in `retroflux.local.toml`. Each private workspace under
`.retroflux/gameplay/<suite>/` needs `roms/`, `recordings/` and the frozen
`lock.json`. `roms/` may point to the same private collection. Git stores the
plans and SHA-256 manifests, not the ROMs, movies or locks. Never regenerate
missing inputs in place. No model or credentials are needed for replay.

```sh
mise run lab -- suite list
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite ntsc --case super-mario-bros
mise run lab -- --local retroflux.local.toml suite run --suite tas --case mario-warpless
mise run verify:full
```

After verifying parity, use
`mise run bench:suite -- --suite ntsc --trials 3` to time the candidate export.
With the pinned Lab, append `--paired --verify-first` to require a match
before timing both cores.

To reproduce the reference check independently, set `core` to the trusted
FCEUmm library. Check pins with `doctor` first. For a negative control, add
`--case mario-warpless` to the command below and change only the candidate
option to `disabled`. On this build video and audio first differ at step 198.

```sh
mise run lab -- suite run .retroflux/gameplay/tas/lock.json \
  --reference "$core" --candidate "$core" --candidate-option fceumm_up_down_allowed=enabled
```

## Shared gameplay

`mise run verify` rebuilds the candidate and checks **157 acceptance cases**:
`ntsc` and `tas` plus [**shared-nes**](acceptance/shared-nes.json) (100 reviewed gameplay
routes, 307,824 steps). These are not neutral boots. Earlier parity results
cover only `ntsc` and `tas`. The fast pilot is for triage, not a substitute for the
full gate. Always specify both IDs because case names can repeat:

```sh
mise run build:export &&
  mise run lab -- --local retroflux.local.toml suite run --suite shared-nes --case super-mario-bros
```

Lab exits 0 for a match, 1 for differences and 2 for a blocked run.
Report differences without changing the recordings or pins.

### Restore on a new checkout

Configure trusted paths in `retroflux.local.toml` and set `ROM_LIBRARY` to
an absolute path to the exact cartridge library. From the port root, create
a **new** ignored workspace. Copy the recordings (do not symlink them) and
approved review from the sibling checkout. Only `roms/` is a link.

```sh
(
  set -eu
  src=../retroflux-sdk/regressions/nes
  work=.retroflux/gameplay/shared-nes
  mkdir -p .retroflux/gameplay
  mkdir "$work"
  cp -RL "$src/recordings" "$work/recordings"
  cp "$src/baseline.json" "$work/review.json"
  ln -s "${ROM_LIBRARY:?set the exact library path}" "$work/roms"
  mise run lab -- --local retroflux.local.toml suite freeze --suite shared-nes
)
```

Project freeze enforces the [approved lock digest](acceptance/shared-nes.sha256)
(`--expect-lock-sha256`). If restoration fails, check the inputs and reference
build; never repin or generate replacement trials. Restore the other suites
separately before running `mise run doctor`.

## Imported movies

Use the **emulator replay**, not the encoded video, on each publication.
The [source hashes](acceptance/tas-sources.sha256) cover the uncompressed
original FM2 files. Keep those private as `sources/<publication number>.fm2`
in the `tas` workspace. Check with `shasum -a 256 -c suites/gameplay/acceptance/tas-sources.sha256`.

| Publication | Authors | Steps |
|---|---|---:|
| [Donkey Kong](https://tasvideos.org/1352M) | Phil | 4,127 |
| [Chip 'n Dale: Rescue Rangers](https://tasvideos.org/1816M) | Aglar | 35,721 |
| [DuckTales](https://tasvideos.org/2441M) | Aglar and MESHUGGAH | 25,526 |
| [Tetris, maximum score](https://tasvideos.org/4853M) | r57shell and Archanfel | 10,405 |
| [Castlevania, no subweapons or damage](https://tasvideos.org/6630M) | scrimpeh | 47,985 |
| [Super Mario Bros., minimum presses](https://tasvideos.org/6785M) | OmerAras55 and Brandon | 20,895 |
| [Super Mario Bros., warpless](https://tasvideos.org/3728M) | HappyLee and Mars608 | 67,117 |

These are imports, not model trials. The one-off conversion checked each
FM2 ROM checksum against the local PRG/CHR bytes without the iNES header.
Each input row maps to exactly one `.rfr` step. Controller columns are Right,
Left, Down, Up, Start, Select, B, A. Unused ports and axes are neutral.
An initial reset (3728) or power command (1816, 2441) was represented by
cold startup, retaining the first input row. No later commands or initial
saves were needed. All controller rows were checked against Lab's recording
inspection. No idle tail was added: some victories and credits appear only
if playback continues beyond the final recorded input.

## Battery compatibility

The separate [battery plan](compatibility/battery.json) uses a reviewed
model recording of Kirby’s Adventure (MMC3). Keep the matching archive under
the plan’s logical alias, recording and lock in `.retroflux/gameplay/battery/`.
The original acceptance plans are unchanged. After `mise run build:export`:

```sh
mise run lab -- --local retroflux.local.toml suite run --suite battery
mise run lab -- --local retroflux.local.toml suite saves --suite battery
```

At frame 1,530 Kirby is airborne against the right wall in Vegetable Valley.
The candidate matched all 3,300 frames on video, audio and AV. The first
save change at frame 4 tests initialization. To check later changes, run
`suite transitions` on the explicit lock with `--reference` and `--candidate`,
`--host-owned-saves --replay-memory system,save --checkpoint 690 --checkpoint 1350 --replay-length 1900`.
Both windows exercised save ownership and full restore; cold reload matched
changed RAM. This does not prove a cleared stage or a resumed game file.

## New AI trials

Copy [the NTSC preset](presets/ntsc.json) into a new private directory with
`roms/` and `recordings/` beside it. Set `plan` to the new file. Run a pilot:

```sh
mise run lab -- suite generate "$plan" --reference "$core" --case super-mario-bros \
  --player model --env-file .env
```

Keep service configuration private. If the approved model is unavailable,
stop; never substitute scripts or the offline player. Inspect and watch the
pilot, freeze it and verify reference self-replay before using four concurrent
model workers for the batch. Put menu instructions in the goal. If checkpoint
previews diverge, use Lab `playtest --preview replay` with the same player,
choices, budget and options. Review and label actual gameplay before freezing
new routes. Never move pins just to clear a candidate failure.
