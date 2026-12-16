# Durable core installation attempts

Status: 2026-09-14. The schema-two target/receipt writer is
[published and active on Controller and Machine](releases/plugin-install-writers-2026-09-14.md)
after the [actual reader floor](releases/plugin-install-receipt-readers-2026-09-14.md)
was accepted. Its connected installation gate passed twice, followed by 240
post-activation actual-reader checks. Paused recovery readers may still return
503 for a fresh install; current writer admission is not a replay grant.

The finite Service installer records install and upgrade attempts in
PostgreSQL/SQLite before any authentication sync or installation dispatch.
The historical schema-one writer milestone is
[recorded separately](releases/plugin-install-journal-2026-09-14.md). This remains
one core lifecycle; production Plugin installation, native-generation restoration
and independently authorized compensation were not performed by this release.

## Identity and authority

The install request includes a bounded `operation_id`, exact version and composite
artifact digest. Core captures the original Operator credential before awaiting
storage, then consumes that confirmation into one exact intent. The intent binds
Service, actor, Machine, Plugin kind/version/digest/fingerprint, the SHA-256 of
the complete trusted envelope, one transport request ID, and the original
deadline. It contains no package bytes, download URL, credential, error payload,
connection token or serialized grant.

Schema two additionally binds a closed Machine target: genuinely vacant,
installed incarnation plus digest, or removed incarnation. Core observes that
target on the original protocol-19 connection before binding the confirmation;
it requires Machine admission readiness, never synthesizes vacancy from inventory
absence, and preserves the confirmation's original deadline through that wait.
The complete intent, including actor and target, is hashed into the Machine step.
Schema-one intent bytes remain unchanged and readable; they cannot enter the new
coordinator or gain a target retrospectively. Fresh execution has no legacy RPC
fallback. See [Machine attempts](plugin-machine-install-attempts.md).

The existing five-minute monotonic budget and continuous credential, Catalog,
compatibility and original-connection checks still apply. SQL waiting does not
renew them: authorization is checked after the progress commit, immediately
before dispatch. Closing the HTTP observer does not cancel the admitted task.

One request ID is used for one live Machine command. A repeated operation ID
returns historical evidence with HTTP 409 and `execution_authorized: false`;
changed actor/target/version/digest cannot observe it through that duplicate
request. Neither case dispatches again. A fresh ID cannot bypass an unfinished
installation slot. The database also serializes install and uninstall claims
across their two journals, in addition to the existing process-local guards.

## Durable progress

```text
Prepared → [SyncingAuthentication] → Installing → MachineAcknowledged
   │                 │                  │                 │
   └─────────────────┴── Aborted*        │          Completed / AuthenticationPending
                                        └── NeedsAttention
```

Any interrupted nonterminal phase can become `NeedsAttention`.
For schema one, `Aborted` means no **installation** was dispatched. Schema two
also permits an exact durable Machine `Rejected` receipt, which proves rejection
before Staging, not that no command was sent. Both may follow a Service-auth
replica sync. From `Installing`, only proven not-sent or this matching typed
rejection can release the slot. Generic ACKs, unavailable or mismatched evidence,
lost replies, connection changes and ambiguous writes remain fenced; no forward
replay or inverse is sent.

Schema two atomically saves the full bounded, checksummed Machine receipt and
Service phase in the same transaction. Only exact `Applied` can enter
`MachineAcknowledged`, `Completed` or `AuthenticationPending`; Pending/Unknown
becomes `NeedsAttention`. A completed `Unknown/Staging` remains in that phase as
historical evidence, but its pre-activation boundary is eligible for the
separate audited staging resolution below. Receipt CAS requires the identical original intent,
Installing phase and no existing receipt. Duplicate, uncertain and terminal rows
cannot be overwritten by this forward writer, even with a later successful
observation. Recording evidence does not require renewed effect authority.

Machine evidence is saved before post-install authentication sync. The
reservation is released only after `Completed`, `AuthenticationPending` or
`Aborted` commits. Failed/ambiguous progress commits cannot authorize the next
effect or release the reservation. Recording a storage failure never overwrites
a terminal outcome or repeats a command whose COMMIT response was lost.

A freshly delegated host Operator can close the specific lost-reply case with:

```bash
matrix operator reconcile-install \
  --machine <machine> --plugin <plugin> --operation-id <operation>
```

The private action reloads the exact fenced schema-two Service record, binds a
new two-minute Operator authority to that complete snapshot, and asks the
currently authenticated Machine only for the original durable step. It never
sends `InstallPluginStep` and never derives an outcome from current inventory.
A matching terminal `Applied` receipt or matching pre-Staging `Rejected` receipt
can advance the Service journal and release the slot. A matching completed
`Unknown/Staging` receipt takes a separate path: the same live connection must
report the original durable installation target exactly, then the Service
atomically records the new actor, complete operation digest, target and time in
`plugin_install_staging_resolutions`. The original operation and uncertain
Machine receipt are never rewritten. This resolution permits a fresh operation
identity; it does not repeat the old command or authorize installation itself.
An operation retired from `Prepared` (a storage failure or restart before
`Installing` committed) never reached the Machine: the step is sent only after
that commit. Reconciliation records it as `Aborted`/`transport_not_sent` without
contacting the Machine, which releases the slot; startup no longer re-fences it.
Pending, Unknown at Activating or later, changed targets, missing/conflicting
evidence, offline Machines, revoked grants and expired observations leave the
original fence in place. A saved Applied receipt interrupted after
`MachineAcknowledged` can resume only post-install finalization; it cannot be
replaced. Agent Providers repeat the ordinary post-install authentication sync,
falling back to `AuthenticationPending` without replaying installation.

On explicit Machine installation-writer admission, an abandoned `Pending/Staging`
attempt is durably completed as `Unknown/Staging/Interrupted`. The Machine holds
its journal process lock and lifecycle lock and verifies there is no live
continuation. Activation requires a durable `Activating` receipt first, so this
transition proves only that preparation stopped before activation. Reader-only
startup preserves the original bytes; live attempts remain untouched. A failed
receipt write poisons admission.

An abandoned Pending/Activating attempt is also settled on writer startup
when the stable installation journal and verified active link agree. If the
original target is unchanged, the installation transition never began; the
Machine records the same retryable interrupted-preparation receipt. If a stable
Install transition names the requested generation and exact predecessor
revision, the Machine records Applied using that transition's revision.
Incomplete transitions (including uncertain authentication projection) and
contradictory evidence stay fenced. After restart, use the exact existing
operation ID with the reconcile-install command above, not a new install.
No activation is repeated.

Reboot convergence requires that this exact case recover without a human step.
On every authenticated Machine connection (retried briefly while the original
observer may still be settling), the Controller inspects only slots it holds as
`NeedsReconcile` with exactly one unresolved schema-two attempt interrupted
from `Installing`. It takes the same reconciliation fence as the Operator path,
asks the captured connection for the original step and accepts only
`Unknown/Staging/Interrupted`. It records that receipt with the snapshot CAS,
then requires the same connection, with installation admission enabled, to
report the original target exactly, and commits the ordinary audited staging
resolution with actor `admin:cowboy-controller:interrupted-staging`. Any other
outcome or reason (`Pending`, `EffectFailure`, `Expired`, `Activating` or
later), a changed target, a replaced connection or a live fence leaves the slot
for Operator reconciliation. This does not replay an install or infer success
from inventory.

If the original observer timed out before the Machine completed Staging, the
first reconciliation records the later exact `Unknown/Staging` receipt with a
complete-snapshot compare-and-swap. It returns HTTP 202 with
`receipt_recorded: true` and `requires_reconciliation: true`; the slot remains
fenced. Invoke `reconcile-install` again with the **same** operation ID so fresh
Operator authority binds the newly recorded snapshot. The second request can
perform the existing unchanged-target resolution. Neither request replays
installation, renews the original lease, rewrites a terminal receipt, or uses
inventory to infer success. A previously recorded Activating-or-later phase
cannot be replaced with Staging evidence.

Before dispatch/HTTP startup, the Controller validates the bounded journal and
every staging-resolution record, then reconstructs all unresolved slot fences.
It preserves the original interruption
phase and closed problem code across repeated restarts. Corruption, unknown
schema, identity mismatch and foreign unfinished Service ownership fail closed.
Startup neither queries nor writes the Machine, synchronizes credentials,
restores sessions, clears uncertainty or treats current inventory as proof.

The original migrations are PostgreSQL 0048 and SQLite 0022. Additive 0049/0023
introduce paired nullable receipt/checksum columns, retaining existing intent
bytes, phases and indexes; no applied migration is edited or table rebuilt.
Additive 0051/0025 adds the staging-resolution audit and replaces the open-slot
index so only an atomically resolved staging row stops owning the slot.
SQLite retains WAL `synchronous=FULL`; PostgreSQL commits
these transactions with `synchronous_commit=on`. All claim paths acquire their
write locks before reading. The store-copy allowlist includes installation
evidence. The journal is bounded at 4096 records, retains terminal identities
for deduplication, and rejects capacity exhaustion rather than deleting recovery
evidence automatically.

## Reloadable diagnostics

`GET /api/machines/{machine}/plugins/{plugin}/installation-operations` uses the
existing Operator lifecycle authorization. Its closed v2 projection includes
the latest 32 attempts, phases, exact release, safe problems, timestamps,
reader/admission state and reconciliation flag. Every row carries its original
`evidence_schema` and a nullable closed Machine **outcome only**, never the full
receipt/step. It excludes actor, envelope, plan, target, request ID, deadline,
credentials and raw errors. Legacy protocol-seven evidence is explicitly marked
without a durable Machine receipt. The client accepts the old v1 projection
during Web/Controller rollout and normalizes it to schema-one rows; it never
promotes an old ACK into Machine evidence.

Core Machine Provider management and the admin telemetry installer expose the
same Installation history component, outside Plugin-authored surfaces. Expansion,
reload and manual refresh only GET saved evidence. The client validates bounded
closed records and rejects unknown fields/states, duplicate IDs, malformed
digests, invalid dates, inconsistent receipt/phase combinations, bad content
types and oversized streamed bodies. Failed
reads are unavailable, not an empty history or permission to retry. Historical
completion is not a claim about the presently active installation.

## Acceptance and remaining scope

The shared real SQLite/PostgreSQL contract tests cover immutable identity,
cross-kind claim exclusion, illegal progress, complete-intent CAS and restart
uncertainty. Tests cover each interrupted phase, SQLite writer contention,
corrupt/future evidence, observer loss, panic, each prior-durable effect boundary
and injected phase-write failures. Existing original-connection/late-ACK and
Operator revocation tests still exercise the live executor. Browser-side tests
check history validation, no replay, exact request identities and both UI clients.

Reader-first publication is not writer activation. A pre-journal Controller may
ignore the additive table: it is **not** an accepted post-admission recovery
target. Verify actual immutable active/recovery/cold executables and their
startup behavior before enabling the writer; an empty production table is not
reader evidence. Do not erase operation rows to boot an older reader.

The repository-owned gate is:

```bash
nix develop -c just plugin-install-reader-conformance /absolute/matrix.json /absolute/new-receipt.json
```

Its closed matrix has `schema: 1` and a `controller` object containing `active`,
`rollback` and `cold` immutable Controller release paths. From clean committed
source, it starts the actual executables with disposable SQLite storage and
isolated loopback. All 168 checks must pass: 28 absent/schema-one/schema-two/
corrupt/foreign cases, three roles and two process opens. Exact stored receipts,
all three target states, rejected/pending/unknown outcomes and missing receipt
or target rejection are included. Duplicate POSTs only observe seeded identities
or return reader-only unavailability; they cannot dispatch. The private
create-only v2 receipt contains
artifact provenance and closed check results, not raw journal rows or logs.
PostgreSQL process startup, actual host role selection, production credentials,
actual Machine execution and activation remain separately unchecked.

Before writer admission, accept both actual Controller/Machine reader floors and
connected immutable execution/lost-response/restart gates. A recovery Controller
must pause legacy admission too: the first Machine attempt permanently fences
that path. Remaining P4 work includes post-activation exact worker verification,
independently authorized restoration of activation/projection uncertainty, and
bounded evidence archival that preserves unresolved references. This bridge
does not finish the refactor.
