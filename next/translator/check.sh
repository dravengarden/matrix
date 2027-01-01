#!/usr/bin/env bash
# Types, lint and tests of the companion. No request leaves this host.
set -euo pipefail
cd "$(dirname "$0")"
key=$(sha256sum package-lock.json)
if [[ ! -f node_modules/.ready || $(cat node_modules/.ready) != "$key" ]]; then
  npm ci --prefer-offline --ignore-scripts --no-audit --no-fund
  echo "$key" >node_modules/.ready
fi
node_modules/.bin/tsc -p tsconfig.json
../node_modules/.bin/oxlint --disable-nested-config --type-aware --tsconfig tsconfig.json -c ../oxlint.json \
  documents.ts main.ts server.ts settings.ts
# Node strips no types below node_modules, so tests run from a bundle as well.
rm -rf .test
bun build --target node --outdir .test translator.test.ts fake-openai.ts main.ts >/dev/null
node --test .test/translator.test.js
