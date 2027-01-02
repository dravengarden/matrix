#!/usr/bin/env bash
# stand.sh LEDGER PAGE OUT [measure arguments]. See README.md.
# HOST_TEST is the test binary `host` of the service, SERVICE the service to measure,
# CADDY an edge. Everything runs in network namespaces of its own without root.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
export LEDGER=$(realpath "$1") PAGE=$(realpath "$2") OUT=$3
shift 3
mkdir -p "$OUT"; OUT=$(realpath "$OUT")
: "${HOST_TEST:?}" "${SERVICE:?}" "${CADDY:?}" "${MATRIX_VISUAL_PLAYWRIGHT:?}"
export HERE=$here STAND=$(mktemp -d)
trap 'chmod -R u+w "$STAND"; rm -rf "$STAND"' EXIT
mkdir -p "$here/node_modules"
ln -sfn "$MATRIX_VISUAL_PLAYWRIGHT/playwright" "$here/node_modules/playwright"
export FONTCONFIG_FILE=${MATRIX_VISUAL_FONTS:-${FONTCONFIG_FILE:-}}
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=slow \
  -addext 'subjectAltName=DNS:service.invalid,DNS:files.slow.test' \
  -keyout "$STAND/key.pem" -out "$STAND/cert.pem" 2>/dev/null
SPKI=$(openssl x509 -in "$STAND/cert.pem" -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | base64)
export SPKI
# The paths inside the ledger's configuration name the directory it was made in.
cp -r --reflink=auto "$LEDGER" "$STAND/root"
sed -i "s#$(cat "$LEDGER/made-at" 2>/dev/null || echo "$LEDGER")#$STAND/root#g" "$STAND/root/settings.json" "$STAND/root/machine"
printf '10.9.1.1 service.invalid\n10.9.2.1 files.slow.test\n127.0.0.1 localhost\n' >"$STAND/hosts"
exec 3>&1
# A Google worker needs the network rule from the Nix store, whose owner has
# no name in there. That service runs out here, behind a socket.
if test "${SLOW_PROVIDER:-codex}" = antigravity; then
  : "${SOCAT:?}"
  export SLOW_LISTEN=127.0.0.1:${SLOW_PORT:-18081}
  SLOW_ROOT=$STAND/root SLOW_SERVICE=$SERVICE SLOW_PAGE=$PAGE \
    "$HOST_TEST" --ignored --exact websocket::slow_guest::serve --nocapture >"$OUT/service.log" 2>&1 &
  "$SOCAT" "UNIX-LISTEN:$STAND/line,fork" "TCP:$SLOW_LISTEN" & bridge=$!
  trap 'kill "$bridge" 2>/dev/null || true; touch "$STAND/root/stop"; wait || true; chmod -R u+w "$STAND"; rm -rf "$STAND"' EXIT
fi
unshare -Urnm --kill-child bash -c '
  set -euo pipefail
  trap "kill \$(jobs -p) 2>/dev/null || true" EXIT
  mount --bind "$STAND/hosts" "$(realpath /etc/hosts)"
  test -d /run/nscd && mount -t tmpfs none /run/nscd
  test -d /var/run/nscd && mount -t tmpfs none /var/run/nscd || true
  unshare -n sleep infinity & far=$!
  until test "$(readlink /proc/$far/ns/net)" != "$(readlink /proc/$$/ns/net)"; do sleep 0.05; done
  there() { nsenter -t "$far" -n "$@"; }
  ip link set dev lo up; there ip link set dev lo up
  for n in 1 2; do
    ip link add name s$n type veth peer name c$n
    ip link set dev c$n netns "$far"
    # An IPv6 address that arrives later makes Chromium drop a load that runs.
    ip link set dev s$n addrgenmode none; there ip link set dev c$n addrgenmode none
    ip addr add 10.9.$n.1/24 dev s$n; ip link set dev s$n mtu 1280 up
    there ip addr add 10.9.$n.2/24 dev c$n; there ip link set dev c$n mtu 1280 up
    # Segments of the size the line carries, or a loss would take 64 KB at once.
    for k in tso gso gro; do ethtool -K s$n $k off 2>/dev/null || true; there ethtool -K c$n $k off 2>/dev/null || true; done
  done
  there ip route add default via 10.9.1.1
  # How long the edge waits at most before it sends a lost segment again.
  test -z "${EDGE_RTO_MAX_MS:-}" || echo "$EDGE_RTO_MAX_MS" >/proc/sys/net/ipv4/tcp_rto_max_ms
  export SLOW_ROOT=$STAND/root SLOW_SERVICE=$SERVICE SLOW_PAGE=$PAGE
  if test -n "${SLOW_LISTEN:-}"; then
    "$SOCAT" TCP-LISTEN:8081,bind=127.0.0.1,fork,reuseaddr "UNIX-CONNECT:$STAND/line" & guest=$!
  else
    "$HOST_TEST" --ignored --exact websocket::slow_guest::serve --nocapture >"$OUT/service.log" 2>&1 & guest=$!
  fi
  XDG_DATA_HOME=$STAND XDG_CONFIG_HOME=$STAND "$CADDY" run --adapter caddyfile --config "${EDGE_CONFIG:-$HERE/Caddyfile}" >"$OUT/edge.log" 2>&1 & edge=$!
  for _ in $(seq 600); do test -e "$SLOW_ROOT/ready" && break; kill -0 $guest || { tail "$OUT/service.log" >&3; exit 1; }; sleep 0.1; done
  export NEAR=$$
  code=0
  nsenter -t "$far" -n node "$HERE/measure.mts" "$@" || code=$?
  touch "$SLOW_ROOT/stop"
  test -z "${SLOW_LISTEN:-}" || kill $guest
  wait $guest || true
  kill $edge "$far"; exit $code
' stand "$@"
