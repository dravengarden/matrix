#!/usr/bin/env bash
# On ovh, as root, through systemd-run: from the new version back to the one before.
#   back.sh OLD_ID NEW_ID [--busy] 
# Check with OLD before stopping and again on the stopped ledger.
set -u
OLD=$1; NEW=$2; BUSY= KNOWN=; for a in "${@:3}"; do case $a in --busy) BUSY=$a ;; *) echo "refused: $a"; exit 2 ;; esac; done; . "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock; page_pending && no "recover pending page first"; [ ! -e "$MARK" ] || no "a step was cut ($(head -n 1 "$MARK")): run recover.sh first"
[ "$(readlink $H/current)" = "releases/$NEW" ] && [ "$(readlink $H/previous)" = "releases/$OLD" ] &&
  [ -s "$E/service.of-$OLD.json" ] || no "$NEW is not current, $OLD is not the one before, or its configuration is missing"
check_workers "$E/service.of-$OLD.json"
warn_places "$E/service.of-$OLD.json"
check_config "$OLD" "$E/service.of-$OLD.json"
# A version that does not run cannot make a copy; the ledger itself is checked below in any case.
if answers; then quiet "$BUSY"; else echo "$NEW does not answer, so no fresh copy"; fi
put $E/service.json "$E/service.of-$NEW.json" || no "copy failed"
can_return "$OLD" || no "return refused before stop"
window
begin back "$NEW" "$OLD" "$(readlink $H/previous || echo none)"
if bring "$OLD" checked && steady; then before_link "releases/$NEW" && finish || exit 3; machine_back; echo "BACK on $OLD"; exit 0; fi
keep_new "$NEW" "$E/service.of-$NEW.json"
