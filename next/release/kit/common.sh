# Sourced by switch.sh, back.sh, setting.sh and recover.sh on ovh.
E=/etc/matrix-next; H=/opt/matrix-next; HERE=$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")
B=/var/lib/matrix-next/backups; LEDGER=/var/lib/matrix-next/store/ledger
no() { echo "refused, nothing was changed: $1"; exit 2; }
run_id() { systemctl show -p InvocationID --value matrix-next.service; }
answer() { # one look at /healthz through the edge, the way a browser comes, which only says whether the service is well;
  # prints the whole answer, which the service gives on its own address
  python3 -I - <<'P'
import http.client, json, socket, ssl, sys
s = dict(l.split("=", 1) for l in open("/etc/matrix-next/edge.env").read().split("\n") if "=" in l and l[0] != "#")
try:
    with socket.create_connection((s["NEXT_BIND4"], 443), timeout=5) as raw, \
            ssl.create_default_context().wrap_socket(raw, server_hostname=s["NEXT_NAME"]) as tls:
        tls.settimeout(5)
        tls.sendall(b"GET /healthz HTTP/1.1\r\nHost: %s\r\nConnection: close\r\n\r\n" % s["NEXT_NAME"].encode())
        text = b"".join(iter(lambda: tls.recv(4096), b""))
    well = text.split(b" ")[1] == b"200" and json.loads(text.split(b"\r\n\r\n", 1)[1])["blocked"] is False
    here = http.client.HTTPConnection(s["NEXT_UPSTREAM"], timeout=5)
    here.request("GET", "/healthz", headers={"Host": s["NEXT_NAME"]})
    print(json.dumps(json.load(here.getresponse())))
    sys.exit(not well)
except (OSError, ValueError, IndexError, KeyError, http.client.HTTPException):
    sys.exit(1)
P
}
# Waiting times: ovh is busy (6 cores, load 20 and more). They are long because a slow answer must not turn a good version red; what is broken is
# seen at once by its process, not by the time. Every one of them ends as soon as the answer is there.
runs() { [ "$(systemctl show -p ActiveState --value matrix-next.service)" = active ] && [ "$(systemctl show -p NRestarts --value matrix-next.service)" = 0 ]; }
health() { # at most 120 s; a service that ends again and again (its unit restarts it after 5 s) is red after 40
  local i t0=$SECONDS; while [ $((SECONDS - t0)) -lt "${HEALTH_WAIT:-120}" ]; do answer >/dev/null && return 0; [ $((SECONDS - t0)) -lt 40 ] || runs || return 1; sleep 1; done; return 1; }
answers() { local i; for i in 1 2 3 4 5; do answer >/dev/null && return 0; sleep 1; done; return 1; }   # one slow answer is not a dead service
same_run() { systemctl show -p InvocationID,NRestarts,MainPID,ActiveState matrix-next.service; }
steady() { # healthy, then 12 s later still the same process, answering at once: a crash loop must not pass
  local was; health || return 1; was=$(same_run); sleep 12
  [ "$(same_run)" = "$was" ] && grep -q ActiveState=active <<<"$was" && answers && [ "$(same_run)" = "$was" ]; }
machine_back() { # information only: a Machine that is away does not make a version red
  local i; for i in $(seq "${MACHINE_WAIT:-90}"); do
    answer | python3 -IB "$HERE/availability.py" 2>/dev/null && { echo "required Machines connected"; return; }
    sleep 1; done; echo "NOTE: the Machine is not back after ${MACHINE_WAIT:-90} s, look at it"; }
last_copy() { answer | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["last_backup_ms"] or 0)' 2>/dev/null || echo 0; }
fresh_copy() { # the service copies its ledger; then the copy is there, whatever comes
  local before i; health || return 1   # a service that is still starting would die of the signal
  before=$(last_copy)
  systemctl kill --kill-whom=main --signal=USR1 matrix-next.service || return 1
  for i in $(seq 1500); do sleep 1; [ "$(last_copy)" -gt "$before" ] && return 0; done; return 1; }
quiet() { # $1 = --busy: running turns, questions, provider sign-ins and waiting prompts are accepted, a write under way never is
  local rc i
  for i in 1 2 3; do
    fresh_copy || no "no fresh copy of the ledger"
    python3 -IB "$HERE/quiet.py" "$E/service.json" "$(answer || echo INVALID)"; rc=$?
    [ $rc = 0 ] && return 0
    [ $rc = 3 ] && [ "${1:-}" = --busy ] && return 0
    [ $rc = 4 ] || break
    sleep 3
  done
  no "not a quiet moment (quiet.py says $rc)"; }
close_pages() { # release.py stops the edge first, and the edge waits about 5 s for open page streams. The service ends its streams at once
  # when it stops itself. So: as soon as the edge is stopping (every check of release.py has passed by then), the service is told to stop too.
  # release.py stops it anyway some moments later. Kill $CLOSER after activate.
  if [ -n "${NO_CLOSE:-}" ]; then CLOSER=; return; fi
  ( while :; do case $(systemctl show -p ActiveState --value matrix-next-edge.service) in
      deactivating) systemctl stop --no-block matrix-next.service; exit ;; esac; sleep .05; done ) & CLOSER=$!; }
no_closer() { [ -z "$CLOSER" ] || { kill "$CLOSER"; wait "$CLOSER"; } 2>/dev/null; true; }
activate() { # activate ID: release.py itself, unchanged; and the page streams closed at once. For the first answer it gets 60 tries instead of 30, but a
  # service that has ended three times by itself is red at once: no load does that. The version before, started then, is never judged this way.
  local rc; close_pages; python3 -I - "$HERE" "$1" "${2:-}" "$MARK" <<'P'
import sys
sys.path.insert(0, sys.argv[1])
sys.dont_write_bytecode = True
import subprocess
import release
import subprocess
def between(label, manifest):
    if subprocess.run(["bash",sys.argv[1]+"/between.sh",label]).returncode:
        sys.exit(73)
release.BETWEEN = between
# PACKAGED still installs both timer files. The kit owns their run state,
# so the installer must not enable --now an intentionally inactive timer.
release.TIMERS = ()
# activate() may call switch() a second time on its own. Run the return
# precheck before that call can stop even the edge.
install = release.switch
def guarded(label, *args, **kwargs):
    if label != sys.argv[2] and subprocess.run(
            ["bash", sys.argv[1]+"/between.sh", label, "--before"]).returncode:
        sys.exit(73)
    return install(label, *args, **kwargs)
release.switch = guarded
release.PATIENCE, ask, ended = 60, release.answers, []


def answers(settings, path):
    failure = None
    try:
        if ask(settings, path):
            return True
    except OSError as error:      # the edge is not there yet; with the edge there, a missing service is an answer other than 200
        failure = error
    count = subprocess.run(["systemctl", "show", "-p", "NRestarts", "--value", release.SERVICE], capture_output=True, text=True).stdout.strip()
    if not ended and count.isdigit() and int(count) >= 3:
        ended.append(count)
        raise subprocess.CalledProcessError(1, "the service: it ended three times by itself")
    if failure:
        raise failure
    return False


release.answers = answers
if sys.argv[3] == "--rolling":
    import rolling
    from pathlib import Path
    rolling.prepare(release, Path(sys.argv[4]))
try:
    release.main(["activate", sys.argv[2], "--apply"])
except release.Refused as refusal:
    sys.exit(f"refused: {refusal}")
P
  rc=$?; no_closer; return "$rc"; }
put() {
  install -m 600 "$1" "$E/.new.tmp" && sync "$E/.new.tmp" &&
    mv -f "$E/.new.tmp" "$2" && sync "$E"
}
MARK=$H/.sixteenth-step   # what is under way; a killed script leaves it, recover.sh reads it
lock() { exec 9>/run/matrix-next-sixteenth.lock; flock -n 9 || no "another step of this kit is running"; }
page_pending() { local dir; dir=$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1])).get("component_updates") or "")' "$E/service.json") || no "cannot check page decision"; [ -n "$dir" ] && [ -e "$dir/page.pending" ]; }
TIMERS=(matrix-next-backup.timer matrix-next-upload.timer)
unit_state() { systemctl show -p ActiveState --value "$1"; }
save_timers() {
  local unit state
  for unit in "${TIMERS[@]}"; do
    state=$(unit_state "$unit") || return 1
    case $state in active|inactive) echo "$state" || return 1;; *) return 1;; esac
  done > "$MARK.timers.tmp" &&
    sync "$MARK.timers.tmp" && mv -f "$MARK.timers.tmp" "$MARK.timers" && sync "$H"
}
restore_timers() {
  local states i unit action
  [ -f "$MARK.timers" ] || return 0 # pre-snapshot kit or settings change
  mapfile -t states < "$MARK.timers" || return 1
  [ "${#states[@]}" = 2 ] || return 1
  for i in 0 1; do
    unit=${TIMERS[i]}
    case ${states[i]} in active) action=start;; inactive) action=stop;; *) return 1;; esac
    if [ "$(unit_state "$unit")" != "${states[i]}" ]; then
      systemctl "$action" "$unit" && [ "$(unit_state "$unit")" = "${states[i]}" ] || return 1
    fi
  done
}
# Leave a running uploader alone. Even a manual start after the timer stop
# must not strand the service in BETWEEN or wait for a second installer.
upload_idle() {
  case $(unit_state matrix-next-upload.service) in inactive|failed) return 0;; esac
  echo "Upload still running or state unknown. No unit replacement." >&2
  return 1
}
resume_current() {
  local kind from to rest current file
  read -r kind from to rest < "$MARK" || return 1
  current=$(readlink "$H/current") || return 1
  case "$kind:$current" in
    switch:releases/"$to"|rolling:releases/"$to") file="$E/service.to-$to.json";;
    *:releases/"$from"|back:releases/"$to") file="$E/service.of-${current#releases/}.json";;
    *) return 1;;
  esac
  put "$file" "$E/service.json" || return 1
  systemctl reset-failed matrix-next.service matrix-next-edge.service
  systemctl start matrix-next.service matrix-next-edge.service
}
watch_timers() {
  trap 'if [ -e "$MARK" ]; then restore_timers || { echo "Timer recovery incomplete" >&2; exit 3; }; fi' EXIT
}
begin() {
  page_pending && no "run recover.sh for pending page"
  [ ! -e "$MARK" ] || no "a step was cut: run recover.sh first"
  if [ "$1" != setting ]; then
    save_timers || no "cannot record timer states"
  else
    rm -f "$MARK.timers" || exit 3
  fi
  echo "$*" > "$MARK.tmp" && sync "$MARK.tmp" &&
    mv -f "$MARK.tmp" "$MARK" && sync "$H" || exit 3
  if [ "$1" != setting ]; then
    watch_timers
    if ! systemctl stop "${TIMERS[@]}" || ! upload_idle; then
      finish
      exit 3
    fi
  fi
}
finish() {
  restore_timers && rm -f "$MARK" && sync "$H" && rm -f "$MARK.timers" || exit 3
}
bring() { # bring ID: use the slice-aware installer for either version, also when half of it is done already. Gap: some seconds
  [ "${2:-}" = checked ] || bash "$HERE/between.sh" "$1" --before || return 73
  if ! systemctl stop "${TIMERS[@]}" || ! upload_idle; then
    resume_current || echo "Could not start current release" >&2
    return 73
  fi
  close_pages; python3 -I - "$HERE" "$1" <<'P'
import sys
sys.path.insert(0, sys.argv[1])
sys.dont_write_bytecode = True
import release
import subprocess
def between(label, manifest):
    if subprocess.run(["bash",sys.argv[1]+"/between.sh",label]).returncode:
        sys.exit(73)
release.BETWEEN = between
# PACKAGED still installs both timer files. The kit owns their run state,
# so the installer must not enable --now an intentionally inactive timer.
release.TIMERS = ()
manifest = release.release(sys.argv[2])[1]
if not release.readable(manifest):
    sys.exit("target cannot read this ledger format")
release.switch(sys.argv[2], release.ByHand())
P
  local rc=$?; no_closer; return "$rc"; }
before_link() { if [ -n "$1" ] && [ "$1" != none ]; then ln -sfn "$1" $H/.previous.tmp && mv -Tf $H/.previous.tmp $H/previous; else rm -f $H/previous; fi; }
# An account leaves the configuration, or stops being shared, only after its
# sign-out reached the vault and every Machine: no service without it can wipe
# a copy later. A Machine leaves only when it confirmed that its copies are gone.
# The program of the first configuration says so, from the files alone. After a
# cut, `current` can already name a release that has no such command.
# WITH_COPIES=1 is for a return in an emergency: the account stays as a native one
# and the copies stay too, until the shared settings are back and it signs out.
signed_out() { # $1 the configuration that runs, $2 the next one, $3 the release of the first. Prints the reason
  local asked scope machine program
  program=$(readlink -f "$H/${3:-current}")/service/bin/service
  asked=$(python3 -I - "$1" "$2" "${WITH_COPIES:-}" <<'P'
import json, sys
now, then = (json.load(open(f)) for f in sys.argv[1:3])
rows = lambda c: [c.get("account") or {}, *c.get("accounts", {}).values()]
name = lambda a: a.get("provider_account_id")
shared = {name(a) for a in rows(then) if a.get("one_sign_in")}
native = {name(a) for a in rows(then)} - shared
gone = now.get("machines", {}).keys() - then.get("machines", {}).keys()
ask = set()
for a in rows(now):
    scope = a.get("one_sign_in")
    if not scope: continue
    if name(a) in shared: ask |= {f"{scope} {m}" for m in gone}
    elif name(a) in native and sys.argv[3] == "1":
        print(f"WARNING: the copies of {scope} stay on its Machines", file=sys.stderr)
    else: ask.add(scope)
print(*sorted(ask), sep="\n")
P
  ) || return 1
  while read -r scope machine; do
    [ -n "$scope" ] || continue
    systemd-run --quiet --pipe --wait --collect -p User=matrix-next -p PrivateNetwork=yes -p ProtectSystem=strict -p "LoadCredential=probe:$1" --expand-environment=no \
      "$(command -v sh)" -ec 'exec "$1" --check-signed-out "$CREDENTIALS_DIRECTORY/probe" "$2" ${3:+"$3"}' check "$program" "$scope" ${machine:+"$machine"} 2>&1 </dev/null || return 1
  done <<<"$asked"
}
can_return() {
  signed_out "$E/service.json" "$E/service.of-$1.json" || return 1
  local how=--before
  answers || how=--before-down
  python3 -IB "$HERE/reader.py" "$how" "$1" "$E/service.of-$1.json"
}
# The older release would leave the rest of a decided deletion, and the newer one
# may not start. So its program takes the rest from the stopped ledger. It reads
# only where the ledger is. Each piece is one commit: after a cut it goes on.
finish_deletions() { # RELEASE CONFIGURATION [RELEASE CONFIGURATION], the next is asked when one cannot
  local program said
  while [ $# -ge 2 ]; do
    program=$(readlink -f "$H/releases/$1")/service/bin/service
    if said=$(systemd-run --quiet --pipe --wait --collect -p User=matrix-next -p PrivateNetwork=yes -p PrivateTmp=yes -p ProtectSystem=strict \
      -p ProtectHome=yes -p NoNewPrivileges=yes -p MemoryMax=1G -p RuntimeMaxSec=900 -p ReadWritePaths=/var/lib/matrix-next -p "LoadCredential=probe:$2" --expand-environment=no \
      "$(command -v sh)" -ec 'exec "$1" --finish-deletions "$CREDENTIALS_DIRECTORY/probe"' finish "$program" 2>&1 </dev/null); then
      echo "$1: $said"; return 0
    fi
    echo "$1 cannot finish them: $(tail -c 400 <<<"$said")"
    shift 2
  done
  return 1
}
no_way_back() { # what a person can do, with the newest copy that the release before can read
  local copy
  copy=$(find "$B" -maxdepth 1 -name 'ledger-without-witness-*.sqlite' ! -name '*.needs-newer.*' -printf '%f\n' 2>/dev/null | sort -t- -k4,4n | tail -n 1)
  cat <<TEXT
NO: a permanent deletion is not finished, no release could finish it, and $1 must not start over what is left.
The ledger is whole. What a person can do:
 1. Repair the reason above, most often a full disk, then run recover.sh. It goes on where this stopped.
 2. Or start a release that knows such deletions, this one or a newer one. It finishes them by itself.
 3. Or, as the last way, give $1 a copy of the ledger from before: $B/${copy:-"(none found)"}
    See "On a new host" in install/README.md. Keep the present ledger. Everything after that copy is then missing,
    and what was deleted since is there again.
TEXT
}

# Keep the marker on refusal. Restore the matching config, units and timers
# even if BETWEEN failed after halt. Never stop an answering candidate merely
# because a return was refused. Re-entering after a kill uses the same files.
keep_new() {
  local label=$1 file=$2
  echo "RETURN REFUSED or interrupted. Keeping newer release $label; marker retained for recovery." >&2
  put "$file" "$E/service.json" || exit 3
  if [ "$(readlink "$H/current")" != "releases/$label" ] || ! runs || ! answers; then
    NO_CLOSE=1 bring "$label" || echo "Reinstall of $label failed" >&2
  fi
  if [ "$(readlink "$H/current")" = "releases/$label" ] && health; then
    echo "Newer release $label is answering; inspect the refusal before recover.sh" >&2
  else
    echo "Neither release verified; immediate intervention required" >&2
  fi
  exit 3
}

settled_ledger() { # on the stopped ledger: may the version before go on with it? $1 its ID, $2 its configuration. Prints every reason
  local direction from to rest current config
  read -r direction from to rest < "$MARK" || return 1
  case $direction in
    back) current=$from; config=$E/service.of-$from.json ;;
    switch|rolling) current=$to; config=$E/service.to-$to.json ;;
    *) return 1 ;;
  esac
  signed_out "$config" "$2" "releases/$current" || return 1
  local rc=0
  python3 -I "$HERE/reader.py" "$current" "$config" "$1" "$2" || rc=$?
  [ "$rc" = 4 ] || return "$rc"
  finish_deletions "$current" "$config" "$1" "$2" &&
    python3 -I "$HERE/reader.py" "$current" "$config" "$1" "$2" && return 0
  no_way_back "$1"
  return 1; }

window() {
  python3 -IB "$HERE/window.py" || exit 9
}

check_workers() {
  timeout 5 python3 -IB "$HERE/worker_guard.py" "$E/service.json" "$1" || no "worker registration missing or incompatible"
}
warn_workers() {
  (check_workers "$1") >&2 || echo "WARNING: cannot verify workers, continuing return" >&2
}
check_places() { python3 -IB "$HERE/check_places.py" "$1" "$E/approved-provider-machines.json" || no "provider placement rejected"; }
warn_places() { (check_places "$1") >&2 || echo "warning: provider placement check failed, continuing rollback" >&2; }

preflight() { # preflight ID CONFIGURATION [UNIT]: the units and the edge are those that run now, but for the one UNIT that was read, and the program accepts the configuration
  local d="$H/releases/$1" file=$2 name
  if [ "${4:-}" = return ]; then
    warn_workers "$file"
  else
    check_workers "$file"
  fi
  check_places "$file"
  signed_out "$E/service.json" "$file" || no "an account leaves the configuration before its key is gone"
  [ -z "${3:-}" ] || systemd-analyze verify "$d/host/$3" || no "$3 is not a good unit"
  for name in Caddyfile matrix-next-edge.service matrixnext.slice matrix-next-upload.service matrix-next-upload.timer matrix-next-backup.timer; do
    [ "$name" = "${3:-}" ] || cmp -s "$d/host/$name" "$H/current/host/$name" || no "$name differs from the one that runs, that is not a release of the program alone"
  done
  check_config "$1" "$file"
}
check_config() {
  local d="$H/releases/$1" file=$2
  systemd-run --quiet --pipe --wait --collect -p User=matrix-next -p PrivateNetwork=yes -p ProtectSystem=strict -p "LoadCredential=probe:$file" --expand-environment=no "$(command -v sh)" -ec 'exec "$1" --check-config "$CREDENTIALS_DIRECTORY/probe"' check "$d/service/bin/service" || no "candidate configuration rejected"
}

# Do not accept a process change between the edge probe and the replay check.
resumed() {
  local was
  # Check as soon as work returns. An approval can legitimately be
  # answered during the following twelve-second crash-loop probe.
  health && was=$(same_run) && [ -n "$was" ] && [ "$(readlink "$H/current")" = "releases/$1" ] &&
    python3 -IB "$HERE/rolling.py" restored "$MARK" "$1" || {
      local rc=$?
      if [ "$rc" = 75 ] && [ -n "${was:-}" ] && [ "$(same_run)" = "$was" ] && answers; then
        echo "Service still answering. No automatic return on an incomplete snapshot. Marker retained." >&2
        exit 3
      fi
      return 1
    }
  steady && [ "$(same_run)" = "$was" ]
}
rolling_return() {
  local old=$1 previous=$2
  # The precheck may refuse before halt, or the stopped target reader after it.
  local _kind _from candidate _previous
  read -r _kind _from candidate _previous < "$MARK" || exit 3
  if [ "$(readlink "$H/current")" != "releases/$old" ] || ! answers; then
    NO_CLOSE=1 bring "$old" || keep_new "$candidate" "$E/service.to-$candidate.json"
  fi
  before_link "$previous" || exit 3
  # The ledger readers ran in BETWEEN. Missing work can be reported, but
  # must never keep a healthy predecessor down or send it forward again.
  if [ "$(readlink "$H/current")" = "releases/$old" ] && steady; then
    python3 -IB "$HERE/rolling.py" restored "$MARK" "$old" ||
      echo "Old service healthy; some prior work not confirmed, inspect the report" >&2
    finish || exit 3
    echo "RETURNED to $old, service healthy"
    return 0
  fi
  if answers; then echo "Old service running, stability not confirmed"; exit 3; fi
  keep_new "$candidate" "$E/service.to-$candidate.json"
}
