#!/usr/bin/env bash
# line.sh WAY LINES LOSS_DOWN LOSS_UP [DELAY_MS] [GATEWAY_CC]
# One long line between two network namespaces, without root: the gateway and a
# phone on one end, the edge and a made-up service on the other.
# WAY is ssh (the far end opens the lines), tls (HTTP/2 over TLS) or quic.
set -euo pipefail
export WAY=$1 LINES_=$2 DOWN=$3 UP=$4 DELAY=${5:-137} CC=${6:-cubic}
HERE=$(cd "$(dirname "$0")" && pwd); export HERE
: "${CADDY:?}"
T=$(mktemp -d -p "${TMPDIR:?}"); export T
trap 'rm -rf "$T"' EXIT
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=service.test \
  -addext subjectAltName=DNS:service.test -keyout "$T/key" -out "$T/crt" 2>/dev/null
ssh-keygen -q -t ed25519 -N '' -f "$T/host"; ssh-keygen -q -t ed25519 -N '' -f "$T/user"
unshare --map-current-user --keep-caps --net --mount --pid --fork --mount-proc --kill-child bash -c '
  set -euo pipefail
  unshare -n sleep 1000 & far=$!
  until test "$(readlink /proc/$far/ns/net)" != "$(readlink /proc/$$/ns/net)"; do sleep 0.05; done
  there() { nsenter -t "$far" -n "$@"; }
  ip link set lo up; there ip link set lo up
  ip link add gw type veth peer name ed; ip link set ed netns "$far"
  ip addr add 10.9.1.9/24 dev gw; ip link set gw mtu ${MTU:-1280} up
  for i in 1 2 3 4 5 6 7 8; do there ip addr add 10.9.1.$i/24 dev ed; done; there ip link set ed mtu ${MTU:-1280} up
  for k in tso gso gro; do ethtool -K gw $k off 2>/dev/null || true; there ethtool -K ed $k off 2>/dev/null || true; done
  tc qdisc add dev gw root netem limit 20000 delay ${DELAY}ms loss $UP%
  there tc qdisc add dev ed root netem limit 20000 delay ${DELAY}ms loss $DOWN%
  echo $CC >/proc/sys/net/ipv4/tcp_congestion_control
  there sh -c "echo bbr >/proc/sys/net/ipv4/tcp_congestion_control"
  export XDG_DATA_HOME=$T XDG_CONFIG_HOME=$T
  there node "$HERE/service.mts" & 
  cat >$T/edge <<X
{
  admin off
  auto_https off
  persist_config off
  servers {
    protocols h1 h2 h3
  }
}
https://service.test {
  tls $T/crt $T/key
  reverse_proxy 127.0.0.1:8081 {
    flush_interval -1
  }
}
X
  there "$CADDY" run --adapter caddyfile --config $T/edge 2>$T/edge.log &
  version=2; ups=""; n=$((LINES_ > 1 ? LINES_ - 1 : 1))
  case $WAY in
    ssh) cat >$T/sshd <<X
Port 2222
ListenAddress 10.9.1.9
HostKey $T/host
AuthorizedKeysFile $T/user.pub
StrictModes no
PidFile none
UsePAM no
X
      "$SSHD" -D -f $T/sshd 2>$T/sshd.log & sleep 0.5
      for i in $(seq $LINES_); do
        there ssh -F none -NT -i $T/user -p 2222 -o ExitOnForwardFailure=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ServerAliveInterval=5 \
          -R 127.0.0.1:760$i:10.9.1.1:443 $(id -un)@10.9.1.9 2>$T/ssh$i.log &
        ups="$ups 127.0.0.1:760$i"; done ;;
    tls) for i in $(seq $LINES_); do ups="$ups 10.9.1.$i:443"; done ;;
    quic) version=3; for i in $(seq $LINES_); do ups="$ups 10.9.1.$i:443"; done ;;
  esac
  set -- $ups; calls=${*:1:$n}; long=${!#}
  cat >$T/gate <<X
{
  admin off
  auto_https off
  persist_config off
}
(main) {
  lb_policy least_conn
  health_uri /version
  health_interval 5s
  health_timeout 20s
  health_headers {
    Host service.test
  }
  flush_interval -1
  header_up Host service.test
  transport http {
    versions $version
    tls
    tls_server_name service.test
    tls_trust_pool file $T/crt
  }
}
https://service.test:9443 {
  bind 127.0.0.1
  tls $T/crt $T/key
  handle /upload {
    reverse_proxy $long {
      ${BUFFER:+request_buffers $BUFFER}
      import main
    }
  }
  handle /follow {
    reverse_proxy $long {
      import main
    }
  }
  handle {
    reverse_proxy $calls {
      import main
    }
  }
}
X
  sleep 4
  "$CADDY" run --adapter caddyfile --config $T/gate 2>$T/gate.log &
  sleep 12
  code=0; node "$HERE/measure.mts" || { code=$?; tail -5 $T/*.log >&2; }
  test -z "${SHOW:-}" || tail -n 4 $T/*.log >&2
  kill $(jobs -p) 2>/dev/null; kill $far 2>/dev/null; exit $code
'
