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
  [the policy](../deny.toml) on lockfile changes. Cargo-deny excludes unpublished packages
  from its license check. The [export check](../tools/audit_export.py) also
  reviews exact license expressions for the locked normal/build dependencies
  on all targets, including the SDK. It does not clear the core's own sources,
  native libraries or binary distribution rights.

Install both tools before `mise run release:check`, which also needs trusted
private inputs. A public check cannot establish frozen gameplay parity.

## Inspect register accesses during frozen gameplay

From this checkout with private [acceptance inputs](../suites/gameplay/README.md):

```sh
umask 077
mkdir -p target
mise run coverage:registers > target/registers.json
jq '.routes[] | {suite, id, frames, addresses: (.registers | length)}' target/registers.json
jq '.io.registers[] | select(.writes.count > 0 and .reads.count == 0)' target/registers.json
```

Pinned Lab verifies the complete group and pipes the private workload to
the [native runner](../examples/registers.rs). It rechecks input identities
and plays every step from a fresh load using SDK defaults. No reference,
new recordings, external saves or decision server. Keep reports private:
they include case and input identities. Use only successful output. The
runner rejects incomplete rosters, option overrides, workloads over 256 KiB
and groups over 500,000 steps. Use trusted, immutable files: the runner
preflights file sizes (64 MiB each) and limits ROMs to 64 MiB. Lab's ZIP
and recording readers reopen paths; don't modify inputs during verification
or replay.

PPU mirrors in `$2000–$3fff` fold to `$2000–$2007`; CPU I/O uses
`$4000–$4017`. Includes modeled dummy reads, both read-modify-write
stores and OAM DMA source reads in range and writes to `$2004`. During
capture, status polling and RAM-to-OAM transfers take the individual bus
paths instead of folding the reads or writes. Excludes instruction bytes,
renderer traffic, cartridge registers and internal updates. The acceptance
group includes both the NTSC and TAS suites.

In `retroflux-nes.register-coverage.v1`, each route lists sorted numeric
addresses. `io.registers` combines all routes. Each direction has a `count`
and byte masks `seen_zero` and `seen_one` (bits observed clear or set at
least once). Reads include open bus; writes include ignored values. Missing
rows mean unobserved, not unused. These candidate-only observations prove
neither device effects nor reference parity. They do not affect the Rust
line coverage gate. The `registers` feature is off in ordinary builds.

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
