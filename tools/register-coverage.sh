#!/usr/bin/env bash
# Keep the verified workload (including absolute paths) out of logs and files.
set -euo pipefail
if (( $# )); then
    echo 'Usage: mise run coverage:registers (full acceptance group, no filters)' >&2
    exit 2
fi
sh tools/lab.sh suite workload --json |
    cargo run --release --locked --features registers --example registers
