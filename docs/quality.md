# Checking retroflux-nes

The SDK adapter in `src/lib.rs` maps `src/options.rs` onto the machine in
`src/machine.rs`. Start there for bus timing and CPU stalls. Despite its name,
`src/board.rs` owns the cartridge and mapper dispatch, not the CPU scheduler.
`src/rom.rs` parses images; `src/snapshot.rs` handles state encoding.
Keep host battery bytes separate from volatile mapper RAM. The NROM benchmark
enables background and sprites while incrementing zero-page RAM.

## Public checks

Start with `mise run check`. The two lint reviews, `mise run lint:strict`
and `mise run lint:complexity`, are advisory. Inspect panic paths and large
functions in context. Explain surprising timing constants with a regression
test. For a fast path, compare against simple execution both inside its safe
window and at the first event that must stop it.

- `mise run coverage` requires at least 90% total native line coverage from
  library and integration tests with default features. CI installs `cargo-llvm-cov` 0.9.1 and
  `mise exec -- rustup component add llvm-tools-preview`. Inline tests
  contribute to the total. Look for missed branches in image validation,
  restore and device scheduling, not a target percentage.
- `mise run audit` needs `cargo-deny` (tested with 0.22.3) and current
  RustSec data. It checks advisories, licenses, duplicate versions and
  sources, including development dependencies. Inspect warnings and review
  [the policy](../deny.toml) on lockfile changes. The license check excludes
  unpublished packages, including this workspace and the pinned SDK. Review
  those manually and resolve distribution rights separately.

Install both tools before `mise run release:check`, which also needs trusted
private inputs. A public check cannot establish frozen gameplay parity.

## Comparing throughput

From the root of a trusted Git checkout with a committed lockfile:

```sh
mise run bench:compare -- HEAD --pairs 4
```

This executes both revisions. Use Python 3, Git and tar on an idle machine.
The [driver](../tools/bench_compare.py) builds the same current
[probe](../examples/bench.rs) against the selected commit and worktree
in separate release directories. It alternates order and reports the median
paired change (negative is faster). Each process warms up for 30 steps and
times 600 more, including SDK recording but excluding checksum work.
It refuses a comparison if step counts or per-run checksums of the displayed
frames, AV modes and audio differ. The checksum is local to the toolchain,
not a frozen digest or a check of internal state. Use `bench:suite` on
authorized, verified routes for gameplay timing.
