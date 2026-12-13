---
description: Read before changing outbox observation, local connection lease, store owner disposal or sign-out ordering.
---

# Client resource and persistence lifetimes

### req-2gefm1: Outbox observation and commit are one owner-specific delta boundary

The owner lends one outbox handle per record; duplicate borrowing or
mixing a value-cache facade with outbox mode fails. Concurrent independent
owners may merge the same stored record through the atomic delta contract.
A private baseline advances only after the exact issued load result is
incorporated via synchronous `acceptLoadedSnapshot`, before observer
notification/corrective save, or after a successful transaction complete.
Copied/fabricated/repeated handoff (even empty load) is refused; unresolved
handoff cannot make a new durable mutation send.

Clone admitted bytes, serialize each handle's saves, enqueue get and put
in the same readwrite transaction without an intervening await. Abort
does not advance baseline; failed read/conflict fences only that record.
Preserve peers' unseen additions and order; same ID must compare exact
client/name/canonical JSON (key order irrelevant), not a lossy hash.
This is not a permanent dedup/tombstone ledger: do not recycle old IDs
as new obligations or promise protection against older blind writers.

Source: `components/state-sync-idb/`, `components/state-sync/`.

- Verified-by: `test:web/src/idbOutbox.test.ts::outbox load is one-shot with a private baseline; duplicate/mixed borrowing fails`
- Verified-by: `test:web/src/idbOutbox.test.ts::replicated hydration hands off observed data before reentrant persistence`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox get/put share a terminal lease; abort does not advance the delta baseline`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox serializes same-handle saves, clones admitted bytes and preserves v1 shape`

### req-rp93va: IndexedDB connection lease is held through native terminal evidence

Explicit `createIdbPersistenceOwner` owns captured store/schema, connection
generations and their leases; construction is resource-free, borrowed
persistence cannot dispose. Distinct owners do not share ambient mutable
registry (generic owner lifetime, configured transaction lifetime, or
configured idle-close lifetime; the product chooses idle lifetime, retiring
connections after 20s idle and immediately on `versionchange`, `pagehide`,
or explicit release). Reads/writes await terminal complete
or abort, not request success. Request/clone error retains lease while
aborting. Versionchange retires synchronously; late old events cannot evict
replacement. One pre-transaction InvalidStateError can retry via fresh open;
never replay a submitted transaction.

Logical open deadline default 10s, 1–60,000ms; blocked opens fail promptly.
An abandoned native open stays owned, bounds further acquisition, closes a
late success or aborts a late upgrade without schema mutation. Dispose
synchronously seals admission, drains admitted opens/tasks then closes;
unresolved work is draining, failed close needs_reconcile. No fabricated
cancellation, timeout-as-success, destructive schema repair or global lock.
Diagnostics expose only closed error codes and resource counts, not keys,
values or native exception text.

Source: `components/state-sync-idb/idb.ts`.

- Verified-by: `test:web/src/idbPersistence.test.ts::IDB versionchange closes synchronously but drains the old transaction alongside a new generation`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB only retries InvalidStateError before transaction creation, and only once`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB abandoned open aborts a late upgrade without creating schema; later retry is fresh`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB disposal drains a write admitted before open completes`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB cleanup failure remains visible without retrying close or exposing private diagnostics`
- Verified-by: `check:idb-conformance-check`

### req-4hwrbe: Replicated and mirrored owners drain, not compensate

Replicated clients keep coherent local recovery state and distinct
`pending()` and `pendingForSend()`. After sealing, refuse new mutations,
subscriptions/hydration/connections; observer reentrancy cannot bypass a
durability barrier or send after close. Drain admitted durable confirmations
and final persistence in order; ambiguous/pending obligations retain their
original ID for the new owner. Independent duplicate subscriptions and
observer exceptions cannot suppress durable delivery.

Mirrored `connect` is idempotent for the current observation; disconnect
retires old callbacks/loads without closing the writable store. Pre-register
unsubscribe cleanup even if subscribe calls back synchronously. Serialize
local and remote saves independently; late hydration cannot undo a newer
edit/observation. Dispose cancels unsubmitted remote timers, drains admitted
writes and persists local value, not a new remote write or compensation.
Explicit flush is the remote write barrier. Await the stable dispose
promise before replacing same-key writer; zero owned resources/tasks is
success, final write failure remains needs_reconcile.

Source: `components/state-sync/`, `components/state-store/`.

- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::sync close drains admitted persistence but never sends after the owner is gone`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::replicated subscriptions are independent and observer failure cannot suppress committed delivery`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::mirror connect is idempotent and disconnect fences late loads and retired callbacks`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::mirror releases an unsubscribe returned after synchronous disconnect during subscribe`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::mirror dispose cancels only unsubmitted remote timers and flushes its local value`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::mirror writes serialize and disposal drains already-submitted remote effects`

### req-z9prpc: Permanent product sign-out seals before releasing persistence

The product owns one dataset-scoped database. On permanent sign-out fence
the socket and new clients first, synchronously seal all existing
writers (including late queue enumeration), share the reentrant
shutdown barrier, settle every admitted writer even after failure, then
dispose the owner. Auth navigation awaits the typed local sign-out
cleanup barrier at most one second; report pending/failure distinctly
from success. Server logout is not blocked by a stuck browser I/O.
No session, native worker or worktree is stopped or deleted by local
cleanup. Reconnect, view unsubscription, temporary reauth and pagehide
flushes do not dispose the shared owner. Abrupt navigation can interrupt
local cleanup; existing pre-send durability is still required.

Dataset identity version 2 (req-6d3c5a) governs current product records.
Legacy v1 unowned bytes remain read-only recovery/export input, not
implicitly imported/deleted. Generic v1 schema readability is not a
cross-tab lifetime/authentication proof; no physical power-loss claim.

Source: `web/src/productSyncDatabase.ts`, `web/src/syncShutdown.ts`.

- Verified-by: `test:web/src/syncShutdown.test.ts::sync shutdown seals every writer synchronously, then drains before releasing database`
- Verified-by: `test:web/src/syncShutdown.test.ts::sync shutdown aggregates failures, still seals other writers, and shares reentrant barrier`
- Verified-by: `test:web/src/syncShutdown.test.ts::real sync client drains its IDB outbox before database closure; a new owner resumes the same obligation`
- Verified-by: `test:web/src/syncShutdown.test.ts::product uses one explicit database owner only at permanent sign-out`
- Verified-by: `test:web/src/productSyncDatabase.test.ts::legacy recovery is bounded read-only export, never importing into an owned dataset`
