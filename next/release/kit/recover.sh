#!/usr/bin/env bash
# On ovh, as root, through systemd-run: after switch.sh, back.sh or setting.sh was killed (power, OOM, a person).
#   recover.sh [--known]  reads what was under way, ends it on ONE side and says which. Without a mark it changes nothing
# switch: the new version if it is the current one and healthy, otherwise the version before with its own configuration.
# back: whichever version the link names. setting: the configuration that was there before.
set -u
KNOWN=; [ "$#" = 0 ] || exit 2
. "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock
if page_pending; then exec python3 -IB "$HERE/page_host.py"; fi
if [ ! -e "$MARK" ]; then echo "No pending recovery"; exit 0; fi
[ -s "$MARK" ] || exit 3
watch_timers
echo "WARNING: recovering the interrupted release without a fresh worker check" >&2
read -r KIND A B PREVIOUS < "$MARK"; echo "cut: $KIND $A ${B:-}"; current=$(readlink $H/current); current=${current#releases/}
case $KIND in
preparing)
  # The stop cannot precede the atomic change to "rolling".
  [ "$current" = "$A" ] && put "$E/service.of-$A.json" "$E/service.json" &&
    before_link "$PREVIOUS" || exit 3
  if ! runs || ! answers; then NO_CLOSE=1 bring "$A" || exit 3; fi
  steady && finish || exit 3
  echo "UNCHANGED, old service healthy"; exit 0 ;;
rolling)
  # Retain the candidate only if the predecessor cannot take the ledger.
  if [ "$current" = "$A" ]; then
    put "$E/service.of-$A.json" "$E/service.json" || exit 3
  elif [ "$current" != "$B" ]; then exit 3; fi
  rolling_return "$A" "$PREVIOUS"
  exit 0 ;;
setting)
  [ -s "$E/service.before-$A.json" ] || { echo "service.before-$A.json is missing"; exit 3; }
  put "$E/service.before-$A.json" $E/service.json; mv "$E/service.before-$A.json" "$E/service.refused-$A.$(date +%s).json"
  systemctl reset-failed matrix-next.service matrix-next-edge.service; systemctl restart matrix-next.service; systemctl start matrix-next-edge.service
  if steady; then finish; machine_back; echo "UNCHANGED, the service answers with the configuration it had"; exit 0; fi ;;
switch)
  if [ "$current" = "$B" ]; then
    put "$E/service.to-$B.json" "$E/service.json" || exit 3
    if { runs && answers || bring "$B"; } && steady; then
      finish; machine_back; echo "SWITCHED to $B"; exit 0
    fi
  elif [ "$current" = "$A" ]; then
    put "$E/service.of-$A.json" "$E/service.json" || exit 3
  else exit 3; fi
  if { [ "$current" = "$A" ] && runs && answers || bring "$A"; } && steady; then
    before_link "$PREVIOUS" && finish || exit 3
    machine_back; echo "RETURNED to $A, it answers"; exit 0
  fi
  keep_new "$B" "$E/service.to-$B.json" ;;
back)
  if [ "$current" = "$B" ]; then
    put "$E/service.of-$B.json" "$E/service.json" || exit 3
    if { runs && answers || bring "$B"; } && steady; then
      before_link "releases/$A" && finish || exit 3
      machine_back; echo "BACK on $B"; exit 0
    fi
    keep_new "$A" "$E/service.of-$A.json"
  fi
  [ "$current" = "$A" ] || exit 3
  put "$E/service.of-$A.json" "$E/service.json" || exit 3
  if { runs && answers || bring "$A"; } && steady; then
    before_link "$PREVIOUS" && finish || exit 3
    machine_back; echo "STAYED on $A, started again"; exit 0
  fi ;;
*) echo "an unknown mark"; exit 3 ;;
esac
echo "IT DOES NOT ANSWER, needs a person"; exit 3
