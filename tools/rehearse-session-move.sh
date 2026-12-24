#!/usr/bin/env bash
# Move every session of a private copy of a Store to its actor and back, and
# compare every row: rehearse-session-move.sh <store.sqlite3> <test binary>
#
# The Store is only read. The copy is in a directory that only this user can
# read, and it is deleted at the end, also after a failure. The report has
# counts, durations and reasons, and nothing of what a session says. Whatever
# else the test prints stays in the directory and is deleted with it.
#
# The test binary is that of matrix-server-runtime. It has no Machine, no agent
# and no network here, and it sends nothing.
set -euo pipefail
(($# == 2)) || { echo "usage: rehearse-session-move.sh <store.sqlite3> <test binary>" >&2; exit 2; }
store="$(realpath -- "$1")" binary="$(realpath -- "$2")"
[[ "$store" != *[\'?#%]* ]] || { echo "the path of the Store has a character that a URI needs" >&2; exit 2; }
umask 077
dir="$(mktemp -d -p "${TMPDIR:?}" session-move.XXXXXX)"
trap 'rm -rf -- "$dir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
size() { stat -c %s -- "$1"; }
free=$(($(df --output=avail -B1 "$dir" | tail -1)))
((free > 3 * $(size "$store"))) || { echo "not enough room for the copy" >&2; exit 1; }

started=$SECONDS
# All pages in one step: a Store in use would make a copy in parts start again
# with every write.
python3 -I - "$store" "$dir/main.sqlite" 2>"$dir/copy.log" <<'PY' || { echo "the copy failed" >&2; exit 1; }
import sqlite3, sys
source = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True, timeout=20)
target = sqlite3.connect(sys.argv[2])
source.backup(target, pages=-1)
target.close()
source.close()
PY
echo "copied in $((SECONDS - started)) s"

test=every_session_of_a_store_goes_out_and_in_again
status=0
run=(env -i "HOME=$dir" "TMPDIR=$dir" "MATRIX_REHEARSAL_DIR=$dir" RUST_LOG=off
  "$binary" "server::session_actor::import::rehearsal::$test" --exact --nocapture)
if command -v bwrap >/dev/null; then
  run=(bwrap --unshare-net --unshare-pid --die-with-parent --ro-bind / / --tmpfs /var/lib --tmpfs /home --tmpfs /run --bind "$dir" "$dir"
    --dev /dev --proc /proc "${run[@]}")
else
  echo "bwrap is missing, so the network would be open" >&2
  exit 1
fi
"${run[@]}" >"$dir/test.log" 2>&1 || status=$?
# Only the report, and of it only lines with a known form.
sed -n '/^{$/,/^}$/p' "$dir/test.log" | grep -E '^[{}]$|^ *"[a-z_]+": ([0-9]+|\{\}?),?$|^ *\},?$' || true
grep -Eq '^test result: ok. 1 passed' "$dir/test.log" || status=1
((status == 0)) && echo "the rehearsal passed" || echo "the rehearsal failed" >&2
exit "$((status != 0))"
