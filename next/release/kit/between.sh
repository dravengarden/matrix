#!/usr/bin/env bash
# Called by the Columbus BETWEEN hook with timers, service and edge stopped.
set -eu
. "$(dirname "$(readlink -f "$0")")/common.sh"
read -r what from to rest < "$MARK"
case "$1" in "$from"|"$to") ;; *) exit 3;; esac
# Recovery can enter --before with the service already down. Do not
# leave it stopped just because a manual upload started after halt.
if ! upload_idle; then
  if ! runs; then resume_current || echo "Could not start current release" >&2; fi
  exit 3
fi
if [ "${2:-}" = --before ]; then
  case "$what:$1" in
    rolling:"$from"|switch:"$from") can_return "$from";;
    back:"$to") can_return "$to";;
    back:"$from"|switch:"$to"|rolling:"$to"|preparing:"$from") :;;
    *) exit 3;;
  esac
  exit 0
fi
case "$what:$1" in
 preparing:"$from") put "$E/service.of-$from.json" "$E/service.json";;
 rolling:"$from"|switch:"$from"|back:"$to")
   file="$E/service.of-$1.json"
   settled_ledger "$1" "$file"
   put "$file" "$E/service.json";;
 back:"$from") put "$E/service.of-$from.json" "$E/service.json";;
 rolling:"$to"|switch:"$to") put "$E/service.to-$to.json" "$E/service.json";;
 *) exit 3;;
esac
