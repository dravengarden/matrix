#!/usr/bin/env bash
# stand.sh OUT SCRIPT.mts [ARGUMENTS]: SCRIPT against the real service, a scripted Machine and the built page, without network.
# PAGE, HOST_TEST, SERVICE, SESSION_FIXTURE and CADDY as in tests/slow-line/README.md. ROWS: a program that adds to the seeded ledger.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
: "${PAGE:?}" "${MATRIX_VISUAL_PLAYWRIGHT:?}"
mkdir -p "$1"; export OUT; OUT=$(realpath "$1"); shift
export FONTCONFIG_FILE=${MATRIX_VISUAL_FONTS:-${FONTCONFIG_FILE:-}} HERE=$here
state=$(mktemp -d -p "${STAND_TMP:-/srv/storage/fast0/agent/tmp}" g.XXXX); export STATE=$state
trap 'chmod -R u+w "$state"; rm -rf "$state"' EXIT
printf '127.0.0.2 service.invalid\n127.0.0.1 localhost\n' >"$state/hosts"
: >"$state/kinds"
bash "$here/isolated.sh" bash -euc '
  mount --bind "$STATE/hosts" "$(realpath /etc/hosts)"
  for d in /run/nscd /var/run/nscd; do if test -d "$d"; then mount -t tmpfs none "$d"; fi; done
  bash "$HERE/new-stack.sh" "${OFFERS:-$HERE/../../../tests/slow-line/offers.json}" "$STATE/kinds" "$PAGE" "$STATE/run" >"$OUT/stack.log" 2>&1 & stack=$!
  for _ in $(seq 900); do test -e "$STATE/run/up" && break; kill -0 $stack || { tail -n 20 "$OUT/stack.log" "$STATE"/run/*.log; exit 1; }; sleep 0.1; done
  code=0; node "$@" || code=$?
  cp "$STATE"/run/*.log "$OUT"; touch "$STATE/run/stop"; wait $stack || true; exit $code' stand "$@"
