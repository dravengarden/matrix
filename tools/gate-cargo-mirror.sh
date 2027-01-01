#!/usr/bin/env bash
# A Fleet job starts with an empty Cargo home and downloads every crate again.
# From crates.io that took from 85 seconds to over ten minutes, and broke
# gates. The host's package mirror, which npm uses already, serves crates too
# and compares each with the checksum of crates.io. Cargo cannot be told by an
# environment variable, so this writes the configuration of the job's own home.
# Crates then lie in another directory, whose name ends up in binaries: only
# the gate does this, never a release build.
set -euo pipefail
[[ "$(pwd -P)/" == "${GATE_JOB_ROOT:-/run/fleet-job}"/* ]] || exit 0
config="${CARGO_HOME:-$HOME/.cargo}/config.toml"
[[ ! -e $config && ! -e ${config%.toml} ]] || exit 0
npm="${NPM_CONFIG_REGISTRY:-}"
[[ $npm =~ ^(http://127\.0\.0\.1:[0-9]+)/npm/$ ]] || exit 0
index="${BASH_REMATCH[1]}/cargo/index/"
if ! curl -fsS --max-time 10 -o /dev/null "${index}config.json"; then
  echo "gate: no crates from the host's mirror, using crates.io"
  exit 0
fi
mkdir -p "${config%/*}"
printf '[source.crates-io]\nreplace-with = "host-mirror"\n\n[source.host-mirror]\nregistry = "sparse+%s"\n' "$index" >"$config"
echo "gate: crates come from the host's mirror"
