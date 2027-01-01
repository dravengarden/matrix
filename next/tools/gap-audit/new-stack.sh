#!/usr/bin/env bash
# new-stack.sh OFFERS.json KINDS.jsonl PAGE STATE
# The real service of the new system with the scripted Machine of tests/slow-line.
# HOST_TEST, SERVICE, SESSION_FIXTURE and CADDY are named as in tests/slow-line/README.md.
# Run it with isolated.sh. It writes STATE/up and ends when STATE/stop appears.
set -euo pipefail
: "${HOST_TEST:?}" "${SERVICE:?}" "${SESSION_FIXTURE:?}" "${CADDY:?}"
export SLOW_OFFERS=$1 SLOW_KINDS=$2 SLOW_PAGE=$3 SLOW_SERVICE=$SERVICE
state=$4; mkdir -p "$state"; state=$(realpath "$state")
export SLOW_ROOT=$state/root HOME=$state/home TMPDIR=$state/home XDG_DATA_HOME=$state/home XDG_CONFIG_HOME=$state/home
mkdir -p "$HOME"
SLOW_SESSIONS=${SLOW_SESSIONS:-4} SLOW_PROMPTS=${SLOW_PROMPTS:-2} "$HOST_TEST" --ignored --exact websocket::slow_guest::seed --nocapture >"$state/seed.log" 2>&1
if [[ ${ROWS:-} ]]; then python3 -B "$ROWS" "$(find "$SLOW_ROOT" -name ledger.sqlite | head -1)"; fi
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=fixture \
  -addext 'subjectAltName=DNS:service.invalid' -keyout "$state/key.pem" -out "$state/cert.pem" 2>/dev/null
cat >"$state/Caddyfile" <<C
{
 admin off
 auto_https off
}
https://service.invalid {
 bind 127.0.0.2
 tls $state/cert.pem $state/key.pem
 reverse_proxy 127.0.0.1:8081 {
  flush_interval -1
 }
}
C
SLOW_RESUME=${SLOW_RESUME:-} "$HOST_TEST" --ignored --exact websocket::slow_guest::serve --nocapture >"$state/serve.log" 2>&1 & guest=$!
"$CADDY" run --adapter caddyfile --config "$state/Caddyfile" >"$state/edge.log" 2>&1 & edge=$!
trap 'kill $edge $guest 2>/dev/null || true' EXIT
for _ in $(seq 600); do test -e "$SLOW_ROOT/ready" && break; kill -0 $guest; sleep 0.1; done
touch "$state/up"
until test -e "$state/stop"; do sleep 0.5; done
touch "$SLOW_ROOT/stop"; wait $guest || true
