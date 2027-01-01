#!/usr/bin/env bash
# As for check.sh, pass the assembled candidate from the pinned shell.
set -euo pipefail
out=${1:?pass an output directory}
page=${2:?pass the assembled page directory}
mkdir -p "$out"
bun tests/parity/scale.mjs "$page" "$out" "${FILTER:-.}"
