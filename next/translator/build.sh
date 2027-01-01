#!/usr/bin/env bash
# The companion and its stand-in for the provider, as programs for Node.
set -euo pipefail
cd "$(dirname "$0")"
exec 9>.lock
flock 9
key=$(sha256sum package-lock.json)
if [[ ! -f node_modules/.ready || $(cat node_modules/.ready) != "$key" ]]; then
  npm ci --prefer-offline --ignore-scripts --no-audit --no-fund
  echo "$key" >node_modules/.ready
fi
# Node strips no types below node_modules, so tests run from a bundle as well.
rm -rf .test
bun build --target node --outdir .test translator.test.ts fake-openai.ts main.ts >/dev/null
