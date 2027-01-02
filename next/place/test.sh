#!/usr/bin/env bash
# The gateway against the installed edge and a made-up service, on loopback, and
# the lines with a real sshd. `guest.nix` runs all units together in a machine of
# 2 GiB, and tests/slow-line a browser through them.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
pinned() { nix build --no-link --print-out-paths --inputs-from "$here/../.." "nixpkgs#$1" | tail -1; }
export CADDY=${CADDY:-$(pinned caddy)/bin/caddy}
ssh=${OPENSSH:-$(pinned openssh)}
export SSH=$ssh/bin/ssh SSHD=$ssh/bin/sshd SSH_KEYGEN=$ssh/bin/ssh-keygen
export PYTHON=${PYTHON:-$(pinned python3)/bin/python3} NC=${NC:-$(pinned netcat-openbsd)/bin/nc}
exec node --test --test-concurrency=1 --test-timeout=120000 "$@" "$here"/*.test.mts
