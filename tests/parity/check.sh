#!/usr/bin/env bash
# In the pinned shell, pass the original dist, assembled candidate and output directory.
set -euo pipefail
export FONTCONFIG_FILE=$MATRIX_VISUAL_FONTS
result=0
bun tests/parity/run.mjs "$1" "$2" "$3" || result=$?
node tests/parity/compare.mjs "$3" "${@:4}"
exit "$result"
