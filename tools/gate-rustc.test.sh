#!/usr/bin/env bash
set -euo pipefail
scratch="$(bash tools/gate-tmpdir.sh)"
tmp="$(mktemp -d -p "$scratch")"
cleanup() {
  local pid
  for pid in $(jobs -pr); do kill -KILL "$pid" 2>/dev/null || true; done
  wait || true
  rm -rf -- "$tmp"
}
trap cleanup EXIT
export GATE_RUSTC_LOCK="$tmp/lock" RUSTC_WRAPPER="$PWD/tools/gate-rustc.sh"
unset GATE_RUSTC_INNER
# A marker proves the fake compiler actually started. Never rely on just
# sleeping long enough to assume that the competing process ran.
start() {
  local marker="$tmp/$1"; shift
  "$RUSTC_WRAPPER" bash -c 'touch "$0"; exec sleep 30' "$marker" "$@" &
  pid=$!
}
eventually() {
  for ((i=0; i<500; i++)); do
    if "$@"; then return; fi
    sleep 0.01
  done
  echo "timed out: $*" >&2
  exit 1
}
waiting() { ! flock --nonblock "$GATE_RUSTC_LOCK.queue" true; }
stop_holder() {
  kill -KILL "$1"
  local status=0
  wait "$1" 2>/dev/null || status=$?
  [[ $status == 137 ]]
}
start a --crate-name ordinary
a=$pid
start b --crate-name another
b=$pid
eventually test -f "$tmp/a"
eventually test -f "$tmp/b"
start writer clippy-driver rustc --crate-name matrix_server_runtime --test
writer=$pid
eventually waiting
start late --crate-name ordinary
late=$pid
stop_holder "$a"
[[ ! -e "$tmp/writer" && ! -e "$tmp/late" ]]
stop_holder "$b"
eventually test -f "$tmp/writer"
eventually waiting
[[ ! -e "$tmp/late" ]]
stop_holder "$writer"
eventually test -f "$tmp/late"
start store --crate-name matrix_store
store=$pid
eventually waiting
[[ ! -e "$tmp/store" ]]
stop_holder "$late"
eventually test -f "$tmp/store"
stop_holder "$store"

# The inner wrapper sees the original argv and no gate-specific variables.
cat > "$tmp/inner" <<'INNER'
#!/usr/bin/env bash
set -eu
[[ $RUSTC_WRAPPER == "$0" && ! -v GATE_RUSTC_INNER && ! -v GATE_RUSTC_LOCK ]]
[[ $1 == clippy-driver && $2 == rustc && $3 == --crate-name && $4 == matrix_store ]]
exit 42
INNER
chmod +x "$tmp/inner"
status=0
GATE_RUSTC_INNER="$tmp/inner" "$RUSTC_WRAPPER" clippy-driver rustc --crate-name matrix_store || status=$?
[[ $status == 42 ]]
