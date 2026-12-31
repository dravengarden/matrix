#!/usr/bin/env bash
# Called by the Columbus BETWEEN hook with timers, service and edge stopped.
set -eu
. "$(dirname "$(readlink -f "$0")")/common.sh"
read -r what from to rest < "$MARK"
case "$1" in "$from"|"$to") ;; *) exit 3;; esac
if [ "${2:-}" = --before ]; then
  case "$what:$1" in
    rolling:"$from"|switch:"$from") can_return "$from";;
    back:"$to") can_return "$to";;
    back:"$from"|switch:"$to"|rolling:"$to"|preparing:"$from") :;;
    *) exit 3;;
  esac
  exit 0
fi
for i in $(seq 1 180);do
 state=$(systemctl show -p ActiveState --value matrix-next-upload.service)
 case "$state" in
 inactive|failed) break;;
 *) [ "$i" != 1 ] || echo "waiting for the previous upload to finish before changing units"; sleep 1;;
 esac
done
case "$state" in inactive|failed) ;; *) echo "upload is still running, keep marker and recover when done"; exit 3;; esac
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
