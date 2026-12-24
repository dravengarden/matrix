#!/usr/bin/env bash
# Move every session of a private copy of a Store to its actor and back, and
# compare every row: rehearse-session-move.sh <store.sqlite3> <Home directory> <test binary>
#
# The Home has the transcripts that moved before. With - for it, their sessions
# are left out, and the report says how many.
#
# The Store and the Home are only read. The copy is in a directory that only this user can
# read, and it is deleted at the end, also after a failure or a signal. What a killed run
# left behind is deleted by the next one. The report has
# counts, durations and reasons, and nothing of what a session says. Whatever
# else the test prints stays in the directory and is deleted with it.
#
# The test binary is that of matrix-server-runtime. It has no Machine, no agent
# and no network here, and it sends nothing.
set -euo pipefail
(($# == 3)) || { echo "usage: rehearse-session-move.sh <store.sqlite3> <Home directory or -> <test binary>" >&2; exit 2; }
store="$(realpath -e -- "$1")" binary="$(realpath -e -- "$3")" home=
[[ "$2" == - ]] || home="$(realpath -e -- "$2")"
[[ "$store$home" != *[\'?#%]* ]] || { echo "a path has a character that a URI needs" >&2; exit 2; }
umask 077
# Whoever works in a directory holds its lock, also after this script was killed.
for old in "${TMPDIR:?}"/session-move.*; do
  [[ -d "$old" && ! -L "$old" && -O "$old" ]] || continue
  if [[ -e "$old/lock" ]]; then
    # A step of a killed run may still end. No copy stays without a word.
    flock -w 60 "$old/lock" rm -rf -- "$old" || { echo "another run is at work" >&2; exit 1; }
  else
    # One that began just now has no lock yet.
    [[ -n "$(find "$old" -maxdepth 0 -mmin +10)" ]] || continue
    rm -rf -- "$old"
  fi
  echo "deleted what an earlier run left behind"
done
dir="$(mktemp -d -p "$TMPDIR" session-move.XXXXXX)"
child=
# Bash runs a trap only after a child in the foreground. So all that takes time is
# in the background, and ends before the copy goes.
finish() {
  trap '' INT TERM HUP
  if [[ -n "$child" ]]; then
    kill -TERM "$child" 2>/dev/null || true
    wait "$child" 2>/dev/null || true
  fi
  rm -rf -- "$dir" || { sleep 1; rm -rf -- "$dir"; }
}
trap finish EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
exec 9>"$dir/lock"
flock -n 9
# With what is only in the log of the database yet. A part that is missing counts nothing.
size() { { du -cb -- "$@" 2>/dev/null || true; } | tail -1 | cut -f1; }
need=$(size "$store" "$store-wal")
[[ -z "$home" ]] || need=$((need + $(size "$home/home.sqlite3" "$home/home.sqlite3-wal" "$home/objects" "$home/packs")))
free=$(($(df --output=avail -B1 "$dir" | tail -1)))
((free > 3 * need)) || { echo "not enough room for the copy" >&2; exit 1; }

# Wait for the job that was just started.
ended() {
  local status=0
  child=$!
  wait "$child" || status=$?
  child=
  return "$status"
}

# All pages in one step: a Store in use would make a copy in parts start again
# with every write.
copy() {
  python3 -I - "$1" "$2" 2>>"$dir/copy.log" <<'PY' &
import sqlite3, sys
source = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True, timeout=20)
target = sqlite3.connect(sys.argv[2])
source.backup(target, pages=-1)
target.close()
source.close()
PY
  ended || { echo "the copy failed" >&2; exit 1; }
}
started=$SECONDS
copy "$store" "$dir/main.sqlite"
if [[ -n "$home" ]]; then
  mkdir "$dir/ledger"
  copy "$home/home.sqlite3" "$dir/ledger/home.sqlite3"
  # What the ledger only names. Nothing changes a file there.
  for part in objects packs; do
    [[ -d "$home/$part" ]] || continue
    cp -r -- "$home/$part" "$dir/ledger/$part" 2>>"$dir/copy.log" &
    ended || { echo "the copy failed" >&2; exit 1; }
  done
fi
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
"${run[@]}" >"$dir/test.log" 2>&1 &
ended || status=$?
# Only the report, and of it only lines with a known form.
sed -n '/^{$/,/^}$/p' "$dir/test.log" | grep -E '^[{}]$|^ *"[a-z_]+": ([0-9]+|\{\}?),?$|^ *\},?$' || true
grep -Eq '^test result: ok. 1 passed' "$dir/test.log" || status=1
((status == 0)) && echo "the rehearsal passed" || echo "the rehearsal failed" >&2
exit "$((status != 0))"
