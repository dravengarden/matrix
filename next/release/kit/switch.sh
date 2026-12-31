#!/usr/bin/env bash
# On ovh, as root, started through systemd-run so that a lost SSH line cannot cut it.
#   switch.sh OLD_ID NEW_ID [--unit=matrix-next-upload.service]   (a unit that was read and may differ)
# Takes a copy of the ledger, looks whether anybody works, puts service.to-NEW.json in place, activates the
# release and returns to the old version WITH ITS OWN configuration when the new one is not healthy.
set -u
OLD=$1; NEW=$2; UNIT=; case ${3:-} in "") ;; --unit=matrix-next-upload.service) UNIT=${3#--unit=} ;; *) echo "refused: $3"; exit 2 ;; esac; . "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock; page_pending && no "recover pending page first"; [ ! -e "$MARK" ] || no "a step was cut ($(cat "$MARK")): run recover.sh first"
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
quiet
window
before=$(run_id); begin switch "$OLD" "$NEW" "$(readlink $H/previous || echo none)"   # from here a kill is found by recover.sh
put "$E/service.to-$NEW.json" $E/service.json || exit 3
if activate "$NEW" && steady; then
  finish; machine_back; echo "SWITCHED to $NEW"; exit 0
fi
echo "not accepted; the old configuration goes back into place"
put "$E/service.of-$OLD.json" $E/service.json || exit 3
if [ "$(readlink $H/current)" != "releases/$OLD" ]; then
  activate "$OLD"
elif [ "$(run_id)" != "$before" ]; then
  systemctl reset-failed matrix-next.service; systemctl restart matrix-next.service
fi
if steady; then finish; machine_back; echo "RETURNED to $OLD, it answers"; exit 1; fi
echo "RETURNED to $OLD, IT DOES NOT ANSWER"; exit 3
