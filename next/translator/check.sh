#!/usr/bin/env bash
# Types, lint and tests of the companion. No request leaves this host.
set -euo pipefail
cd "$(dirname "$0")"
./build.sh
node_modules/.bin/tsc -p tsconfig.json
../node_modules/.bin/oxlint --disable-nested-config --type-aware --tsconfig tsconfig.json -c ../oxlint.json \
  documents.ts main.ts sdk.ts server.ts settings.ts
node --test .test/translator.test.js
