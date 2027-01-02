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
  -addext 'subjectAltName=DNS:service.invalid,DNS:gz.service.invalid,DNS:files.slow.test' \
  -keyout "$STAND/key.pem" -out "$STAND/cert.pem" 2>/dev/null
SPKI=$(openssl x509 -in "$STAND/cert.pem" -pubkey -noout | openssl pkey -pubin -outform der | openssl dgst -sha256 -binary | base64)
export SPKI
# The paths inside the ledger's configuration name the directory it was made in.
cp -r --reflink=auto "$LEDGER" "$STAND/root"
sed -i "s#$(cat "$LEDGER/made-at" 2>/dev/null || echo "$LEDGER")#$STAND/root#g" "$STAND/root/settings.json" "$STAND/root/machine"
printf '10.9.1.1 service.invalid\n10.9.3.1 gz.service.invalid\n10.9.2.1 files.slow.test\n127.0.0.1 localhost\n' >"$STAND/hosts"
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
  lines=10.9.1.1
  # PLACE=CONFIGURATION: a gateway near the phone, two standing lines from it to the edge.
  if test -n "${PLACE:-}"; then
    unshare -n sleep infinity & gate=$!
    until test "$(readlink /proc/$gate/ns/net)" != "$(readlink /proc/$$/ns/net)"; do sleep 0.05; done
    at() { nsenter -t "$gate" -n "$@"; }
    at ip link set dev lo up
    # s3/c3 is the leg of the phone, s4/c4 the long one.
    ip link add name s3 type veth peer name c3; ip link set dev s3 netns "$gate"; ip link set dev c3 netns "$far"
    ip link add name s4 type veth peer name c4; ip link set dev c4 netns "$gate"
    at ip link set dev s3 addrgenmode none; there ip link set dev c3 addrgenmode none
    at ip addr add 10.9.3.1/24 dev s3; there ip addr add 10.9.3.2/24 dev c3
    for n in 1 3; do ip addr add 10.9.4.$n/24 dev s4; lines="$lines 10.9.4.$n"; done; at ip addr add 10.9.4.2/24 dev c4
    here() { "$@"; }
    for side in "at s3" "there c3" "here s4" "at c4"; do
      on=${side% *} dev=${side#* }
      $on ip link set dev "$dev" mtu 1280 up
      for k in tso gso gro; do $on ethtool -K "$dev" $k off 2>/dev/null || true; done
    done
    # As on the real hosts: the far end sends with BBR, the place as it is set.
    echo bbr >/proc/sys/net/ipv4/tcp_congestion_control
    at sh -c "echo ${PLACE_CC:-cubic} >/proc/sys/net/ipv4/tcp_congestion_control"
    export GATE=$gate
  fi
  export EDGE_BIND=$lines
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
  if test -n "${PLACE:-}"; then
    PLACE_ADDRESS=https://gz.service.invalid PLACE_BIND=10.9.3.1 PLACE_CERT=$STAND/cert.pem PLACE_KEY=$STAND/key.pem \
      PAGE_ORIGIN=https://service.invalid SERVICE_NAME=service.invalid LINE_A=10.9.4.1:443 LINE_B=10.9.4.3:443 \
      SERVICE_TRUST="tls_trust_pool file $STAND/cert.pem" XDG_DATA_HOME=$STAND XDG_CONFIG_HOME=$STAND \
      nsenter -t "$gate" -n "$CADDY" run --adapter caddyfile --config "$PLACE" >"$OUT/place.log" 2>&1 & way=$!
  fi
  export NEAR=$$
  code=0
  nsenter -t "$far" -n node "$HERE/measure.mts" "$@" || code=$?
  touch "$SLOW_ROOT/stop"
  test -z "${SLOW_LISTEN:-}" || kill $guest
  wait $guest || true
  kill $edge "$far" ${way:-} ${gate:-}; exit $code
' stand "$@"
