#!/usr/bin/env bash
# tests.sh REV BASE LOGS LIVE [full]: test exactly this commit, beside the package build. The quick tests that the changes since
# BASE reach, by the selection of main (next/overlay/related), then all tests of workspace crates that need the staged Pack when native
# code or the Pack changed: they take 90 s together, so none is chosen. LIVE: the local copy of the release that runs, for the tests
# of the way back. full: also every native test and the kills at each commit, for the careful lane.
set -euo pipefail
here=$(dirname "$(readlink -f "$0")")
source "$here/rollback-fixture.sh"
rev=$1 base=$2 logs=$3 live=$4 full=${5:-}
home=/srv/storage/fast0/agent/worktrees/matrix/release-tests work=$home/work   # one checkout that stays, so its builds stay warm
mkdir -p "$home" "$logs"
exec 9>"$home/lock"
flock 9
git fetch -q origin main
git cat-file -e "$rev^{commit}" && git merge-base --is-ancestor "$base" "$rev"
git -C "$work" rev-parse -q --verify HEAD >/dev/null 2>&1 || { git worktree prune; git worktree add -q --force --detach "$work" "$rev"; }
git -C "$work" reset -q --hard
git -C "$work" clean -fdq
git -C "$work" checkout -q --detach "$rev"
tool=$(mktemp -d -p "${TMPDIR:?}")
trap 'rm -rf "$tool"' EXIT
# The selection of the newest main that the commit contains. A later one can call tools the commit does not have.
chosen=
while read -r land _ composed _; do
  if [[ $composed ]] && git merge-base --is-ancestor "$composed" "$rev"; then chosen=$land; break; fi
done < <(git rev-list --first-parent --parents -n 1000 origin/main)
[[ $chosen ]] || { echo "no landed main is contained in $rev"; exit 1; }
echo "tests chosen by main $chosen"
git archive "$chosen" next/overlay | tar -x -C "$tool"
# The shell of the tested commit. The Pack needs a Rust with the Wasm target, which that shell does not hold.
export WASM_TOOLCHAIN=/nix/store/2yhb985pk1li9ixgd26kcybcj95m33is-rust-minimal-1.99.1
# The full regression runs only for a named candidate, while the lock above is held. See tools/native.py.
export NEXT_CANDIDATE; NEXT_CANDIDATE=$(git rev-parse "$rev^{commit}")
# Each shell nests a folder in TMPDIR, and sockets need short paths.
short=$(mktemp -d -p /srv/storage/fast0/agent/tmp t.XXXX)
trap 'rm -rf "$tool" "$short"' EXIT
# What goes live is built by LLVM, so its tests are too. An older commit has no other way.
llvm=()
[[ ! -x $work/next/tools/with-llvm ]] || llvm=("$work/next/tools/with-llvm")
shell() { nix develop "git+file://$work?rev=$rev&allRefs=1" -c env TMPDIR="$short" "${llvm[@]}" "$@" 9>&-; }
shell bash "$tool/next/overlay/related" "$work" "$base" "$logs"
cd "$work/next"
native() { git diff --name-only --no-renames "$base" "$rev" | grep -E '^next/(crates|contract|packs|Cargo\.|tools/staged-filter)|^components/config/|^(rust-toolchain|flake\.|\.cargo/)' >/dev/null; }
if [[ $full ]] || native; then
  parts=$(git rev-parse "$rev^{tree}")
  export SESSION_FIXTURE=$home/session-$parts
  if [[ ! -d $SESSION_FIXTURE ]]; then
    find "$home" -maxdepth 1 -name 'session-*' -mtime +3 -exec rm -rf {} +
    # Its stable Cargo refuses the name of a code generator, and has only LLVM.
    wasm=$(shell env -u CARGO_PROFILE_DEV_CODEGEN_BACKEND bash crates/session-core/build-wasm.sh | tail -1)
    [[ -s $wasm ]]
    shell bash packs/session/stage.sh "$wasm" "$SESSION_FIXTURE.new"
    mv "$SESSION_FIXTURE.new" "$SESSION_FIXTURE"
  fi
  export ROLLBACK_SERVICE=$live/package/bin/service MATRIX_NEXT_FILES=$live/package/bin/matrix-next-files
  rollback_fixture "$live/installation" "$short"
  shell nice python3 -B "$here/../tools/native.py" staged "$base"
fi
if [[ $full ]]; then
  shell nice python3 -B "$here/../tools/native.py" full "$base"
  # It builds a copy without .cargo/config.toml, where the setting is refused and LLVM is the default.
  shell nice env -u CARGO_PROFILE_DEV_CODEGEN_BACKEND python3 crates/service/test-kills.py
fi
if [[ $(git -C "$work" rev-parse HEAD) != "$rev" ]] || ! git -C "$work" diff --quiet HEAD; then echo "the checkout changed while it was tested"; exit 1; fi
echo "GREEN $rev"
