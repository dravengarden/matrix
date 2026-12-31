#!/usr/bin/env bash
set -eu
. "$(dirname "$(readlink -f "$0")")/common.sh"
lock
[ "$#" = 3 ] || no "expected page, settings digest and previous page"
exec python3 -IB "$HERE/page_host.py" "$@"
