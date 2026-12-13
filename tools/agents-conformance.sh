#!/usr/bin/env bash
# Run from the repository root in nix develop with a closed SQLite backup.
set -euo pipefail
if [[ $# -lt 6 || $1 != --store || $3 != --catalog || $5 != --config ]]; then
    echo 'usage: tools/agents-conformance.sh --store backup.sqlite --catalog copied-catalog-root --config service.toml [provider=machine ...]' >&2
    exit 2
fi
scratch=$(bash tools/gate-tmpdir.sh)
inputs=$(mktemp -d -p "$scratch")
trap 'rm -rf -- "$inputs"' EXIT
[[ -f $2 && ! -e $2-wal && ! -e $2-journal && -d $4 && -f $6 ]]
cp --reflink=auto -- "$2" "$inputs/store.sqlite"
chmod 600 "$inputs/store.sqlite"
cp -- "$6" "$inputs/service.toml"
cp --recursive --reflink=auto -- "$4" "$inputs/catalog"
shift 6
: > "$inputs/pins"
for pin in "$@"; do printf '%s\n' "$pin" >> "$inputs/pins"; done
MATRIX_CONFORMANCE_INPUTS="$inputs" just test-rust-filter --run-ignored only --no-capture copied_store_agents_conformance
