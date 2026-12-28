#!/usr/bin/env bash
# In the pinned shell, pass the original dist, assembled candidate and output directory.
set -euo pipefail
export FONTCONFIG_FILE=$MATRIX_VISUAL_FONTS
result=0
bun tests/parity/run.mjs "$1" "$2" "$3" || result=$?
python3 tests/parity/compare.py "$3"
exit "$result"
