#!/usr/bin/env bash
# Embedded in the installed signer. Its service owns this clone, the full-gate
# host ref, origin and preinstalled tools. No source from the caller's checkout.
set -euo pipefail
umask 077
export GIT_NO_REPLACE_OBJECTS=1 GIT_TERMINAL_PROMPT=0
base=$(git rev-parse --verify 'refs/matrix/view-host^{commit}')
git fetch -q --no-tags origin refs/heads/main
tip=$(git rev-parse --verify 'FETCH_HEAD^{commit}')
if [[ $# != 3 || $1 != "$tip" ]]; then
  echo "main does not match the approved commit" >&2
  exit 41
fi
if [[ "$2" != "$(git rev-parse --verify "$tip^{tree}")" || "$3" != "$base" ]]; then
  echo "review tree or approved base changed" >&2
  exit 42
fi
git merge-base --is-ancestor "$base" "$tip" || exit 42
work=$(mktemp -d -p "${TMPDIR:?}")
trap 'rm -rf "$work"' EXIT
git diff-tree -r --raw -z --no-renames "$base" "$tip" > "$work/changes"
while IFS= read -r -d '' change; do
  IFS= read -r -d '' path
  case "$path" in
    actors/upgrade-overview/rules.ts|actors/upgrade-overview/plugins.ts)
      if [[ $change == ':100644 100644 '*" M" ]]; then continue; fi ;;
  esac
  echo "change outside the view rule set" >&2
  exit 43
done < "$work/changes"
mkdir "$work/source"
git archive "$tip" actors contract contracts tools components/evals-stats/oracle/vectors.json justfile bunfig.toml package.json | tar -xC "$work/source"
# Archive attributes must never transform the bytes the reviewer read.
for rule in actors/upgrade-overview/{rules,plugins}.ts; do
  test "$(git hash-object --no-filters "$work/source/$rule")" = "$(git rev-parse --verify "$tip:$rule")"
done
mkdir -p "$work/source"/{actors/node_modules,contract/node_modules,target}
# Tests may run arbitrary code. No network, checkout writes, secrets, shared
# target, inherited environment or writable files survive a sandbox.
if [[ -z ${NIX_LD:-} && -n ${NIX_CC:-} && -r $NIX_CC/nix-support/dynamic-linker ]]; then
  NIX_LD=$(<"$NIX_CC/nix-support/dynamic-linker")
fi
if [[ -z ${NIX_LD:-} || ! -x $NIX_LD ]]; then
  echo "view build requires NIX_LD or a dev shell with NIX_CC/nix-support/dynamic-linker" >&2
  exit 1
fi
run() {
  timeout 30s bwrap --die-with-parent --new-session --unshare-all --clearenv \
    --setenv PATH "$PATH" --setenv HOME /tmp --setenv TMPDIR /tmp \
    --symlink "$(realpath "$NIX_LD")" /lib64/ld-linux-x86-64.so.2 --setenv LD_LIBRARY_PATH "$(realpath "$(dirname "$NIX_LD")")" \
    --ro-bind /nix/store /nix/store --dev /dev --proc /proc --tmpfs /tmp \
    --symlink "$(command -v bash)" /bin/sh --symlink "$(command -v env)" /usr/bin/env \
    --ro-bind "$work/source" /src --chdir /src --tmpfs /src/target \
    --tmpfs /src/contract/node_modules \
    --ro-bind "$(realpath actors/node_modules)" /src/actors/node_modules \
    bash -ec "$1" </dev/null
}
run 'just check-actors actors/upgrade-overview' >"$work/gate" || { cat "$work/gate" >&2; exit 44; }
tail -1 "$work/gate"
# A fresh builder only parses and bundles the approved tree. It never imports
# the worker. The Rust signer compares the resulting bytes to the gate digest.
run 'ln -s ../../actors/node_modules/@typespec contract/node_modules/@typespec
bun -e '\''import {build} from "./tools/pack-gate/build.ts";
const result=await build("actors/upgrade-overview","local");
process.stdout.write(result.artifact);'\''' >"$work/artifact" 2>/dev/null || exit 45
test "$tip" = "$(git ls-remote --exit-code origin refs/heads/main | cut -f1)" || exit 41
echo "$tip"
cat "$work/artifact"
