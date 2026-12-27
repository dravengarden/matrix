#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
link=gui/test/node_modules/playwright
mkdir -p gui/test/node_modules
if [[ ! -e "$link" ]]; then
  ln -s "${MATRIX_VISUAL_PLAYWRIGHT:?}/playwright" "$link"
  trap 'unlink "$link"' EXIT
fi
[[ "$link" -ef "$MATRIX_VISUAL_PLAYWRIGHT/playwright" ]]
export FONTCONFIG_FILE=${MATRIX_VISUAL_FONTS:-${FONTCONFIG_FILE:?}}
node_modules/.bin/tsc -p gui/test
node_modules/.bin/oxlint --disable-nested-config --type-aware --tsconfig gui/test/tsconfig.json -c oxlint.json gui/test/*.mts
node gui/test/accept.mts "$@"
