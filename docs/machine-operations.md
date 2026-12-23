# Matrix Machine operations

Current credential scope, recipient admission and generation delivery follow
[Provider account custody](../specs/domains/accounts/provider-account-admission-and-acceptance.md#req-9e1sep-credential-scope-and-trust-are-not-execution-placement) and
[per-account delivery reconciliation](../specs/domains/accounts/provider-accounts-and-isolation.md#req-a8k2pf-per-account-delivery-reconciler-cr-8). The
[Service-scoped authentication guide](plugin-packages.md#service-scoped-authentication)
describes portable credentials; native-only profiles retain their admitted
Machine ownership.

`cowboy-machine` is an outbound-only macOS/Linux host agent. It owns machine
identity, the detached ACP broker, signed component activation, transitional
legacy-component orchestration, Provider installation and credential
projection, trusted workspace roots, and stable product-adapter tunnelling.
The Controller owns encrypted Service credential generations; a Machine holds
only its sealed replica and an installed Provider's private materialization.

For a new Git-backed session, the host fetches the advertised repository's
remote default branch and creates a worktree on the task-owned
`cowboy/<session-id>` branch at `<state-root>/worktrees/<session-id>`.
Repositories with no configured remotes instead start from committed `HEAD`;
they need an initial commit and still receive an isolated task branch. Dirty
source edits are not copied. Configured but unavailable remotes fail closed.
Repeating preparation for the same session reuses that path without discarding
edits; if the directory disappeared, the task branch restores it. Legacy
detached worktrees are anchored on that branch only when doing so cannot
overwrite a divergent branch. Matrix never automatically removes the worktree
or its task branch: unpublished changes and resumable session state must survive
client, controller, and Machine restarts. Permanent session deletion does
attempt to reclaim directories named `target` in production only after the
session's transient user-systemd worker unit has stopped and been collected; a
broker-socket disconnect alone is not sufficient. Failed checks retry while the
Machine remains running; an unfinished in-memory retry is not replayed after a
Machine restart, so that target remains for a later inventory cleanup. Direct
development mode preserves the artifacts because it has no durable process-exit
proof. Cleanup is further confined to the session's Machine-owned worktree and
requires Cargo's cache markers. Source files and unmarked same-name directories
are preserved.

## Native projects

Matrix manages project registration, bounded discovery and AI placement in
Settings → Machines. The [native project contract](native-projects.md) describes
the Machine-owned registry, Service policies and host Operator commands. Host
workspace configuration is bootstrap input until the first Matrix project edit.

## Bootstrap

The initial host binary is installed out of band. Later payload updates use the
controller's signed desired-component manifest and the Machine's configured
artifact public key. Provider and Zed payloads are not resolved through the
interactive shell, Homebrew, npm global state, `~/.zed_server`, or a Nix profile.

A Machine also reports the legacy provider CLI and adapter binaries it can
still fall back to. Once a Plugin is installed for that slot, sessions run the
Plugin's own pinned generation, so Matrix marks the legacy component
`superseded_by` that Plugin and offers no update for it: an adapter or CLI is
never a separate product component to keep current. Those host binaries remain
npm's to manage out of band, and installing or upgrading the Plugin is what
changes what actually runs.

An `automatic` record in that manifest converges continuously: the Controller
compares every connected Machine with the desired set once a minute, drains
leased generations first, backs off on failure and stops on a repeatedly
failing digest. See
[Machine component convergence](machine-component-convergence.md). A record
without `automatic` stays a per-component action in Machines settings.

The platform bootstrap bundle contains `cowboy`, `cowboy-machine`,
`cowboy-machine-install`, `cowboy-code-adapter`, and `matrix-acp-worker`.
Build all five from the repository root with
`just build-machine-bootstrap`; release packaging must keep them together.
The `cowboy` bootstrap binary exposes only `register` and `identity`, while the
other two commands install the user service/LaunchAgent, a stable launcher, a
mode-0600 one-time enrollment-token file, and the bootstrap host. The host
deletes the token file immediately after successful enrollment.

## Native macOS manager

`apps/macos-installer` is the native AppKit/SwiftUI manager around that same
bootstrap contract. It is a menu-bar accessory with no WebView, Electron,
Tauri, XPC, or privileged helper. The management window has Dashboard, Install,
Activity, Account, and Settings surfaces. Dashboard opens the installed
`xyz.stormbird.matrix` desktop shell when present, otherwise the configured
Matrix Service, starts or stops the exact user LaunchAgent, reports the local
and Controller Machine state, and checks or applies managed dependency updates.
Stopping a Machine or rolling a dependency used by active sessions requires an
explicit confirmation.

The manager recognizes both current Service-scoped installations and the
legacy `~/.local/state/cowboy-machine` layout. It reads the controller origin
from `service-origin` or the installed launcher, matches only
`xyz.stormbird.cowboy-machine[.<service-id>]` plists inside the current user's
`~/Library/LaunchAgents`, and invokes `/bin/launchctl` with structured
arguments. Quitting the menu app does not stop the independently owned Machine
LaunchAgent.

Runtime responsiveness is Controller-authoritative. The Machine registry
projects `ready`, `starting`, `reconnecting`, `updating`, `degraded`, or
`offline` health from the authenticated control transport and the detached ACP
runtime heartbeat, including a bounded startup grace and an observation time.
Welcome-time automatic component reconciliation has its own bounded update
grace because legacy Machine hosts start heartbeats only after that work. The
Manager renders the resulting projection. It reports the local LaunchAgent
only as a separate background-service fact; a loaded process cannot make
health green, and an unreachable Controller leaves Machine health unknown
rather than guessing that the Machine is healthy or offline.

The process-owned task model keeps an active install or dependency update
independent from any window. Installation persists a bounded non-secret
activity history and marks a task left running across process termination as
interrupted. It invokes the bundled `matrix register` command with structured
`Process` arguments and passes `/dev/fd/0` as `--token-file` over an anonymous
pipe; the one-time enrollment code is never placed in process arguments,
settings, activity history, or a disk file.

The Account surface uses the configured HTTPS origin's existing product and
admin endpoints. Auth-required Services offer both the local Matrix password
and every exact provider advertised by `/api/auth/status`. Cardea opens in the
default browser with S256 PKCE, returns only a 60-second single-use code through
the fixed reverse-domain `xyz.stormbird.cowboy.manager://auth/callback` scheme,
and creates both Matrix
sessions through a second same-origin exchange. Cardea credentials and tokens
never enter the app. Auth-off Services present sign-in as an optional follow-up
rather than an installation or ordinary-use gate; the password form stays
collapsed until requested.

One password sign-in creates both Service sessions. When the user keeps
automatic sign-in selected, the credential is stored only in a
Service-origin-scoped macOS Keychain item and is retried after an app restart or
the one-day session expires; it never enters settings, activity history, logs,
browser storage, or process arguments. Sign-out deletes the Keychain item
before ending the Service sessions. First-time host setup stays in the browser
so the host setup code never enters this app. Settings may opt into and select
the interval for browser Passkey refresh, but WebAuthn verification and the
30-day browser-cookie rotation happen in Matrix itself; the Manager keeps its
separate one-day session. Auth-off Services remain usable as the synthetic
local owner even when administrator sign-in fails, while dependency mutations
still require the owner/admin session. Dependency checks read the Controller's
Machine inventory; mutations call the existing signed reconcile or bounded npm
update commands and never install directly from the macOS app.

The manager uses `SMAppService.mainApp` for its own optional Launch at Login
setting. This starts only the lightweight menu app. The separate "Run Matrix
Machine in background" control manages the installed Machine LaunchAgent,
which remains owned by the Rust backend.

On macOS, run the project-owned gates and package the app with:

```sh
just macos-installer-test
just macos-installer-build
just macos-installer-verify
```

The build places `Matrix Manager.app` under
`apps/macos-installer/dist/`, embeds all three Machine bootstrap commands, and
uses ad-hoc signing unless `CODE_SIGN_IDENTITY` names a real signing identity.
Sign every production update with the same stable identity so macOS continues
to authorize the app's existing Keychain item; changing identities requires the
user to sign in again. Copy a signed production build to `/Applications` before
enabling Launch at Login. No certificate or signing credential belongs in this
repository.

On the device, prefer `matrix register`. Create a one-time code in the UI
first, copy the command, then paste the token when the CLI asks. Matrix
assigns the machine id. Interactive input is TTY-masked; after entry the CLI
confirms only the final four characters. The token stays off the command line
and out of shell history:

```sh
matrix register https://matrix.example
```

`matrix register` requires `https://` except loopback HTTP. Workspace
defaults to `home=$HOME`. It creates an Ed25519 identity under
`~/.local/state/cowboy-machine/services/<service-id>/identity_ed25519`
(directory `0700`, key
`0600`), prepares `cowboy-machine`, and consumes the token over HTTPS. By
default the Machine stays attached to the current terminal; closing it or
pressing Ctrl-C takes the computer offline. Keep the Machine online across
logins by choosing background mode during enrollment:

```sh
matrix register https://matrix.example --background
```

Background mode installs and starts a Service-scoped per-user systemd unit on
Linux or LaunchAgent on macOS. Foreground mode does not write either background
service definition.
Matrix Service stores only the public key and the token digest. The
private key never leaves the device. `cowboy identity` reprints the
OpenSSH `SHA256:…` fingerprint for later comparison. Scripts may pass
`--token-file` instead of the TTY prompt.

Machine identity deliberately uses OpenSSH SSHSIG rather than accepting
interchangeable key utilities. Matrix checks the standard macOS, Linux,
Homebrew, and current `PATH` locations for `ssh-keygen`, canonicalizes each
candidate, rejects non-files, non-executables, and group/world-writable tools,
and probes `-Y sign` support before generating or signing. macOS normally
provides `/usr/bin/ssh-keygen`; Linux packages it as the OpenSSH client. Matrix
does not fall back to OpenSSL, GPG, age, or an unrelated signature format.

Enrollment codes contain 256 bits of OS randomness, are stored by SHA-256
digest only, expire after 15 minutes, and are atomically consumed once. The UI
shows a live countdown and requires a fresh code after expiration.

The lower-level installer remains:

```sh
cowboy-machine-install \
  --controller-url https://matrix.example \
  --service-id svc-0123456789abcdef0123456789abcdef \
  --machine-id macbook-air \
  --display-name 'MacBook Air' \
  --workspace cowboy=/path/to/cowboy \
  --workspace columbus=/path/to/columbus \
  --max-sessions 8 \
  --plugin-operation-admission \
  --enrollment-token "$ONE_TIME_TOKEN" \
  --artifact-public-key /path/to/component-publisher.pub
```

For an already enrolled Machine, pass `--refresh` instead of
`--enrollment-token`. Supply its existing Controller URL, Service id, state
directory (especially for legacy installations), workspace list and other
desired launcher options. Refresh verifies the Controller's Service identity,
the saved origin, private-key presence and enrolled Machine id before writing.
Legacy installations without `service-origin` use the matching installed
launcher's explicit Service/origin/state arguments as their binding. Refresh
keeps that launcher's name, background-service label and socket paths, so it
does not create a second Machine service or move detached-worker sockets.
It neither enrolls again nor replaces the private key or enrollment-token file.
`--plugin-operation-admission` opts the Machine into Service-authorized Plugin
operations; it remains disabled when omitted.

```sh
cowboy-machine-install \
  --refresh --no-start \
  --controller-url https://matrix.example \
  --service-id svc-0123456789abcdef0123456789abcdef \
  --state-dir "$HOME/.local/state/cowboy-machine" \
  --workspace cowboy=/path/to/cowboy \
  --plugin-operation-admission
```

`--no-start` stages the launcher, user-service definition and bootstrap bundle.
Omitting it restarts the user service, so use the Machine maintenance boundary
after checking active sessions. All launcher options must be supplied again;
refresh does not parse or carry forward options from an older shell script.
Bootstrap files are atomically replaced, avoiding in-place writes to running
executables. Signed commands under `components/commands` retain precedence and
are updated through their existing activation path. The worker is built with
default features separately from the lightweight Machine host and included in
both the CLI bundle and the native macOS manager bundle.

The equivalent host options are Service-scoped. Each Matrix Service has an
independent Machine identity, component and Plugin generations, authentication
replicas, worktrees, sockets, caches, launcher, and background unit. Registering
the same computer with another Service must never reuse or overwrite them.

```text
MATRIX_MACHINE_SERVICE_ID=svc-0123456789abcdef0123456789abcdef
```

The remaining host options are:

```text
MATRIX_MACHINE_CONTROLLER_URL=https://matrix.example
MATRIX_MACHINE_ID=macbook-air
MATRIX_MACHINE_DISPLAY_NAME=MacBook Air
MATRIX_MACHINE_STATE_DIR=/absolute/private/state/root
MATRIX_MACHINE_WORKSPACES=cowboy=/path/to/cowboy,columbus=/path/to/columbus
MATRIX_MACHINE_ARTIFACT_PUBLIC_KEY=/path/to/component-publisher.pub
MATRIX_MACHINE_ZED_ADAPTER_SOCKET=/path/to/cowboy-managed/zed-adapter.sock
MATRIX_MACHINE_CODE_ADAPTER_SOCKET=/path/to/cowboy-managed/code-adapter.sock
MATRIX_MACHINE_MAX_SESSIONS=8
MATRIX_MACHINE_DRAINING=false
PATH=/absolute/state/root/components/commands:/usr/local/bin:/usr/bin:/bin
```

Prefer `MATRIX_MACHINE_ENROLLMENT_TOKEN_FILE`; it is consumed and removed.
The generated Ed25519 private key stays mode 0600 under the
Machine state root. Remote HTTP is rejected; loopback HTTP exists only for
hermetic tests.

## Preloading public runtime artifacts

Slow artifact delivery must not extend an installation's execution authority.
An operator may copy the exact public runtime blobs from an approved signed
release to the target, then import them through the native Machine CLI:

```bash
matrix-machine --cache-runtime-artifact /path/to/public-runtime.tar.gz \
  --artifact-sha256 sha256:<runtime-artifact-digest> \
  --state-dir /absolute/default/Service/state
```

Use the runtime component's `artifact_digest`, not the Plugin package or release
digest. The import checks bounded regular-file input and its SHA-256, then
writes only a private content-addressed `artifact-cache/`. It neither executes
the blob nor opens identity, credentials, installation journals, or a Controller
connection. Importing bytes is not Plugin admission or proof of a trusted release.

The ordinary Controller-authorized installation still verifies the signed
release and exact artifact digest, probes the runtime, honors its original
lease, and writes the normal receipts. A cache hit avoids HTTP download. On a
miss the installer next reuses the exact component bytes from a retained
generation of the same Plugin, so an unchanged CLI is not downloaded again for
every release; otherwise it follows the existing HTTPS path. Retained bytes are
accepted only by exact digest, and a damaged generation is a miss. Corrupt or
symlinked cache input fails closed. No active generation or credential pointer
is populated by preloading. Remove unused cached blobs separately when their
public bytes are no longer needed; they are reproducible artifacts, not Machine
recovery identity.

Each staged runtime component logs its source with `fetch_ms`, `unpack_ms`,
`probe_ms` and `verify_ms`; each staged generation logs `runtime_ms`,
`probe_ms` and `flush_ms`. The Controller observes an executing installation
step until its Machine lease ends plus a short grace (at most five minutes and
fifteen seconds) rather than the generic 90-second command bound, so slow
artifact delivery within the lease no longer becomes an unknown outcome.

## Provider usage spool status

The Machine binary has a controller-independent, read-only status command for
the durable provider-usage outbox. Run it as the Machine service user against
the same state root:

```bash
MATRIX_MACHINE_STATE_DIR="$HOME/.local/state/cowboy-machine" \
  /nix/var/nix/profiles/columbus-components/cowboy-machine/bin/cowboy-machine \
  --provider-usage-status | jq .
```

The command opens `provider-usage.sqlite3` read-only and neither starts a
broker nor contacts Matrix. Its JSON reports total pending events, explicit
`pendingV3Events` / `v3Drained` and `pendingV4Events` / `v4Drained` downgrade
gates, and every known producer. Each producer has explicit schema 1 through 4
rows with pending count, first/last pending sequence, and the last
controller-acknowledged sequence and timestamp. Future schemas are retained as
additional rows rather than folded into an older version.

These are downgrade gates for telemetry schemas v3 and v4. First replace or
stop every gateway producing a schema unsupported by the candidate Machine and
verify its running release. Only then may that schema's `drained: true` and
pending count of zero authorize the downgrade. Record the full status for each
Machine; a null last ACK is valid only when that producer never emitted the
schema. Older supported events may be delivered by the candidate Machine, but
any pending unsupported event forbids the downgrade. Codex and Claude Code
producers are evaluated independently.

## Linux user service

The installer writes
`~/.config/systemd/user/cowboy-machine-<service-id>.service`. The
launcher prefers the active signed Machine-host generation and falls back to
the bootstrap binary. To manage it manually:

```sh
systemctl --user daemon-reload
systemctl --user enable --now cowboy-machine-<service-id>.service
```

## macOS LaunchAgent

The installer writes
`~/Library/LaunchAgents/xyz.stormbird.cowboy-machine.<service-id>.plist`
and bootstraps it in the current GUI domain. Enrollment secrets are kept only
in the one-time mode-0600 file and never enter the plist. The background
LaunchAgent sends stdout and stderr to `/dev/null`: launchd opens a file target
once, every worker and Provider descendant inherits it, and launchd supplies no
size or retention bound. Machine and session health remain visible through the
controller; unload the LaunchAgent and run its launcher in the foreground for a
bounded diagnostic capture when raw stderr is required.

macOS uses direct child-process workers rather than user-systemd units. Each
worker leads an isolated process group containing its Provider/adapter subtree.
A normal session stop drains the worker protocol first; if the exact child owner
has not exited within three seconds, Machine sends `TERM` to that process group,
then `KILL` after another two seconds. The reaper removes the PID mapping before
it may be reused, so a stale watchdog cannot signal an unrelated process.

Broker rejection is terminal for a worker (duplicate epoch, deleted session, or
protocol mismatch). Transient worker and Cowboy-to-broker failures always wait
with exponential backoff from 100 ms through 5 seconds, and only a connection
that remains healthy for ten seconds resets that backoff. A deleted session's
final worker events are consumed and acknowledged locally even though they are
not forwarded to the controller; this lets the outbox drain without reviving
the deleted session.

For emergency containment, unload the exact LaunchAgent first and verify that
no `cowboy-machine`, `matrix-acp-worker`, or `cowboy-code-adapter` process
remains. `lsof +L1` must show no deleted Matrix log held open before the agent is
started again. Do not delete Machine state, session worktrees, or enrollment
identity as part of this containment.

## Crashed sessions with a live worker

A non-recoverable turn failure (a vendor account refusal, an expired
credential, a lost execution environment) records the session as crashed
while its worker, and the Provider runtime under it, can stay alive. The
Controller never reuses that worker: the next prompt or Retry replaces it.
Until then nothing stops it, not a worker generation rollout and not a
credential roll or wipe, so it keeps holding memory, a slot and the
credentials it started with (on 2026-11-22 five such workers had run on OVH
for up to eleven days).

On capable Machines (Machine protocol 55+, worker runtime protocol 10+), the
Controller's crashed-worker sweep releases idle crashed workers automatically
via epoch-bound cooperative drain (`CoreCommand::DrainCrashedWorker` ->
`WorkerCommand::DrainCrashed`) after a 60-second grace period (or immediately
when a generation rollout or credential roll has already marked
`drain_requested`), retrying every 10 minutes if refused and expediting once if
a rollout arrives during retry backoff. The broker validates exact worker epoch,
runtime protocol capability, idle `Crashed` state, and absence of queued or
in-flight prompts without force-stopping or touching `cancelled_sessions`. The
worker ends its ACP command loop, suppresses the trailing `Status::Exited`
event, waits until every remaining outbox event is ACKed by the Controller,
sends a `CrashedDrainCompleted` receipt, and exits cleanly on both systemd-user
(Linux) and Direct (macOS) hosts. Only after receiving that receipt and (for
sandboxed Providers) confirming with the account-sandbox daemon that the
session's unit is gone does the broker retain the dormant session declaration
for reset/deletion cleanup, reject any post-admission queued prompts for
requeue, and emit a broker-only `CrashedWorkerDrained` notice to capable
Controllers—retiring the worker slot while preserving `Status::Crashed`, the
crash detail, any held queued prompts, any unpersisted `uncertain_effect`, and
any newer replacement epoch.

A recoverable failure (an error rule with `keep_worker_alive`) is different: the
session is crashed, but its worker still reports itself running, so this sweep
does not see it. For Antigravity such a worker is put to sleep by the idle
hibernation pass, under the same idle time, context limit and checks as any
idle worker. The session stays crashed with its error, and only a new prompt or
Retry starts a worker again. Workers of every other Provider, Claude included,
are left as they are.

Older Machines or workers that do not support cooperative drain, or any crashed
worker that refuses or fails to exit, keep the operator fallback: a crashed
session whose last reported worker is still in the Crashed state ten minutes
later logs one warning per session and worker epoch (`crashed session may still
hold a live worker`, with session, Machine, Provider, `default` or `named`
account, generation and age), and is listed per connected Machine under
`crashed_workers` in `GET /api/session-maintenance` (Settings → Resources &
automatic maintenance). Each row carries the worker's `worker_epoch`, its
`worker_pid` (a generated epoch is `<pid>-<nanoseconds>`) and `generation`.
Rows are marked `may_be_stale`: verify the process first before stopping it by
hand.

Choose one of:

1. **Leave it.** A crashed worker serves nothing; it only holds memory, a
   slot and its credentials. Without memory pressure or a credential concern
   it can wait for the session's next prompt or Retry.
2. **Retry** (`POST /api/sessions/{id}/reload`), when the session should run
   again. Retry restarts the session on its saved Provider release and
   account binding and resumes the native thread when the Provider can; it
   does not update the Provider (that is a separate update). It fences and
   replaces the old worker. Do not use it for a session whose account was
   retired (for example a legacy `default` card account): the replacement
   fails the same way.
3. **Emergency stop by hand**, only when the worker must go now: its account
   was retired or its credentials were rotated or wiped, or it is the memory
   pressure. The worker exits on `TERM` without flushing events it has not
   delivered yet, so its undelivered tail (normally empty for a crash shown
   with its detail) can be lost; the session's recorded history stays.

### Emergency stop

A replacement can be launched while you work: pausing the session in Matrix
(the queue's ⏸ toggle, `paused`) holds only automatic queue delivery, and a
crashed session already holds its queue. A manual send, Retry, a reload, an
automatic reload after its Provider account is signed in again, or a Provider
update can still start a new worker. No existing control blocks those, so
this is an accepted risk window, closed by signalling the exact verified
PID: a replacement runs as another process, so the old PID is already gone
(the signal fails) or the verifier refuses it.

1. Note whether the session's queue is already paused, then pause it in
   Matrix and do not Retry, reload or send to it. Confirm it is crashed with its crash detail shown, idle (no turn,
   permission request or background task), and that its Machine has been
   connected for a few minutes.
2. Take the row's `worker_pid` and `generation` from
   `GET /api/session-maintenance` (`crashed_workers`), and the Machine
   service's broker socket (`<state-dir>/run/m`, for example
   `$OVH_HOME/.local/state/cowboy-machine/services/<service-id>/run/m` on
   OVH; it is the worker's `--socket` argument).
3. Run the read-only verifier for the Machine's OS, as the Machine's service
   user, immediately before signalling. Signal only when it prints
   `verified`, and only that PID (or, on macOS, that PID's group).
4. Restore the queue's pause state you noted in step 1 (leave it paused if
   it was paused before).

Residual risk: the checks bind to a PID, not to a process handle. If the
reported worker already exited and the OS reused its PID for a replacement
worker of the same session, generation and socket, every check passes. Keep
the verify-and-signal as one command (below) so no time passes between them,
and do not use this procedure while anything may relaunch the session.

Linux (user-systemd workers; on OVH run both commands as `ubuntu` with
`sudo -u ubuntu XDG_RUNTIME_DIR=/run/user/$(id -u ubuntu)`). Save as
`verify-worker.sh`:

```sh
# Read-only. Exits 0 only when PID is exactly the user-systemd worker of
# SESSION with GENERATION on broker SOCKET, as Matrix reported it.
[ $# -eq 4 ] || { echo 'usage: sh verify-worker.sh PID SESSION GENERATION SOCKET' >&2; exit 2; }
pid=$1 session=$2 generation=$3 socket=$4
fail() { echo "refused: $*" >&2; exit 1; }
case $pid in '' | *[!0-9]*) fail "PID $pid is not a number" ;; esac
exe=$(readlink "/proc/$pid/exe") || fail "process $pid is gone or unreadable"
case $exe in */cowboy-acp-worker) ;; *) fail "process $pid runs $exe" ;; esac
unit=$(systemctl --user list-units --no-legend --plain "cowboy-worker-*-$session.service" | awk '{print $1}')
[ -n "$unit" ] || fail "no worker unit for $session"
main=$(systemctl --user show -p MainPID --value "$unit") || fail "cannot read $unit"
[ "$main" = "$pid" ] || fail "$unit runs process $main, not $pid"
# NUL-delimited argv, one argument per line; an embedded newline stays inside
# its argument as \001, so it can neither forge nor match an argument.
args=$(tr '\n\0' '\001\n' < "/proc/$pid/cmdline") || fail "arguments of $pid unreadable"
printf '%s\n' "$args" | awk -v s="$session" -v g="$generation" -v k="$socket" '
  prev == "--session-id" { sid = $0; ns++ }
  prev == "--generation" { gen = $0; ng++ }
  prev == "--socket" { sock = $0; nk++ }
  { prev = $0 }
  END { exit !(ns == 1 && ng == 1 && nk == 1 && sid == s && gen == g && sock == k) }' ||
  fail "arguments of $pid differ from the session, generation or socket given"
echo "verified: $pid is the worker of $unit"
```

```sh
sh verify-worker.sh <pid> <session-id> <generation> <socket> && kill -TERM <pid>
```

The worker exits and systemd ends the rest of its unit's control group.

macOS (direct child workers of the LaunchAgent, not launchd jobs; each
leads a process group with its Provider subtree). Save as
`verify-worker.pl`:

```perl
# Read-only. Exits 0 only when PID is exactly the direct worker of SESSION
# with GENERATION on broker SOCKET and leads its own process group.
use strict; use warnings;
@ARGV == 4 or die "usage: perl verify-worker.pl PID SESSION GENERATION SOCKET\n";
my ($pid, $session, $generation, $socket) = @ARGV;
sub refuse { print STDERR "refused: @_\n"; exit 1 }
$pid =~ /^\d+$/ or refuse("PID $pid is not a number");
my $name = pack("i3", 1, 49, $pid);  # CTL_KERN, KERN_PROCARGS2
my $size = 1 << 20;
my $buf = "\0" x $size;
my $len = pack("Q", $size);
syscall(202, $name, 3, $buf, $len, 0, 0) == 0  # __sysctl
    or refuse("arguments of $pid unreadable: $!");
$buf = substr($buf, 0, unpack("Q", $len));
my $argc = unpack("i", $buf);
my $rest = substr($buf, 4);
$rest =~ s/^([^\0]*)\0+// or refuse("arguments of $pid truncated");
my $exec = $1;                                 # kernel-reported executable path
$exec =~ m{/cowboy-acp-worker$} or refuse("process $pid runs $exec");
my @argv;
for (1 .. $argc) {
    $rest =~ s/^([^\0]*)\0// or refuse("arguments of $pid truncated");
    push @argv, $1;
}
$argv[0] =~ m{(^|/)matrix-acp-worker$} or refuse("process $pid runs $argv[0]");
my %seen;
for my $i (1 .. $#argv - 1) {
    push @{ $seen{$argv[$i]} }, $argv[$i + 1]
        if $argv[$i] =~ /^--(session-id|generation|socket)$/;
}
for ([ '--session-id', $session ], [ '--generation', $generation ], [ '--socket', $socket ]) {
    my ($option, $want) = @$_;
    my $got = $seen{$option} || [];
    @$got == 1 && $got->[0] eq $want or refuse("$option of $pid differs from $want");
}
my $pgid = `ps -o pgid= -p $pid`;
$? == 0 or refuse("ps failed for $pid");
$pgid =~ s/\s+//g;
$pgid eq $pid or refuse("process $pid is not its process group leader ($pgid)");
print "verified: $pid is the worker of $session and leads its group\n";
```

```sh
perl verify-worker.pl <pid> <session-id> <generation> <socket> && kill -TERM -- -<pid>
sleep 5; pgrep -g <pid> && echo 'group still has processes' >&2
```

Verify: the PID is gone (and on macOS `pgrep -g <pid>` prints nothing); the
Machine logs `worker stopped by SIGTERM` or `declared worker has no running
unit; reporting it stopped`; and the session is still crashed in Matrix with
its history and crash detail. Its row stays, marked possibly stale, until
the Machine next reports its inventory. The next prompt or Retry starts a
new worker as usual.

## Component publication

The controller manifest is a JSON array of `DesiredComponent`. Each artifact
signature signs a version-three, length-prefixed UTF-8 transcript using OpenSSH
namespace `cowboy-machine-v1`. The fields, in order, are:

```text
cowboy-component-v3
<kind-or-kind-slot>
<version>
<generation>
<lowercase-sha256>
<raw-or-tar_gz>
<entrypoint-or-empty>
<canonical probe JSON or empty>
<automatic boolean>
```

A singleton `machine_host` may additionally declare
`session_deletion_journal: {"reader_schema":1,"writer_schema":0}`. The nested
object is closed and both numbers are required. Other component kinds, named
host slots, unsupported readers and any writer claim refuse at Controller
manifest acceptance and Machine preflight. A declaration changes the signature
domain to `cowboy-component-v4` and appends one ninth length-prefixed field:
the compact canonical JSON `{"reader_schema":1,"writer_schema":0}` (37 bytes).
All preceding fields retain the version-three order. An absent/null declaration
keeps the exact version-three transcript; no v3-signature fallback is attempted
for a declared reader. Older receivers that discard the new field cannot verify
its v4 signature, rather than silently treating it as a legacy claim.

This signed declaration is only a prerequisite. Portable selection still refuses
committed Session deletion state, including for a correctly signed declared
reader, until persistent floor and recovery admission exist. No writer, floor,
bootstrap replacement or automatic host update is authorized by this field.

Each field is encoded as `<byte-length>:<value>\n`; this prevents delimiter
ambiguity and binds both the readiness command and activation policy to the
publisher signature. An automatic component must declare a bounded `probe`
(`args` and `timeout_ms`). The Machine runs it against the staged executable
before changing any active or command symlink. A timeout, spawn error, or
non-zero exit leaves the prior generation active and reports a failed update.

The Machine downloads over HTTPS, verifies the SHA-256 and Ed25519 signature,
writes a content-addressed immutable generation, and atomically switches only
that component slot. Raw artifacts are single executables. `tar_gz` artifacts
must declare a safe relative entrypoint; absolute paths, parent traversal, and
archive links are rejected. Existing ACP workers and Zed worktrees keep leases
on their old executable; unrelated slots are not restarted.

The Machine supervises the active Code Adapter and the selected Matrix-managed
Zed adapter/server pair. A Zed adapter and server are paired only when their
component slots share the same compatibility key (normally the exact Zed
version); independently active but mismatched payloads are never launched.
Adapter generations restart independently when their
content-addressed links change. The Code Adapter revalidates every requested
root against the Machine's declared trusted workspaces before touching files or
Git, so remote sessions never fall back to the controller filesystem.
`max_sessions` and `draining` are reported by the host; Matrix derives active
leases from its persisted session ownership and refuses new placement when the
envelope is full or draining. Existing sessions remain pinned and resumable.
Legacy Provider CLI, provider adapter, managed Node, and ACP-runtime component
activation can still relaunch the small stable host during a rolling drain.
Schema-v2 Provider installation does not reconcile those slots: it stages all
private runtime artifacts inside the Provider generation, and detached workers
stay pinned to their original generation.

### Service-owned Provider authentication

Provider login is initiated once from the Service-level Providers surface, not
from a Machine. A Provider-declared temporary executor may run on an eligible
Machine in an isolated home, but it exports only the declared portable bundle;
after the Service durably commits and redistributes that generation, Matrix
removes the temporary executor home.

The Service encrypts one monotonic generation per Provider, seals it separately
to every enrolled Machine's public key, and reconciles online, reconnecting, and
newly enrolled Machines without another login. A Machine stores the sealed
replica even when the Provider is absent and materializes it only into the
matching installed Provider's private home. Machine inventory exposes replica
and materialization health, never login/logout or credential entry.

## Ownership

Matrix-managed Zed payloads and state live under the Machine root. Native Zed
continues to own `~/.zed_server` and its SSH bootstrap chain. The stable tunnel
carries Matrix adapter JSON, never Zed protobuf. Provider credential plaintext
is Service-owned; Machines hold only sealed replicas and the active Provider's
private materialized projection.
