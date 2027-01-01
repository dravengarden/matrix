#!/usr/bin/env bash
# isolated.sh COMMAND... runs it without network, with its own /tmp and /run/user,
# so a test stack never meets a service or a socket of this host.
set -euo pipefail
exec unshare --user --map-current-user --keep-caps --net --mount --pid --fork --mount-proc --kill-child bash -euc '
  ip link set lo up
  mount -t tmpfs none /tmp
  mount -t tmpfs none /run/user
  exec "$@"' isolated "$@"
