# Execution connection recovery

## October 26 interrupted recovery after reboot

The `argus` session (`sess-1791711326382`) retained its queued message and
an uncommitted recovery while its Hawk execution keeper belonged to an earlier
host boot. Its Claude runtime was on OVH. Repeating the saved recovery refused
`EnvironmentLost` because the target had launch markers but no live keeper.

A pending operation now records append-only successor attempts after a verified
host boot change. Each successor retains the original operation, workspace,
executor and binding revision, but receives a fresh environment, incarnation
and private capability. The predecessor is fenced and archived before the new
contract is installed. Interrupted transitions resume from their saved record;
uncertain launches on the same boot remain refused. Native prompts and command
effects are never replayed by this mechanism. Codex and Claude share this
Machine lifecycle path; neither Provider package changes.

Committed operation repeats use only Describe of the installed binding. Loss
invalidates cached readiness, and the next dispatch creates a new recovery
operation from that binding. Replaying an older Recover after commit would let
the Machine replace a binding the Controller still considers installed.

Roll out the Controller observation change before the Machine successor writer.
Retain the accepted worker generation and native executor through the Machine
host release. After successor records exist, an older Machine cannot resume
those pending operations: recovery requires rolling forward to a successor-aware
reader. Do not delete records or roll back the Controller to a version that
replays committed Recover requests while this Machine writer is active.

The isolated `execution_attempt_recovery` fixture passed all 37 checks, including
both reboot boundaries and subsequent native tool execution without duplicate
effects. Machine tests passed 558 cases and Controller tests passed 701; both
Clippy gates passed. The full gate retains the component registry baseline
failure documented below.

## October 26 Clear after target reboot

`sess-1792637683704` recorded `context_cleared` at 01:46:16 UTC,
then failed Claude execution initialization at 01:46:32. Its target contract
still named revision one, its private host boot marker differed from Hawk's
current boot, and the exact execution unit was absent/inactive. The runtime
Machine was connected. `sess-1792501067332` retained the same combination of
stale target and startup failure earlier that day.

Clear started a replacement worker directly, bypassing dispatch's target
preflight. The deployed Retry fix did not cover this entry point. Replacing a
native worker cannot revive its bound target keeper, so Clear left the session
unusable even though both Machines were online.

For a bound session whose Clear would launch a worker, Clear now probes the
target without reusing cached readiness and completes the existing same-identity
recovery before clearing context. Target preflight failure leaves the conversation intact.
A changed session status or in-flight turn during the asynchronous check refuses
the stale Clear. A recovered target launches one fresh native context; queued
messages and pause preferences remain intact. Dormant workerless Clear still
does not start a worker. This shares Codex/Claude lifecycle handling and changes
no Provider package, execution protocol or Machine generation.

The isolated execution-session fixture's `execution_clear_recovery` scenario
kills only its disposable target keeper, changes its boot marker, reconnects
the target Machine, then submits the real browser Clear command. Acceptance
requires a new target incarnation, a ready replacement, unchanged worktree,
no replay during Clear, and exactly one command effect from the next prompt.
The additional `execution_clear_unavailable` check submits Clear while the
target is disconnected and verifies refusal without changing native identity,
binding or command effects. The combined fixture passed all 25 checks; the
Controller/core library suites passed 2006 tests and Clippy passed. The full
`check-compact` gate remains blocked by the pre-existing active component
package registry identity mismatch, also reproduced on the deployed baseline.
The broader durability proposals in
[disaster recovery](remote-session-disaster-recovery.md) remain separate work.

## October 9 pending delivery follow-up

Controller and Web activation, regression evidence, and the one targeted
stranded-worker recovery are recorded in the
[deployment receipt](releases/pending-delivery-2026-10-09.json).

The `fix falcon` session retained a Controller-owned unacknowledged prompt
while a second submission of the same text remained queued. Explicit recovery
preserved the former as a draft and paused the queue. This establishes the
blocked handoff, not why the original acknowledgement was absent. The old
session's 3.19.4 Provider and 25.8 MB transcript do not, by themselves, explain
the missing acknowledgement.

A sequenced `TurnEnded` naming the exact pending turn also proves worker
admission when the separate `CommandAck` was lost. Start events and active
snapshots precede the fallible ACP send, so they retain the pending prompt for
negative-acknowledgement recovery. Every 30 seconds a live
connection with pending prompts requests an adoption-only owner snapshot; it
does not resend prompts or request worker launch. Repeated config
snapshots can release an already-reconciled startup gate without replaying
preferences. Host Operator session inspection includes content-free delivery
state so a configuration wait, an unwritten prompt and a missing receipt are
distinguishable.

The browser separately bounds the receipt-to-transcript-echo gap. An accepted
queue mutation may disappear before the echo; its retained bubble must still
have a deadline. Repeated receipts do not extend it. A stale confirmation uses
the latest accepted queue snapshot to locate the delivered row. Timeout means
unconfirmed echo, not proof that execution failed, and never resubmits work.

These are Matrix transport and presentation responsibilities shared by Codex
and the Claude adapter; native runtimes still own turns and tool effects. No
Provider release, execution protocol or native model contract changes here.

## October 8 tool latency follow-up

The Controller still recorded OVH Machine and broker heartbeat timeouts after
the small-frame fairness change, including 16:11 and 16:21 UTC. Filtering only
lines containing both `ovh` and a selected timeout phrase missed broker records;
that filter is not evidence of an outage-free observation window.

At 16:14:10 UTC multiple independent executor sessions completed requests that
had waited about 18 seconds, within milliseconds of one another. The shared
Machine link preserves application FIFO, so a large message delays unrelated
tool requests and replies even when heartbeat scheduling is fair. Claude's
target hook path then sent a full native transcript for each hook invocation.
A live 1,942,094-byte transcript produced 2,589,478 bytes after base64 wrapping.
An independent OVH-to-Hawk SSH transfer took 9.832 seconds for 1 MiB, compared
with 2.535 and 2.721 seconds for empty SSH requests. Stormbird additionally
reported proxy UDP response timeouts; these are separate underlay evidence,
not proof that every slow tool call has the same physical cause.

Machine peers now separately negotiate `x-cowboy-machine-compression: zlib-v1`
alongside `chunks-v1`. Large messages compress only when this reduces their
size by at least ten percent. A high bit on the connection-local chunk length
identifies compressed payloads; the existing authenticated application messages,
worker protocol and durable records are unchanged. Compression uses an isolated
dictionary for each message; compression and decompression run off the async
executor. Both encoded and
decoded payloads retain the existing frame limit; malformed, truncated,
trailing, unnegotiated and oversized streams fail closed. Old peers keep their
existing text or chunked transport. Heartbeats still overtake chunks, while
application frames remain in order.

Fast zlib reduced that real base64 envelope to 1,003,942 bytes (61% fewer), in
41.24 milliseconds. This is a measured payload reduction, not a claimed 61%
end-to-end speedup. Regression tests reconstruct all application bytes, check
the following tool reply's order and reduced wire budget, and exercise real
WebSocket backpressure with compression both enabled and disabled.

The [accepted observation](experiments/machine-tool-latency-compression-2026-10-08.json)
links the protected host-maintenance receipt and records production negotiation
at 17:10:21 UTC. All 26 workers survived the host-only switch. Over the following
6.5 minutes, 2,663 execution RPCs begun after activation had a 170.6 ms median,
352.1 ms P95 and 3,874.3 ms maximum; no heartbeat or execution-response timeout
appeared in that observation. RPC duration excludes model generation and is not
whole-tool duration. This finite observation does not prove the underlying
proxy path will remain loss-free.

## Incremental hook transcripts

Claude Plugin 3.19.3 replaces repeated large transcript uploads with verified
appends. Native Claude still owns history on the runtime Machine; project hooks
still receive a complete, private snapshot on the execution Machine. For
transcripts of at least 128 KiB on a target with Matrix's file helper, the adapter retains one
latest base in memory and one private cache file per execution binding (each
bounded by the existing 8 MiB transcript limit). No transcript content enters
durable adapter state or telemetry. Retained older keepers without the helper
and smaller inputs keep the bounded full-copy behavior. Python is not used by
the 3.19.6 adapter for this path, range reads or symlink resolution.

Only an exact byte prefix permits an append. The target verifies both the base
and assembled SHA-256 digests before exposing an exclusive per-hook snapshot;
hooks never receive the cache path. Snapshot preparation is serialized, while
hook commands can still run concurrently. Truncation, compaction and rewrites
send a new full base. A missing, changed or symlinked cache explicitly requests
a full refresh before any hook runs. Transport errors never retry a process
start; the next distinct hook starts with a fresh base after uncertainty.
Each invocation removes its temporary inputs and snapshot. The single cache is
disposable, replaced atomically, and contains only the latest bounded copy.

Source regression exercises a multi-megabyte Unicode/CRLF transcript, concurrent
snapshots, zero-byte unchanged uploads, cache damage, rewrites and a lost
preparation receipt. Packaged-native acceptance additionally requires repeated
target hooks to read the original large prompt after subsequent history appends.
This optimization reduces transcript transfer, not model requests or the
underlying network's round-trip time.

The [3.19.3 release receipt](experiments/claude-hook-transcript-release-2026-10-09.json)
records all 92 packaged-native checks, 252 source tests, Catalog/worker
compatibility, public artifact readback and completed OVH installation. The
synthetic 2,300,000-byte fixture uploads 23 bytes on its next append and zero
body bytes when unchanged; these exclude control framing. Existing running
sessions keep their generation until the normal idle upgrade, so installation
alone is not evidence of lower latency in an already running native process.

Codex owns execution semantics and resume; this host-to-host transport gap is
outside the native runtime. Claude shares the same transport, with no separate
tool or session implementation. Delete this framing extension when the owning
Machine transport provides bounded compression and heartbeat isolation itself.

## October 8 Claude execution endpoint recovery

At 14:42:10 UTC, `sess-1791173104587` exhausted the worker's 180-second
execution response deadline and its private endpoint disconnected. At 15:44,
after Machine heartbeats had recovered, the same native Claude process still
rejected Read with `Execution unavailable; no replay` and refused Bash because
its target PreToolUse hook could not run. The Plugin's `Connection.closed`
flag was permanent: new calls never attempted to reconnect.

Claude Plugin 3.19.2 reconnects only for a new call, authenticates against the
original private descriptor, and initializes with the original executor
session ID. Concurrent callers share one handshake. A changed executor
identity is refused; explicit shutdown remains terminal. Calls whose replies
were lost still fail without replay, including writes and process starts.
Codex retains its native executor-session recovery; this change belongs to
Claude's existing Mods adapter and adds no Columbus session state.

The WebSocket regression commits a write and drops its acknowledgement, then
checks concurrent new reads, one reconnect, unchanged executor identity and
exactly one write. It fails on the previous Plugin. Packaged acceptance also
closes the real worker endpoint and exercises Read and Bash again inside the
same native Claude process, with the runtime filesystem untouched.

Official tool and Mods contracts were checked on 2026-10-08:
[tools](https://code.claude.com/docs/en/tools-reference),
[events](https://code.claude.com/docs/en/plugins/mods/events), and
[versioned types](https://code.claude.com/docs/en/plugins/mods/create).
CLI 2.1.287, ACP 0.84.0 and executor 0.159.3 remain pinned. No tool inventory,
schema or native hook disposition changes; only the existing adapter's
connection lifetime changes. Installed idle-session convergence and retained
busy generations must be reported separately from package publication.

The [release receipt](experiments/claude-execution-recovery-release-2026-10-08.json)
records the exact packaged 91-check acceptance, current/rollback Catalog
readers, old/new worker coexistence, public artifact hashes and completed OVH
installation. Version 3.19.2 is active on OVH. Existing sessions retain their
generation until the configured one-hour idle upgrade gate permits replacement.
The original session resumed with the same native ID and completed `echo ok`
on retained 3.19.1; this production recovery is distinct from the packaged
3.19.2 same-process reconnection proof. Busy sessions were not interrupted.

The October 7 incident combined Machine connection replacement with a native
execution readiness failure. The Create dialog exposed the connection fence;
several Claude sessions encountered the installation reconciliation fence;
a Codex Remote session retained a failed target environment.

## Evidence and limits

At 20:32:25 and 20:34:59 Asia/Shanghai, the Controller recorded OVH's 45-second
Machine heartbeat deadline, followed by reconnection approximately two seconds
later. Broker heartbeat failures also occurred. The first Claude 3.14.0 install
retained an unknown staging receipt after its connection-bound authority ended.
Later reconciliation and an independently recorded installation completed;
inspection now reports `requires_reconciliation=false`. Historical unknown
receipts are preserved, not rewritten as success.

The affected Codex target keeper was ready at 20:31:52, but its first observed
endpoint connection arrived at 20:32:31. Native execution recorded a fixed
10-second initialize-handshake timeout. The adapter had already treated
`environment/add` success as readiness, although that API registers lazily.
Subsequent turns therefore inherited the failed environment.

A contemporaneous OVH TCP observation showed approximately 469 ms RTT,
449 KiB retransmitted out of 8.3 MB sent, and roughly 1 Mbps delivery. Existing
Machine writers serialized whole WebSocket messages, including multi-MiB
session traffic and heartbeats, with a 15-second whole-message deadline.
Independent writer tasks alone cannot prevent a large frame from delaying
heartbeats on a slow connection. This establishes an application-level failure
mechanism; the observation does not identify the physical cause of packet loss
or prove which historical frame triggered each disconnect.

## Recovery boundaries

Machine peers negotiate `x-cowboy-machine-transport: chunks-v1` in their HTTPS
upgrade. Both endpoints must agree; older peers retain text framing. Large
messages use bounded 16 KiB binary chunks and one bounded reassembly buffer.
Only heartbeat and WebSocket control traffic can overtake these chunks.
Application messages retain FIFO ordering and the existing authenticated
Machine/worker contracts and durable codecs remain unchanged. Malformed,
oversized, interleaved or unnegotiated chunks close the connection.

Creation may recover Inventory, PrepareRuntime and Prepare against a replacement
Machine connection for a bounded period. It retains the original session and
preparation inputs, relying on the target's existing exact-identity observation.
It never retries arbitrary execution calls, closes, user turns or installations.
Old-connection receipts cannot authorize a new connection.

The private Codex launcher uses native `environment/info` to establish readiness
and recover the same bound environment before exposing initialization success
or forwarding thread/turn startup. `environment/status` only observes and is
not a recovery API. Readiness queries have bounded retries; the user request is
forwarded once, or receives an error without dispatch. A later request can retry
readiness without changing placement or native thread identity. Outer worker
startup deadlines still apply.

This is an adapter around the native Codex environment API, not an alternate
executor. Remove it when the pinned native/ACP path guarantees readiness and
same-environment recovery itself. Claude shares the Machine transport fix;
its Mods adapter and installation safety fences remain independently owned.

## Validation

Rust regressions cover actual WebSocket backpressure, heartbeat interleaving,
application FIFO, old-peer framing and invalid chunk rejection. Creation tests
cover same-identity recovery and stale receipt fencing. Launcher tests cover
lazy registration, transient and persistent failure, recovery on a later turn,
and single dispatch of user requests.

`tools/execution_handshake_recovery_probe.py` runs the pinned native executable
with isolated homes and a loopback byte relay. It delays the first genuine
initialize reply past 10 seconds, then requires a second connection, successful
thread creation and target-owned guidance. No model request or Service credential
is used. Native 0.159.3 with SHA-256
`8bf204b36a2f6dd0dab73aa2f639892e67ef9ac8befccb4a05b1496ebf25c479`
passed in 11.121 seconds with two connections. This is recovery evidence, not
a production deployment receipt.

## October 8 small-frame replay follow-up

OVH repeatedly reauthenticated while Controller logs reported both the
35-second broker watchdog and the 45-second Machine watchdog. The host service
had zero systemd restarts; worker recovery and execution-response timeouts
followed the connection losses. An established Machine socket had sent about
40 MB while its last received application bytes were over 100 seconds old.
These observations identify the affected transport, but do not attribute every
historical disconnect to one frame or establish the physical loss mechanism.

The chunk writer admitted urgent traffic only while splitting a large frame.
During a backlog of small application frames, new heartbeats waited behind the
entire replay, including small frames already moved to the writer's private
queue. A deterministic sink that injects a heartbeat during the first of 32
small writes reproduced that ordering failure on the deployed implementation.

The writer now checks for urgent traffic between small writes as well as
between chunks. Both drains are bounded; application frames retain FIFO order,
and a silent connection retains the existing watchdog deadlines. The regression
requires the heartbeat immediately after the in-progress first write and
checks every application frame's original order. This transport is shared by
Codex and Claude; it does not change their native execution or recovery APIs.

The first deployment still experienced watchdog failures under production
replay. A second deterministic test uses a separately scheduled heartbeat
producer and a ready sink: the private queue drained all 32 small frames before
the producer could run. Priority alone cannot help a heartbeat that has not
been enqueued. The small-frame path now yields after each write, matching the
existing chunk path. Both regressions are required: prompt producer scheduling
and urgent-message ordering. This follow-up does not extend watchdog deadlines
or treat bulk byte progress as a broker heartbeat.

## Explicit execution lifetime recovery

An upgraded Machine does not replace the keepers of existing sessions. Keepers
from before the completed-operation tombstone eviction fix can exhaust their
65,536-entry ledger and refuse subsequent operations with `capacity`, including
launcher initialization. An established transport and a quick target refusal
distinguish this failure from a network watchdog timeout. Updating the Provider
alone does not update these already-running execution processes.

The runtime worker is another independent release boundary. OVH's retained
`worker-748825b42b4302fe26ca` (source `660a714b`) predates `464818d9`, which
normalizes native parameterless `params: null` requests to the execution wire's
required object. That worker can connect successfully and then prevent Codex
initialization from completing. Its replacement requires explicit worker-pool
maintenance, not merely a host-only Machine update. Preserve busy workers
through the host transaction, then use the owned generation handoff or scoped
Session recovery to replace them. Never change a Session's workspace or native
conversation to hide a worker-version mismatch.

Host-delegated `matrix operator execution-sessions` lists bound sessions.
`matrix operator recover-execution --session ID` returns a plan and exact request.
Save its `data.request` object, then apply it with
`matrix operator recover-execution --session ID --request FILE`. Only the local
Operator socket exposes this maintenance API; runtime and target Machine protocol 27 is
required. Active turns/background work refuse unless the saved request explicitly
sets `interrupt_active_turn: true`. Interruption stops commands; uncertain effects
must be inspected, never automatically replayed.

The Service first commits a non-runnable recovery intent. The target records the
exact operation, closes the old lifetime, archives its state, and starts a new
incarnation with the same native executor and worktree. Native conversation,
Provider, credentials and queued messages stay in their existing Session record.
An explicit worker recovery command resumes that conversation after the new
binding is committed; ordinary worker adoption still cannot change placement.
Queued messages pause in the current Controller. Unacknowledged prompts are
retained as durable unscheduled drafts for inspection, never automatically
replayed after another Controller restart. Codex and Claude share this Machine lifecycle; each keeps its own
native conversation and Provider adapter. This layer owns the cross-Machine
process replacement gap, not native execution. Remove it when native runtime
recovery can safely replace and attest the bound remote process itself.

After a lost response, repeat only the saved request. Its operation identity and
binding revision prevent creating a second lifetime. A recorded but unobservably
started target remains fenced; recovery never clears a native start marker to
guess that replay is safe. Older readers preserve the opaque recovery intent and
refuse launch. A successful target receipt is not proof of Provider readiness:
observe the resumed Session and target connectivity before reporting success.

### October 9, 2026 production recovery

Controller `d2e5e752` and the OVH Machine were activated with successful owner
receipts. Hawk activated writer-host `f7236e0c`, retaining both schema-one writer
capabilities, with a same-revision, same-generation reader recovery artifact.
The selected worker generation is `worker-db4bc66cf4d579fbffa6`.

All 26 OVH-to-Hawk bound Sessions reached `running`; all 26 target keepers and
their 26 OVH workers were observed on the accepted binaries. The 23 vulnerable
keepers were replaced. The other three Sessions also needed worker recovery
after their exited/crashed runtime was observed. Workspace paths and directory
device/inode identities were unchanged. All 22 nonempty native conversations
retained their IDs. Three previously cleared Claude Sessions and one empty
Codex Session acquired fresh native IDs; their event records contained no user
messages or tool history. Recovery did not submit synthetic user prompts.

Exact artifacts passed 15 Session recovery checks, 11 keeper checks, 34 Codex
worker checks and 86 packaged Claude worker checks. The complete repository
gate also passed. After the maintenance window, the Controller observation
contained no new capacity, watchdog, timeout or session error. This observation
establishes startup/readiness recovery, not a guarantee against future network
faults. Queues remain paused for inspection; uncertain prompts remain drafts.

Sanitized artifact and activation evidence is recorded in
[`experiments/remote-execution-recovery-2026-10-09.json`](experiments/remote-execution-recovery-2026-10-09.json).

### Large hook transcripts and restricted target PATH

A later `OVH auto cleaner` tool attempt exposed a separate defect: its native
transcript was 7,339,309 bytes. The target's service PATH did not contain Python,
so the optional incremental helper fell back to one full `fs/writeFile`.
Base64 alone expanded that request to 9,785,748 bytes, above the worker's
7,340,032-byte invocation limit. Validation rejected it before target admission;
the PreToolUse guard correctly refused the Bash call but reported only that the
hook could not run. Startup readiness did not exercise this large-input path.

Claude Plugin 3.19.5 bounds transcript and hook-input uploads to 3 MiB raw chunks before
assembling a private target file. Both first/cache-miss copies and the no-Python
fallback use that path. Assembly has a unique temporary path, cancellation on
unknown results and cleanup; it never retries a hook. Python discovery also
checks the standard Linux and NixOS system locations when PATH omits them, so
Hawk can use verified append-only synchronization without changing user PATH.
The wire limit and the project's hook decision remain unchanged.

Regression coverage includes 8 MiB snapshots with and without Python and
over 6 MiB of genuine native history accumulated across ordinary-sized turns
in the packaged hook scenario. That history exceeds the invocation limit after
Base64 encoding and must still reach target hooks intact. Each UserPromptSubmit
guard also receives its complete input. A separate fresh native executor probe
checks an 8 MiB hook input without exceeding Claude's per-turn context budget.
Native Claude/ACP pins and public tool/Mods
contracts are unchanged; only private transcript transport and helper discovery
change.

The [release and recovery receipt](experiments/claude-hook-frame-recovery-2026-10-09.json)
separates package acceptance, OVH installation and the affected session's adoption.

### Matrix-owned target file utilities

The 3.19.6 adapter removes its Python programs. The execution keeper's own Rust
binary implements bounded snapshot assembly, whole-file-stamped range reads
and symlink resolution. The keeper supplies its immutable absolute executable
path as `COWBOY_EXECUTION_FILE_HELPER` in the owned executor environment; this is
private executable wiring, not a behavioral setting or operator PATH lookup.
The reserved Matrix environment namespace cannot be supplied through an
operator's target environment configuration. No helper is uploaded into a
project or downloaded on demand.

Native Codex still supplies filesystem RPCs, process execution, cancellation
and remote environment binding. Its current filesystem interface lacks the
verified append/snapshot and whole-file-stamped range operations this adapter
needs. The narrow extension is an ordinary native `process/start` invocation
of the owned utility, with the existing keeper ledger and permissions. No new
RPC, execution authority, Provider-specific keeper state or replay mechanism
is introduced. Remove these utilities when the native interface supplies the
same bounded operations and integrity guarantees. Claude is adapter-backed;
Codex's native tool contract remains unchanged.

Deploy the updated target keeper and recover its execution lifetime before
expecting incremental behavior from existing bindings. An older retained
keeper remains compatible through bounded full copies and ordinary file reads;
it does not regain Python dependencies. Projects may still explicitly use
Python in their own commands or hooks. Development and acceptance fixtures
also use Python; neither is an implicit Matrix production runtime dependency.

The [owned utility deployment receipt](experiments/cowboy-owned-file-helper-2026-10-09.json)
records native acceptance without an interpreter on PATH, Hawk activation and
OVH installation. The affected session's keeper has been recovered with its
native identity and worktree preserved; adoption of the new Provider remains
separate from installation and must be verified per session.


## Host reboot and execution lifetimes

A Machine connection and a saved Unix socket pathname do not prove that a
session's execution keeper survived a host reboot. Previously, connecting to
that stale socket returned `Unavailable`. The worker retried the same dead
binding until ACP initialization or native resume timed out. Recreating only
the agent worker could not repair the target lifetime.

Before delivering a session's next queued prompt, the Controller now checks
readiness of its exact target binding. Cold agents and cache misses ask the
target to `Describe` itself. A healthy keeper is reused, including
after a Machine process reconnect. A missing/refused socket is classified as
`EnvironmentLost` only when a private launch-time host boot marker differs from
the current Linux boot, or the exact transient systemd unit is both absent and
inactive. Timeouts, permission failures, connection resets, active/failed units,
and invalid identities never authorize replacement.

For a proven lost lifetime with no active worker turn, outstanding runtime
prompt, managed call or background work, dispatch runs the existing durable recovery
transaction before starting the native agent. It records a non-runnable intent,
archives the old target contract, creates a fresh execution incarnation, and
CAS-publishes its receipt. The native conversation ID, provider generation,
workspace and queued prompt identity stay unchanged. Recovery does not cancel a
live turn or replay an earlier tool invocation. An uncertain effect stays
uncertain; loss of a command's receipt is never permission to run it again.
Only the newly dispatched prompt can run after the fresh native resume.

Dormant historical sessions are repaired when the user next sends work; startup
does not launch every old worker. Interrupted automatic transactions retain their
exact `execution-wake-*` identity for observation on retry. Explicit Operator
maintenance remains separately fenced and keeps its queue paused for inspection.
Turn preflights are bounded and concurrent across sessions so an unavailable
target cannot block unrelated message delivery.

Retry must enter that same dispatch preflight before recycling a split-runtime
worker. Eager retry preparation used to restart the native agent with the old
binding, so its startup could fail before target recovery ran. If startup failed
before any user event reached history, Retry also found no previous prompt and
left the first message stranded. Retry now defers split-runtime preparation to
dispatch and drains the original queued message when history is still empty,
preserving its message identity and attachments without adding a duplicate.
Unit regressions cover both boundaries, including repeated Retry clicks and
preservation of the native conversation ID.

The disposable execution-session conformance fixture can enable
`execution_boot_recovery`. It loses only its own keeper process, changes its
private boot marker, then checks a fresh execution incarnation, the unchanged
native conversation and worktree, and exactly one new command effect. The same
fixture first checks ordinary Machine restart without replacing the live keeper.
This simulates process loss across a boot boundary without rebooting production
or force-triggering a panic. Unit coverage rejects transient transport failures
and refuses reuse of a launch contract from another boot.

Codex and Claude still own their native conversations and turn semantics. This
reconciliation belongs to Matrix's external target-process lifecycle, outside
those native runtimes; both providers share it.

The reboot fixture covers both a cold agent and an idle agent that remains on
the runtime host while only the target keeper is lost. Automatic replacement
also preserves the user's queue pause setting.

### Idle sessions after a reboot

A prompt's preflight is not the only thing that starts a worker: Reload and
Provider updates do too, and a worker launched on a lost lifetime can only fail
closed before readiness. The Controller therefore runs a reconciler that
Describes every idle, unpaused bound session once per target connection and
recreates a proven-lost lifetime through that same preflight, at most four per
30-second pass. Once a target proves a lifetime lost, `start_session` refuses to
launch on it, Reload recovers instead of replacing the worker, and a Provider
update is refused until the lifetime is back. The background-task count mixes
shells that died with the lifetime and never report an end with subagents that
live in the worker, so after the proof it holds automatic recovery for only five
minutes. The reconciler rechecks pause, hibernation, in-flight prompts and the
Provider lifecycle fence after its awaits, before it moves a worker. Busy,
paused, dormant and crashed sessions are left to their own paths: a prompt or
Reload recovers them.

### A turn in progress when the target reboots

Recovery waits for an idle session, so an agent that was mid-turn kept calling
the dead keeper: every later tool call of that turn failed and the agent
retried until it gave up. When a forwarded call returns `EnvironmentLost` for a
busy session, the Controller asks the target to prove the loss again through
the read-only `Describe` (a contract-read failure alone is not proof), checks
that the session is still busy on exactly that binding after the await, and
then cancels the turn once per lost incarnation. The turn ends as an ordinary
cancelled turn; the next prompt's preflight recreates the lifetime. The cancel
deliberately sets no Interrupted status: that would clear live background-task
evidence, could release a newer prompt's in-flight guard and blocks managed
child hibernation.

A 2026-10-22 production drill on a temporary OVH-runtime/Hawk-execution Claude
session stopped the target keeper during `sleep 40` with the agent told to
retry up to ten times. Before the change, every retry failed (a blocked
`PreToolUse` hook after the first unknown result). After Controller `ad39be94`
the interrupted call failed once, the turn ended `Cancelled` about a second
later, and the next prompt ran on a fresh keeper in 21 seconds. The same drill
confirmed idle keeper loss and SIGKILL of the whole OVH worker unit (idle or
mid-turn) recover on the next prompt with native history intact.

A live agent may reuse a readiness result tied to the exact binding and the
current authenticated target connection. Reconnecting the Machine invalidates
it even if an epoch string is reused. A terminal `EnvironmentLost` reply also
invalidates its matching result; a late reply for an older binding cannot erase
a newer result. The bounded cache avoids putting a second target round trip in
front of every healthy warm turn, and preserves tools during observation of an
already committed recovery receipt. Cache eviction only requires another
`Describe`; it never permits recovery without target-owned proof of loss.

Recovery owns the replacement worker launch until readiness is acknowledged.
A concurrent ordinary session ensure cannot adopt the old worker with the new
binding. Configuration and the new prompt remain queued behind the existing
reset gate; the broker's execution identity checks remain strict.

The Hub retains an epoch-scoped dispatch ownership guard from queue removal
through channel transfer and asynchronous preflight. Idle snapshots and duplicate
turn-completion events cannot release it before runtime handoff. The guard is
shared by request clones and releases only its own epoch, preserving per-session
ordering while unrelated sessions preflight concurrently.

Shutdown cancels target preflight cooperatively and returns an undelivered prompt
with its original identity before the persistence writer drains. The dispatcher
is joined rather than aborted while it may still own prompts. The isolated
fixture stops its Controller with a blocked target, then verifies the persisted
prompt survives restart and executes exactly once after its inspection pause lifts.

A ready replacement keeper alone does not prove that worker replacement finished.
After a Controller interruption, a surviving worker's exact previous binding can
reconstruct the original `execution-wake-*` operation. Matrix must observe that
same target-owned receipt and finish replacement before ordinary ensure or prompt
delivery. This also checks retained declarations of exited workers. Unknown or
nonmatching recovery identities remain fenced for explicit inspection.

Resident host releases retain both the accepted worker bundle and its native
execution runtime from `cowboy-workers`, while selecting the current keeper.
Advancing main's Provider runtime does not authorize changing an old binding's
executor digest. Full worker releases remain the separately accepted upgrade
boundary. Validate the host artifact's actual execution configuration, not only
its worker-generation marker, before rollout.

Target readiness and runtime admission are separate steps. Automatic preflight
may finish a target transaction without allocating an agent. The Supervisor then
holds one existing reload lease across worker replacement and prompt handoff:
cold initialization obeys drain, capacity and memory guards; replacement of an
existing worker does not consume a second slot. A refused launch retains the
prompt and the committed target receipt for the next admitted attempt. Explicit
Operator recovery uses the same launch admission.

Current-turn delivery is also unfinished activity. Operator diagnostics expose
its content-free pending identities, and automatic recovery refuses replacement
until both ordinary prompt delivery and current-turn receipts are settled.

Clearing conversation context retains ownership of any prompt still awaiting
execution preflight. Only the old runtime turn loses its in-flight guard; newer
messages remain queued until the pending prompt is handed off or restored at
the queue head. Reset cannot let a newer message overtake that prompt.
