#!/usr/bin/env bash
# In the pinned shell, pass the original dist, assembled candidate and output directory.
set -euo pipefail
export FONTCONFIG_FILE=$MATRIX_VISUAL_FONTS
bun tests/parity/run.mjs "$1" "$2" "$3"
python3 tests/parity/compare.py "$3"
