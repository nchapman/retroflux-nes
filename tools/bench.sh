#!/bin/sh
# Time the candidate against the pinned reference on a frozen suite, then
# summarize the report. Reports stay under .retroflux/bench, which Git ignores.
#
#   sh tools/bench.sh [SUITE] [TRIALS]     defaults: ntsc 3
#
# Build the release candidate and run `verify --json` into
# .retroflux/bench/verify.json first (see docs/PERFORMANCE.md).
set -eu

suite="${1:-ntsc}"
trials="${2:-3}"
local="retroflux.local.toml"
dir=".retroflux/bench"
mkdir -p "$dir"
report="$dir/$suite-$(date +%Y%m%d-%H%M%S).json"

# Trusted library paths come from the local configuration.
path() {
    sed -n '/^\[paths\]/,/^\[/p' "$local" | sed -n "s/^$1 *= *\"\(.*\)\"/\1/p"
}
reference=$(path reference)
candidate=$(path candidate)
if [ -z "$reference" ] || [ -z "$candidate" ]; then
    echo "reference and candidate paths missing from $local" >&2
    exit 2
fi
workspace=$(sed -n "/^\[suites\.$suite\]/,/^\[/p" retroflux.toml |
    sed -n 's/^workspace *= *"\(.*\)"/\1/p')
lock=".retroflux/$workspace/lock.json"
test -f "$lock" || { echo "no frozen lock at $lock" >&2; exit 2; }

status=0
sh tools/lab.sh --local "$local" suite bench "$lock" \
    --reference "$reference" --candidate "$candidate" \
    --trials "$trials" --json > "$report" 2> "$report.err" || status=$?
grep -v '^\[core INFO\]\|^\[lab\]' "$report.err" >&2 || true
if [ -s "$report" ]; then
    python3 tools/bench-summary.py "$report" --verify "$dir/verify.json"
    echo "report: $report"
fi
exit $status
