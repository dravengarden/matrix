#!/usr/bin/env bash
# On ovh, as root, through systemd-run: from the new version back to the one before.
#   back.sh OLD_ID NEW_ID [--busy] 
# Two checks on the stopped ledger: pair.py for this very pair of versions, and the program of OLD reads a private copy (reader.py).
set -u
OLD=$1; NEW=$2; BUSY= KNOWN=; for a in "${@:3}"; do case $a in --busy) BUSY=$a ;; *) echo "refused: $a"; exit 2 ;; esac; done; . "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock; page_pending && no "recover pending page first"; [ ! -e "$MARK" ] || no "a step was cut ($(head -n 1 "$MARK")): run recover.sh first"
[ "$(readlink $H/current)" = "releases/$NEW" ] && [ "$(readlink $H/previous)" = "releases/$OLD" ] &&
  [ -s "$E/service.of-$OLD.json" ] || no "$NEW is not current, $OLD is not the one before, or its configuration is missing"
warn_places "$E/service.of-$OLD.json"
check_config "$OLD" "$E/service.of-$OLD.json"
# A version that does not run cannot make a copy; the ledger itself is checked below in any case.
if answers; then quiet "$BUSY"; else echo "$NEW does not answer, so no fresh copy"; fi
put $E/service.json "$E/service.of-$NEW.json" || no "copy failed"
resume() { systemctl reset-failed matrix-next.service 2>/dev/null; systemctl start matrix-next.service
  if health; then finish; echo "STAYED on $NEW, started again: $1"; exit 1; fi; echo "STAYED on $NEW, IT DOES NOT ANSWER: $1"; exit 3; }
window
begin back "$NEW" "$OLD" "$(readlink $H/previous || echo none)"
systemctl stop matrix-next.service
[ "$(systemctl show -p ActiveState --value matrix-next.service)" != active ] || resume "it did not stop"
settled_ledger "$OLD" "$E/service.of-$OLD.json" || resume "settle what is named above first"
put "$E/service.of-$OLD.json" $E/service.json
if activate "$OLD" && steady; then finish; machine_back; echo "BACK on $OLD"; exit 0; fi
echo "the old version was not accepted; the new one goes on with its own configuration"
put "$E/service.of-$NEW.json" $E/service.json
if [ "$(readlink $H/current)" != "releases/$NEW" ]; then activate "$NEW"
else systemctl reset-failed matrix-next.service; systemctl restart matrix-next.service; fi
health && finish && echo "$NEW answers" || echo "$NEW DOES NOT ANSWER"; exit 3
