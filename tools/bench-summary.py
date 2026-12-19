#!/usr/bin/env python3
"""Summarize a Retroflux Lab `suite bench` report as a text table.

Prints the lock and core identities, the pooled aggregates and one line per
case ranked by the time the candidate spends beyond the reference, so the
most to recover comes first. Pass the `verify --json` report to confirm that
the timed lock and cores are the ones that matched every frozen case.

Usage: python3 tools/bench-summary.py BENCH.json [--verify VERIFY.json] [--sort id]

Times are pooled over all trials like the Lab's own summary; per-trial
differences divide the pooled elapsed time by the trial count.
"""

import argparse
import json
import sys

# NTSC frame rate of the pinned machine (see src/machine.rs).
NTSC_FPS = 1_008_307_711 / 16_777_215


def verified_suites(node, label="suite"):
    """Every `(name, lock, candidate, reference, passed, failed, blocked)` run."""
    found = []
    if isinstance(node, dict):
        if "lock_checksum" in node and "candidate_blake3" in node:
            found.append((node.get("suite", label), node["lock_checksum"],
                          node["candidate_blake3"], node["reference_blake3"],
                          node.get("passed"), node.get("failed"), node.get("blocked")))
        for key, value in node.items():
            found.extend(verified_suites(value, node.get("suite", label) if isinstance(node.get("suite"), str) else label))
    elif isinstance(node, list):
        for value in node:
            found.extend(verified_suites(value, label))
    return found


def short(digest):
    return digest[:12] + "…" if isinstance(digest, str) else "-"


def ms(ns):
    return f"{ns / 1e6:,.1f}"


def fps(summary):
    return f"{summary['fps']:,.0f}" if summary else "-"


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("report", help="JSON from `suite bench --json`")
    parser.add_argument("--verify", help="JSON from `verify --json` to cross-check")
    parser.add_argument(
        "--sort", choices=["time", "id"], default="time", help="case order"
    )
    args = parser.parse_args()
    with open(args.report) as f:
        bench = json.load(f)

    lock = bench["lock_checksum"]
    cores = bench["core_blake3"]
    trials = bench["trials_per_core"]
    print(f"lock {lock}")
    print(
        f"candidate {cores.get('candidate', '-')}  reference "
        f"{cores.get('reference', '-')}  trials per core {trials}"
    )
    if not args.verify:
        print("verified: (no verify report given)")
    else:
        try:
            with open(args.verify) as f:
                verify = json.load(f)
        except (OSError, ValueError) as error:
            print(f"verified: could not read {args.verify} ({error})")
        else:
            runs = [run for run in verified_suites(verify)
                    if (run[1], run[2], run[3]) == (lock, cores.get("candidate"), cores.get("reference"))]
            if runs:
                print("verified: " + "; ".join(
                    f"{name}: {passed} passed, {failed} failed, {blocked} blocked"
                    for name, _, _, _, passed, failed, blocked in runs))
            else:
                print("verified: this lock and these cores are NOT in the verify report")

    sides = [s for s in ("reference", "candidate") if s in bench["aggregate"]]
    aggregate = bench["aggregate"]
    print()
    print("Suite   frames   "
          + "   ".join(f"{s} elapsed   {s} fps" for s in sides))
    frames = aggregate[sides[0]]["frames"] if sides else 0
    indent = " " * 7
    print(f"{indent} {frames:>7}   " + "   ".join(
        f"{ms(aggregate[s]['elapsed_ns']):>12} ms   {fps(aggregate[s]):>7}"
        for s in sides))
    if len(sides) == 2:
        cand, ref = aggregate["candidate"], aggregate["reference"]
        ratio = cand["fps"] / ref["fps"]
        print()
        print(f"candidate runs at {ratio:.2f}x the reference speed and "
              f"{cand['fps'] / NTSC_FPS:.1f}x realtime")

    rows = []
    for case in bench["cases"]:
        summary = case["summary"]
        cand = summary.get("candidate")
        ref = summary.get("reference")
        per_trial = {}
        for side, stat in (("candidate", cand), ("reference", ref)):
            run = [t for t in case["trials"] if t["side"] == side]
            per_trial[side] = stat["elapsed_ns"] / len(run) if stat and run else None
        if per_trial["candidate"] is not None and per_trial["reference"] is not None:
            recover = per_trial["candidate"] - per_trial["reference"]
        else:
            recover = None
        window = (case.get("slowest_window") or {}).get("candidate") or {}
        rows.append((case["id"], case["frames"], cand, ref, recover, window))

    ranked = args.sort == "time" and all(r[4] is not None for r in rows)
    if ranked:
        rows.sort(key=lambda r: r[4], reverse=True)
    print()
    print("Cases ranked by time to recover" if ranked else "Cases")
    header = f"{'case':22} {'frames':>6} {'cand fps':>9} {'ref fps':>8} {'ratio':>6} {'recover ms':>11}  slowest window"
    print(header)
    for case_id, frames, cand, ref, recover, window in rows:
        ratio = f"{cand['fps'] / ref['fps']:.2f}" if cand and ref else "-"
        recover_ms = f"{recover / 1e6:,.1f}" if recover is not None else "-"
        slow = (f"frame {window['from_frame']} ({window['frames']} frames, "
                f"{ms(window['median_total_ns'])} ms)" if window else "-")
        print(f"{case_id:22} {frames:>6} {fps(cand):>9} {fps(ref):>8} {ratio:>6} "
              f"{recover_ms:>11}  {slow}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
