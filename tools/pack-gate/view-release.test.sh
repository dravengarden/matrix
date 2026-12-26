#!/usr/bin/env bash
# Synthetic origin, isolated refs and the preinstalled trusted toolchain.
set -euo pipefail
scratch=$(bash tools/gate-tmpdir.sh)
dir=$(mktemp -d -p "$scratch")
trap 'rm -rf "$dir"' EXIT
runner=$PWD/tools/pack-gate/view-release.sh
tools=$PWD/actors/node_modules
git clone -q --local --no-checkout . "$dir/repo"
cd "$dir/repo"
git remote set-url origin "$PWD"
git update-ref refs/matrix/view-host HEAD
git update-ref refs/heads/main HEAD
mkdir -p actors
ln -s "$tools" actors/node_modules
export GIT_AUTHOR_NAME=test GIT_AUTHOR_EMAIL=test@example.invalid GIT_COMMITTER_NAME=test GIT_COMMITTER_EMAIL=test@example.invalid
base=$(git rev-parse HEAD)
candidate(){
  git read-tree "$base"
  blob=$(git show "$base:$1" | sed 's/narrow machines/choose fewer machines/; $a\ ' | git hash-object -w --stdin)
  git update-index --add --cacheinfo "${2:-100644},$blob,$1"
  git update-ref refs/heads/main "$(git commit-tree "$(git write-tree)" -p "$base" -m test)"
}
for path in src/lib.rs actors/upgrade-overview/{worker.ts,actor.toml,contract.tsp,tests/view.test.ts} actors/pack-example/rules.ts; do
  candidate "$path"
  if bash "$runner" "$(git rev-parse main)" "$(git rev-parse main^{tree})" "$base" >"$dir/out" 2>"$dir/log"; then echo "accepted $path"; exit 1; fi
  grep -q 'outside the view' "$dir/log" || { tail -5 "$dir/log"; exit 1; }
done
candidate actors/upgrade-overview/rules.ts 120000
if bash "$runner" "$(git rev-parse main)" "$(git rev-parse main^{tree})" "$base" >"$dir/out" 2>"$dir/log"; then exit 1; fi
grep -q 'outside the view' "$dir/log"
candidate actors/upgrade-overview/rules.ts
if bash "$runner" "$base" "$(git rev-parse main^{tree})" "$base" >"$dir/out" 2>"$dir/log"; then echo "accepted unreviewed main"; exit 1; fi
grep -q 'approved commit' "$dir/log"
tip=$(git rev-parse main)
tree=$(git rev-parse main^{tree})
for binding in "$base $base" "$tree $tip"; do
  read -r reviewed approved <<< "$binding"
  if bash "$runner" "$tip" "$reviewed" "$approved" >"$dir/out" 2>"$dir/log"; then exit 1; fi
  grep -q 'review tree or approved base changed' "$dir/log"
done
time bash "$runner" "$(git rev-parse main)" "$(git rev-parse main^{tree})" "$base" >"$dir/out" 2>"$dir/log" || { head -14 "$dir/log"; exit 1; }
grep -q 'choose fewer machines' "$dir/out"
grep -q "$(git rev-parse main)" "$dir/out"
tail -3 "$dir/log"
