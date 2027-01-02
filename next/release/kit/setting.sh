#!/usr/bin/env bash
# On ovh, as root, through systemd-run: one changed service.json for the SAME release (stage C, second half, and stage D).
#   setting.sh NAME SHA256_OF_THE_PRESENT_FILE [--busy]
# Uses /etc/matrix-next/service.set-NAME.json, keeps the present file as service.before-NAME.json,
# restarts only matrix-next.service, and puts the present file back when that is not healthy.
set -u
NAME=$1; WAS=$2; . "$(dirname "$(readlink -f "$0")")/common.sh"
[ "$(id -u)" = 0 ] || no "root is needed"
lock; page_pending && no "recover pending page first"; [ ! -e "$MARK" ] || no "a step was cut ($(head -n 1 "$MARK")): run recover.sh first"
[ "$(sha256sum < $E/service.json | cut -c1-64)" = "$WAS" ] || no "service.json is not the file this change was made from"
[ "$(stat -c %a:%u "$E/service.set-$NAME.json")" = 600:0 ] || no "service.set-$NAME.json is missing or open"
[ ! -e "$E/service.before-$NAME.json" ] || no "service.before-$NAME.json exists, choose another name"
mode= undo=
if [[ $NAME = back-* && ${3:-} = --busy ]]; then
  python3 -IB -c 'import json,sys
a,b=[json.load(open(name)) for name in sys.argv[1:]]
sys.exit(dict(a,page=b["page"])!=b)' "$E/service.json" "$E/service.set-$NAME.json" || no "expected page-only return"
  mode=return
elif [[ $NAME = off-account-* && ${3:-} = --busy ]]; then
  # One account and what belongs to it. Nothing else changes, and nothing is added.
  python3 -IB -c 'import json,sys
a,b=[json.load(open(name)) for name in sys.argv[1:]]
def canonical(v): return json.dumps(v, sort_keys=True, allow_nan=False)
def less(a, b):
    if isinstance(a, dict) and isinstance(b, dict): return b.keys() <= a.keys() and all(canonical(a[k])==canonical(v) for k,v in b.items())
    return isinstance(a, list) and isinstance(b, list) and b==[v for v in a if v in b]
def fits(k):
    if canonical(a[k])==canonical(b[k]): return True
    if k=="memory_backend": return canonical(dict(a[k],bindings=0))==canonical(dict(b[k],bindings=0)) and less(a[k]["bindings"],b[k]["bindings"])
    return k in ("accounts","plugins","provider_kinds","floors","machine_browsers","memory_defaults") and less(a[k],b[k])
sys.exit(not (a.keys()==b.keys() and len(a["accounts"])==len(b["accounts"])+1 and all(map(fits,a))))' \
    "$E/service.json" "$E/service.set-$NAME.json" || no "off-account may only remove one account"
  mode=return
elif [[ $NAME = off-* && ${3:-} = --busy ]]; then
  python3 -IB -c 'import json,sys
a,b=[json.load(open(name)) for name in sys.argv[1:]]
def canonical(v): return json.dumps(v, sort_keys=True, allow_nan=False)
sys.exit(not (b.keys() < a.keys() and canonical(b)==canonical({k:a[k] for k in b})))' \
    "$E/service.json" "$E/service.set-$NAME.json" || no "off may only remove settings"
  mode=return
elif [[ $NAME = undo-accounts-* && ${3:-} = --busy ]]; then
  # Only to what `accounts` replaced. The kind of a newer package may stay: sessions started meanwhile need it.
  python3 -IB -c 'import json,sys
now,to,old=[json.load(open(name)) for name in sys.argv[1:]]
def canonical(v): return json.dumps(v, sort_keys=True, allow_nan=False)
sys.exit(canonical(to)!=canonical(dict(old,provider_kinds={**now["provider_kinds"],**old["provider_kinds"]})))' \
    "$E/service.json" "$E/service.set-$NAME.json" "$E/service.before-${NAME#undo-}.json" || no "undo may only restore the accounts from before"
  mode=return undo=1
fi
preflight "$(basename "$(readlink "$H/current")")" "$E/service.set-$NAME.json" "" "$mode"
# As in back.sh: a service that does not answer cannot make a copy, and must not keep the faulty settings.
if [ -n "$undo" ] && ! answers; then echo "the service does not answer, so no fresh copy"
else health || no "the service is not healthy"; quiet "${3:-}"; fi
has() { python3 -I -c 'import json,sys; sys.exit(json.load(open(sys.argv[1])).get(sys.argv[2]) is not True)' "$1" "$2"; }
for g in uploads steer; do if has $E/service.json $g && ! has "$E/service.set-$NAME.json" $g; then      # it goes off: the copy quiet.py just read
  python3 -I "$HERE/pair.py" --$g || no "settle what is named above first"
fi; done
window      # before the copy: it ends the script, and the same NAME can then be tried again
put $E/service.json "$E/service.before-$NAME.json" || no "copy failed"
begin setting "$NAME"
put "$E/service.set-$NAME.json" $E/service.json
systemctl restart matrix-next.service
# Nobody can sign in to an account that left. Somebody could until this restart.
if steady && signed_out "$E/service.before-$NAME.json" $E/service.json; then finish; machine_back; echo "SET $NAME"; exit 0; fi
echo "not accepted; the present configuration goes back into place"
echo "WARNING: automatic return uses the saved settings without a fresh worker check" >&2
put "$E/service.before-$NAME.json" $E/service.json; mv "$E/service.before-$NAME.json" "$E/service.refused-$NAME.$(date +%s).json"
systemctl reset-failed matrix-next.service; systemctl restart matrix-next.service
if steady; then finish; machine_back; echo "UNCHANGED, the service answers with the configuration it had"; exit 1; fi
echo "UNCHANGED, IT DOES NOT ANSWER"; exit 3
