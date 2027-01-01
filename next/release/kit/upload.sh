#!/usr/bin/env bash
set -eu
. "$(dirname "$(readlink -f "$0")")/common.sh"
lock
[ ! -e "$MARK" ] || no "recover pending service step"
page_pending && no "recover pending page"
exec python3 -IB "$HERE/upload_stage.py" "$@"
