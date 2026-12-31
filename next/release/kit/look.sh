#!/usr/bin/env bash
set -u
source "$(dirname "$(readlink -f "$0")")/common.sh"
fresh_copy || { echo "cannot tell: no new copy"; exit 1; }
exec python3 -IB "$HERE/quiet.py" "$E/service.json" "$(answer || echo INVALID)"
