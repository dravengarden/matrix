#!/usr/bin/env bash
# Bundle an approved adapter with the target service's wire decoders.
set -euo pipefail
test "$#" = 2 || { echo "usage: adapter.sh GUI_DIRECTORY OUTPUT.js" >&2; exit 2; }
next=$(cd "$(dirname "$0")/.." && pwd)
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/crates/service/account" "$stage/crates/push" "$stage/contract"
mkdir -p "$stage/crates/signin"
cp "$next"/crates/signin/contract.generated.ts "$stage/crates/signin/"
cp -R "$1" "$stage/gui"
# Take the matching shell guard from the same checkout as the adapter.
if [[ -f "$1/../install/prompt-guard.ts" ]]; then
  mkdir -p "$stage/install"
  if [[ -f "$1/../install/claude-guard.ts" ]]; then
    cp "$1/../install/claude-guard.ts" "$stage/install/"
  fi
  cp "$1/../install/prompt-guard.ts" "$stage/install/"
  if [[ -f "$1/../install/login-guard.ts" ]]; then
    cp "$1/../install/login-guard.ts" "$stage/install/"
  fi
  if [[ -f "$1/../install/phone-guard.ts" ]]; then
    cp "$1/../install/phone-guard.ts" "$stage/install/"
  fi
  if [[ -f "$1/../install/machines-navigation.ts" ]]; then
    cp "$1/../install/machines-navigation.ts" "$stage/install/"
  fi
  if [[ -f "$1/../install/find-guard.ts" ]]; then
    cp "$1/../install/find-guard.ts" "$stage/install/"
  fi
  if [[ -f "$1/../install/session-menu-guard.ts" ]]; then
    cp "$1/../install/session-menu-guard.ts" "$stage/install/"
  fi
fi
cp "$next"/contract/{*generated,strict-json}.ts "$stage/contract/"
cp "$next"/crates/service/*generated.ts "$stage/crates/service/"
cp "$next"/crates/service/account/{*generated.ts,sign-in.json} "$stage/crates/service/account/"
mkdir -p "$stage/crates/service/preferences"
cp "$next"/crates/service/preferences/*generated.ts "$stage/crates/service/preferences/"
cp "$next"/crates/push/*generated.ts "$stage/crates/push/"
mkdir -p "$stage/crates/timings"
cp "$next"/crates/timings/*generated.ts "$stage/crates/timings/"
output=$(realpath -m "$2")
(cd "$stage" && bun build gui/install.ts --target browser --format iife --minify --outfile "$output")
