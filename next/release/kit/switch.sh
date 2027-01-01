#!/usr/bin/env bash
# On ovh, as root, started through systemd-run so that a lost SSH line cannot cut it.
#   switch.sh OLD_ID NEW_ID [--unit=matrix-next-upload.service]   (a unit that was read and may differ)
# Takes a copy of the ledger, looks whether anybody works, puts service.to-NEW.json in place, activates the
# release and returns to the old version WITH ITS OWN configuration when the new one is not healthy.
set -u
OLD=$1; NEW=$2; UNIT=; MODE=; case ${3:-} in "") ;; --rolling) MODE=--rolling; NO_CLOSE=1 ;; --unit=matrix-next-upload.service) UNIT=${3#--unit=} ;; *) echo "refused: $3"; exit 2 ;; esac; . "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock; page_pending && no "recover pending page first"; [ ! -e "$MARK" ] || no "a step was cut ($(head -n 1 "$MARK")): run recover.sh first"
[ "$(readlink $H/current)" = "releases/$OLD" ] || no "release $OLD is not the current one"
[ -f "$H/releases/$NEW/release.py" ] || no "release $NEW is not staged"
[ "$(stat -c %a:%u "$E/service.to-$NEW.json")" = 600:0 ] || no "service.to-$NEW.json is missing or open"
preflight "$NEW" "$E/service.to-$NEW.json" "$UNIT"
if grep -q '^ExecStart=/opt/matrix-next/upload-active/upload$' "$H/releases/$NEW/host/matrix-next-upload.service"; then
  launcher=$(readlink -e "$H/upload-active/upload") &&
    [ "$(cat /run/matrix-next-rehearsed-upload)" = "$NEW $launcher" ] || no "rehearse this uploader with $NEW first"
fi
health || no "the old version is not healthy"
put $E/service.json "$E/service.of-$OLD.json" || no "copy failed" || exit 3
if [ "$MODE" = --rolling ]; then
  fresh_copy || no "no fresh backup"
  python3 -IB "$HERE/signins.py" || no "sign-in in progress"
  python3 -IB "$HERE/rolling.py" || no "service cannot pause now"
else
  quiet
fi
can_return "$OLD" || no "no safe return, cancelled before stop"
window
kind=switch
if [ "$MODE" = --rolling ]; then kind=preparing; fi
before=$(run_id); begin "$kind" "$OLD" "$NEW" "$(readlink $H/previous || echo none)"   # from here a kill is found by recover.sh
# BETWEEN installs the candidate configuration only once the service has stopped.
activate "$NEW" "$MODE"; rc=$?
# The installer can reject the package before calling halt. Only halt
# replaces the preparation marker with a rolling record before issuing stop.
if [ "$MODE" = --rolling ] && [ "$rc" != 0 ] &&
   { [ "$rc" = 78 ] || [ "$(head -n 1 "$MARK" | cut -d' ' -f1)" = preparing ]; }; then
  [ -n "$before" ] && [ "$(run_id)" = "$before" ] && [ "$(readlink "$H/current")" = "releases/$OLD" ] || exit 3
  read -r _ _ _ previous < "$MARK" || exit 3
  put "$E/service.of-$OLD.json" "$E/service.json" && before_link "$previous" && finish || exit 3
  no "installer or release hold refused, old service still running"
fi
if [ "$rc" = 73 ]; then
  if [ "$(readlink "$H/current")" = "releases/$NEW" ]; then
    keep_new "$NEW" "$E/service.to-$NEW.json"
  fi
  put "$E/service.of-$OLD.json" "$E/service.json" || exit 3
  if ! runs || ! answers; then NO_CLOSE=1 bring "$OLD" || exit 3; fi
  echo "Switch interrupted; original release retained, run recover.sh"; exit 3
fi
if [ "$MODE" = --rolling ]; then
  read -r kind from to previous < "$MARK" || exit 3
  [ "$kind $from $to" = "rolling $OLD $NEW" ] || exit 3
  if [ "$rc" = 0 ] && resumed "$NEW"; then
    finish || exit 3
    echo "SWITCHED to $NEW, original work verified"
    exit 0
  fi
  echo "Not accepted, checking the way back"
  echo "WARNING: automatic return uses the prechecked pair without a fresh worker check" >&2
  rolling_return "$OLD" "$previous"
  exit 1
fi
if [ "$rc" = 0 ] && steady; then
  finish; machine_back; echo "SWITCHED to $NEW"; exit 0
fi
echo "not accepted; checking the way back"
  echo "WARNING: automatic return uses the prechecked pair without a fresh worker check" >&2
read -r _ _ _ previous < "$MARK" || exit 3
if [ "$(readlink "$H/current")" != "releases/$OLD" ]; then
  bring "$OLD" || keep_new "$NEW" "$E/service.to-$NEW.json"
else
  put "$E/service.of-$OLD.json" "$E/service.json" || exit 3
  if ! runs || ! answers; then bring "$OLD" || keep_new "$NEW" "$E/service.to-$NEW.json"; fi
fi
if steady; then before_link "$previous" && finish || exit 3; machine_back; echo "RETURNED to $OLD, it answers"; exit 1; fi
keep_new "$NEW" "$E/service.to-$NEW.json"
