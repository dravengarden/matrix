#!/usr/bin/env bash
# PAGE=/path/to/assembled-page nix develop -c bash tests/session-choice/select.sh [chromium-phone] [create]
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p node_modules
ln -sfn "${MATRIX_VISUAL_PLAYWRIGHT:?}/playwright" node_modules/playwright
export FONTCONFIG_FILE=${MATRIX_VISUAL_FONTS:-${FONTCONFIG_FILE:?}}
node select.mts "$@"
