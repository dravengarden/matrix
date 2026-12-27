# Joined service and Machine guest tests

These NixOS tests run only in disposable guests. Supply the existing
browser-free Machine copy as CANDIDATE and the staged session Pack directory
(including session-core Wasm) as PACK. The endpoint uses the service HTTP
router in process, a real Journal with its own witness, the native transcript,
account authority, Pack host, and one continuous dispatcher for the account.
The example is never installed. It uses the join at
175a2e1ff7336b92e84fe4289fb96dc43742df8c.

Run from the repository root in the queued development shell. Build on a
disposable copy so the after-commit pause never enters the workspace ledger.
Keep the build directory until the last Nix test finishes.

```sh
set -eu
export CANDIDATE PACK
scratch=$(bash tools/gate-tmpdir.sh)
work=$(mktemp -d -p "$scratch")
trap 'rm -rf "$work"' EXIT
mkdir "$work/next"
cp -r next/{Cargo.toml,Cargo.lock,crates,contract,fixtures,packs} "$work/next/"
touch "$work/next/.guest-copy"
python3 next/crates/real-program/instrument.py "$work/next"
(cd "$work/next" && cargo build -p real-program --example endpoint)
export DRIVER="$work/next/target/debug/examples/endpoint"
export RUNTIME="$(dirname "$(dirname "$(realpath "$(command -v workerd)")")")"
nix build -L --no-link --impure --expr '
  let project = builtins.getFlake (builtins.getEnv "PWD");
  in import ./next/crates/real-program/vm.nix {
    pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
    candidate = builtins.storePath (builtins.getEnv "CANDIDATE");
    driver = builtins.path { path = builtins.getEnv "DRIVER"; name = "guest-link"; };
    workerd = builtins.storePath (builtins.getEnv "RUNTIME");
    pack = builtins.path { path = builtins.getEnv "PACK"; name = "session-pack"; };
  }'
```

The Machine launches the fake worker through its own user unit. The test
transport maps the made-up provider digest to the Machine's empty built-in
command selector and back on inventory. The refusal test passes the absent
digest unchanged. It expects a negative acknowledgement and no worker.
The Machine's reason lacks unhanded proof, so the service conservatively
keeps the start unknown. A separate worker kills itself after logging its
first prompt, before acknowledgement. Both tests restart the endpoint and
check the full prompt and absence of automatic retries.

## Restart checks

Each trial uses fresh directories. The guest supervisor kills the endpoint
process group after a numbered SQLite commit or immediately after a command
write. It reads the stopped Journal read-only for the committed operations,
reopens the service and checks prompt text before repeating any request.
The new endpoint reconnects to the same Machine and repeats the original
operation IDs. A claim committed before handoff must stay unknown. Otherwise
the run must finish with exactly the expected answers and stop target.
One story stops the first turn with the second prompt waiting. The other
lets the second run and stops it. The worker independently logs each start
and command before applying it. A negative control doubles the approval
after reconnect and requires the extra call to be detected.

This tests process loss after commits. It does not simulate power loss,
provider installation, production authentication, multiple accounts,
or the production host. The fixture supplies admission, time and a local
WebSocket challenge check. No provider account is used.

## Two guests and a five-minute line outage

Add `wide = true;` beside `driver` in the expression above to run the
network story. The two guests have separate state directories and clocks.
The service guest owns the endpoint and WebSocket server. The other guest
runs the Machine copy, its broker and a Machine-started fake worker. A local TCP
relay there lets the unmodified Machine use its plaintext test mode. Only
the private VM network connects the two guests. This does not test TLS.

Each guest delays outgoing packets by 100 ms. The endpoint measures a
series of three WebSocket round trips before and after the outage. The
relay uses `TCP_NODELAY` towards the service. In a short comparison, the
default relay produced 201–444 ms samples, with a 442 ms sample before reconnect.
Disabling Nagle on that socket gave 201–202 ms across all six samples.

With the first turn running and the second text waiting, the supervisor
stops the relay for five real minutes. During the outage the worker
produces the first answer and question and keeps sending heartbeats to
its local broker. The supervisor coordinates the fake over the guest consoles.
It never copies the worker's events to the endpoint.

The same endpoint reconnects and consumes
replay. The story checks both answers, the question and its resolution,
the queue and the targeted stop. The supervisor compares the worker's
own log against the exact call sequence and waits for the last event's
acknowledgement. This covers a broken connection with failed redials.

## Silent connection

Use `silent = true;` to run the same story with both directions dropping
all packets for 36 seconds. The relay stays up. A ping must go unanswered
while the local WebSocket remains open. The Rust link must retire its
channel at the 30-second idle deadline without any further input. Only
then does the transport close the socket. The supervisor checks that the
channel expired before it restores traffic and checks replay and worker
calls as above. All elapsed times use local monotonic clocks.

## Worker end is a separate case

The stop in each story cancels a turn. These results do not establish that
a person can end a worker and resume on a fresh worker. In a separate guest
probe on this join, the Machine acknowledged `stop_session` and logged the
process exit. The service did not receive the exit event. After reconnect,
Resume was refused with “not accepted: worker not resolved”. The Machine
routes this command through session deletion. Neither an acknowledgement
nor an empty inventory proves exit to the service.

## Host process with HTTP and WebSocket dispatch

The host variant uses the executable from a supplied host commit. In the
same queued shell as above, set CANDIDATE, PACK and RUNTIME as above and
set HOST_COMMIT to the full revision to exercise. Use a fresh temporary
directory for the two guest binaries. For example, with scratch and work
created as above, run

```sh
export BINARIES="$work/guest"
mkdir "$BINARIES"
bash next/crates/real-program/host/build.sh "$HOST_COMMIT" "$BINARIES"
for SUITE in smoke edge stop drain wide silent; do
  export SUITE
  nix build -L --no-link --impure --expr '
    let project = builtins.getFlake (builtins.getEnv "PWD");
    in import ./next/crates/real-program/host/vm.nix {
      pkgs = project.inputs.nixpkgs.legacyPackages.x86_64-linux;
      candidate = builtins.storePath (builtins.getEnv "CANDIDATE");
      binaries = builtins.path { path = builtins.getEnv "BINARIES"; name = "as-host"; };
      workerd = builtins.storePath (builtins.getEnv "RUNTIME");
      pack = builtins.path { path = builtins.getEnv "PACK"; name = "session-pack"; };
      suite = builtins.getEnv "SUITE";
    }'
done
```

The archive receives the same ledger pause and a guest-only setup test
using the host's own WebSocket fixture. The fixture creates a synthetic
person, one-use enrollment, an account and a catalog. The host serves
commands, history and health over guest loopback. A test relay forwards
enrollment and the signed handshake to the host. It performs the fixture
launch translation described above and records each outgoing command.
The supervisor compares those commands with the worker's own log and
checks the transcript against the HTTP view. No TLS or external identity
provider participates.

The two local sweeps count changed ledger commits in an uninterrupted run
of each story, then run a fresh guest scenario per numbered cut and per
command. A cut before the listener starts requires a first connection
after restart. Later cuts keep the Machine alive for reconnection.
The edge suite covers refusal, death and the duplicate control. The silent
suite drops every packet in both directions for 36 seconds without
stopping the TCP relay. It requires the host to report the Machine away
after 30 seconds of silence, then checks replay and delivery as in wide.

Use `both` for concurrent stop and drain sweeps. Use a suffix such as
`drain-4-17-second` to reproduce particular cuts. The ordinary local
fixture lets the first worker update and question proceed once the second
prompt has been accepted, as in the network story. Use `race` to remove
that synchronization in both sweeps, or `overlap` for 24 uncut stories
with concurrent events. A command returning HTTP 500 triggers a read-only
lookup of the original ID for diagnosis. The trial still fails. Numbering
ends before fixture teardown, which can cause another ledger write.

## TLS and loss of the worker or Machine guest

Pass an additional Nix argument to the host VM expression. Use the pinned
Caddy package from the deployment flake, its proxy Caddyfile and the
complete edge unit from the deployment checkout. Keep these inputs outside
the public tree.

```nix
edge = {
  caddy = builtins.storePath (builtins.getEnv "CADDY");
  config = builtins.path { path = builtins.toPath (builtins.getEnv "EDGE_CONFIG"); name = "Caddyfile"; };
  unit = builtins.toPath (builtins.getEnv "EDGE_UNIT");
};
```

The two disposable guests use a private test network, a synthetic CA and
a test certificate. Both trust the test CA. Only the service guest runs
the proxy, with its normal service account, restrictions and port. The
Machine enrolls via HTTPS and connects via WSS. The synthetic person's
commands and history use HTTPS. The upstream relay runs on loopback,
forwarding commands directly to the host and using the guest Machine
adapter for the signed link. Internal health probes stay on loopback.

* `tls` runs the uninterrupted story. `wide` stops the proxy for five
  minutes. `silent` drops all packets for 36 seconds with the proxy up.
* `worker` sends SIGKILL to the guest worker during the first turn.
  `power` crashes the Machine VM during that turn, waits for the host to
  notice, then boots the same disk with the original enrollment.
  In both cases the test asks as a person to end the worker by attempt
  ID, then to resume. It expects one fresh worker and the original text
  still visible as unknown, with no second prompt. The fake worker logs
  starts before taking a nonblocking process lock and records any overlap
  as a permanent test failure. A refused Resume is a failure of this
  recovery story even when the refusal is safe.

The VM crash establishes loss of all processes in that guest. It cannot
prove what happens when only a broker dies and its worker survives.

## Offline installed provider checks

Pass `packages = { codex = …; antigravity = …; };` to `host/vm.nix`.
Each value is the immutable signed release content directory alone. Never
pass a state directory, account data or a login home. Use the host build
with both matching catalog manifests. Supply `acpWorker` as the pinned
release derivation containing `bin/matrix-acp-worker`. The guest takes
its external interface down. The Machine verifies the signed generation.
A guest launcher stages a byte-identical package file with test component
paths in a private directory and execs the unmodified release worker.
Only the ACP adapter is simulated. Other component commands fail closed.
The original release stays immutable. No test runs the vendor CLI.
The old scripted broker peer is restricted to the separate fixture provider.

* `suite = "startup";` checks Codex through running status. The test compares
  the process executable and the Machine snapshot with the pinned release.
  ACP v1 negotiation starts two adapter processes and creates one session.

* `suite = "codex-background";` runs the release worker and installed
  Codex ACP adapter. The guest sets the ELF interpreter on a private
  copy of the packaged Node runtime. A synthetic app-server starts
  `cat` on a pseudo-terminal and keeps it alive after cancellation.
  The adapter discovers it through the terminal list. Check the worker's
  count of one before `turn_ended`, the visible unsent Hibernate, and
  delivery of a queued second prompt once after the person dismisses End.
  Compare the Machine commands, transcript and app-server calls.
* `suite = "codex-thread";` uses the synthetic named profile and the
  host fixture's confirmed generation. For hosts with a login registry,
  guest setup binds the fixture grant and synthetic receipt to the
  guest's installed release and authentication contract. This does
  not test the host's login flow. The person approves the first
  question, stops that turn, queues a second prompt, explicitly
  resumes the stopped queue, ends the worker
  by its HTTP history target and resumes the same native thread.
  The ACP request ID is the string `"ask"`. Use `"codex-number"` for
  the same story with the number `42`. The worker JSON-encodes either
  ID and preserves the quotes on string IDs.
  `"codex-control"` omits only the question and approval to isolate
  later steps. The relay
  forwards the worker's original options and request ID unchanged.
  The call list distinguishes an active Stop from a late ACP cancellation
  after the first turn or during idle shutdown. Only the active Stop
  completes a prompt. Both prompts must reach ACP exactly once, with
  no second session/new, and the old PID must disappear before Resume.
* `suite = "codex-refusals";` checks the exact acknowledgement and
  process evidence for a missing, revoked or logout-reserved profile,
  two deliberately incomplete launch frames and an early worker exit.
  This measures Machine behavior independently of host classification.
* `suite = "codex-login";` uses a fresh guest-only signing key and
  a copy of the package with a synthetic device CLI. The real Machine
  verifies this generation, runs the stub and returns a native receipt.
  The relay acts as the login client and checks a subsequent profile
  query. No login frames from this exchange reach the service. This
  isolates the Machine protocol from the service login API.
  The guest user unit delegates a writable cgroup so the Machine can
  contain the login child. This probe excludes service login
  persistence and recovery tests. Supply only `packages.codex` for
  either of these two suites.

* `suite = "normal";` runs both providers. Use `"codex"` or `"antigravity"`
  for one. The guest creates named native profiles with synthetic metadata
  and empty JSON files at the declared credential paths. It checks first and queued prompts, a question and
  approval, turn cancellation, the HTTP history and the ACP program's log.
* `suite = "refusals";` checks the empty guest with no account replicas or
  floor policy. It requires the specific refusal for each package, kills
  the service, reconnects and checks for one attempt, retained first text
  and zero worker calls. It does not establish successful worker recovery.

For Antigravity, only the guest creates an enrollment key and a separate
test policy issuer. It verifies a detached policy signature before adding
the key-pinned policy to its own Nix store. The Machine checks the immutable
file, runs its confinement probe and signs the observation. The test relay
challenges it over the authenticated connection and checks the signed facts
again after a deliberate reconnect. The route lookup selects a dummy
interface with no gateway. This exercises the Machine side only.

The relay refuses deletion commands before forwarding them, even in the
loss tests. A hibernation needs a matching epoch, the hibernated snapshot
and a positive acknowledgement.

The guest follows ACP startup order. A new installed worker reports the
native thread ID, configuration options and running status. It sends a
snapshot with one pending prompt before the prompt acknowledgement.
Turn events then carry progress without a synthetic idle snapshot. Older
runs with an explicit ready event cannot establish prompt delivery with
this protocol. A session stuck before the first prompt fails the story
even if the broker successfully admitted the worker.

### Search runs and packaged units

For an uncounted Codex cut sweep, pass `search = true;` to
`host/vm.nix` with `codex-stop` or `codex-drain`. Each cut gets fresh
state. The guest logs the individual failures and fails the sweep at
the end if any case failed. Acceptance keeps the default of stopping
on the first failure. A control story must complete to enumerate cuts.

For the packaged login test, supply the matching service output and
`installation` output to `host/packaged.nix`, with `unit = null;`.
The guest uses the installation's systemd unit, temporary initialization
drop-in and credential paths. The drop-in is removed before normal startup.
The sign-in key and provider login are synthetic. The older standalone
unit fixture remains available by omitting `installation`.

### Project workspace guests

The Machine reads a versioned `/etc/matrix-machine/workspaces.json`.
The project guests check the revision and the exact roots advertised in
Hello. The checkout and the Machine's worktree directory are siblings
under the fixture user's home, separate from runtime state.

* `codex-empty` uses an empty list with a preflight-free service fixture
  to reproduce the Machine's exact start refusal. No worker may start.
* `codex-workspace` declares just the ordinary demo directory. The worker
  must answer one prompt there.
* `codex-adapter` probes the real Machine adapter directly. It rejects a
  sibling directory, isolates two sessions from a dirty Git checkout,
  restarts the Machine and checks that preparation reuses the first
  worktree with its draft intact.
* `codex-projects` requires the project-aware service. Only the service
  sends preparation requests in this case. The guest kills the service
  after the Machine creates the second tree but before it receives the
  reply. Recovery must wait for a person to choose the existing
  directory, even though this checkout finished. After End and a
  Machine restart the resumed ACP peer must find its original draft.
* `codex-empty-hold` checks that an empty advertised list holds the
  account before any start. `codex-roots-refusal` instead advertises a
  valid parent with a missing session subdirectory. Check the Machine's
  exact refusal and retained prompt, create the directory, then require
  a person's Resume to deliver once on the same connection.
* `codex-use` and `codex-fresh` each stop the guest Machine process
  group including Git while Git writes a 24,000-file directory. Restart
  the Machine with the same disk. On a reused tree the service must
  hold the first prompt until a person decides. The offline ACP peer
  counts the files it sees. Use must see the original partial checkout.
  Fresh must see all files in a different tree with the original session
  ID. Both preserve the original checkout and dirty source, deliver
  the prompt once and end the worker.

### Start and place checks

Use the installed Codex fixture above with a real Machine and worker. Each
case has its own guest, account policy and call log. The provider is offline.

* `codex-timer` sets a 1,800 ms idle delay. After the worker hibernates,
  an ordinary second prompt must load its thread and see the same draft.
* `codex-pressure` holds the first provider turn open with one place.
  The wait reason must name its occupant. Once the turn ends, require the
  matching hibernated snapshot before dispatching the other start.
* `codex-pacing` restarts the service during an initial pacing wait and
  checks both wait messages and the one eventual delivery.
* `codex-start-loss` reads the in-flight start, then cuts the Machine
  line before forwarding Ensure. On reconnect the same attempt must be
  unknown and the retained prompt must have no provider call.
* `codex-messages` sends three chunks with two message IDs and checks
  history and the referenced reply, including a read inside the separator.
* `codex-upgrade` also takes `previous`, a directory containing the
  guest service built from the earlier project revision without refusal
  handling. Keep the Machine and ledger, replace only the service and check
  that the stored refusal keeps the prompt until explicit Resume.
