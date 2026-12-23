---
description: Read before changing the product sync dataset, WebSocket sync, replicated client state, the IndexedDB outbox, draft-document CAS or client command idempotency.
---

# Client state synchronization

Clients keep an optimistic replica made of a confirmed base plus pending
mutations, persisted in IndexedDB. The Controller is the arbiter. Durable
server-side storage rules are in [Durable store](durable-store.md).
Uninterrupted UI requirements are in `docs/ui-continuity.md`.

### req-6d3c5a: Dataset identity binds Service and principal

The dataset ID is `dataset-` followed by the SHA-256 of
(`cowboy.product-sync.v1`, Service, `user_id`). It is stable across renames
and role changes. Two Services or two principals never alias. It is an
identity, never a credential or a grant.

- The descriptor (schema `…/product-sync-dataset/v1`, `database_version` 2,
  `outbox_contract` `atomic-delta-v1`) is served `no-store`. The client
  validates every field exactly.

| WebSocket upgrade with dataset | Result |
|---|---|
| Matching ID | Accepted; must offer subprotocol `cowboy-sync-v1` (else 426), which is echoed |
| Mismatching or empty ID | 409 |
| No ID from a browser | 426: update and reload. An old browser's data identity is never inferred from its current cookie |
| No ID from a non-browser | Accepted |

- Verified-by: `test:components/server-auth/src/server/sync_dataset.rs::dataset_identity_is_stable_but_service_and_principal_never_alias`
- Verified-by: `test:components/server-auth/src/server/sync_dataset.rs::socket_identity_is_not_optional_when_supplied_and_never_grants_a_role`
- Verified-by: `test:web/src/productSyncDatabase.test.ts::dataset codec rejects claims for another principal/schema and freezes exact data`
- Verified-by: `test:web/src/productSyncDatabase.test.ts::reconnect verifies the original Service and cannot follow a replaced dataset or ABA`

### req-6d3c5b: Replica converges through versioned patches

The arbiter assigns monotonic versions. `MutationId` is the dedupe key and is
reused on every retry.

- A duplicate mutation produces no new version. Its ID is re-confirmed.
- Every patch removes its `confirmed` IDs from pending, even a stale patch.
  The base advances only to a higher `toVersion`, except for a forced resync
  after a server clock reset.
- The view is always the base plus the pending mutations replayed. A
  throwing mutator never leaves a pending entry behind.
- With nothing pending and equal versions, a `valueHash` mismatch reports
  divergence.

- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::seeded lossy/reordered sync converges and each retired client reaches zero ownership`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::a throwing mutator cannot leave a ghost in the pending outbox`

### req-6d3c5c: A lagging socket is closed, not patched over

A WebSocket whose broadcast receiver lags (events dropped) is closed so the
client reconnects and receives a fresh bootstrap. It is never served newer
events over a hole.

- The server subscribes before taking the bootstrap snapshot. Clients dedupe
  by `(session_id, seq)`.
- A bootstrap contains only global state plus the focused session.
- A stalled write times out so the connection can reconcile.
- Automatic reconnects use one owned admission check or scheduled retry,
  including upgrade, bootstrap and liveness failures. Failed guards retire
  the socket without waiting for its late close callback. Foreground,
  network and delivery-recovery hints coalesce with pending retry work.
  A resume (foreground or `online`) may end the wait twice: at once, and when
  an HTTP response proves the network. Without a resume, HTTP evidence ends at
  most one wait per 15 s. Early attempts are spread over 250 ms, stay
  single-flight and do not reset the backoff.
  Exponential backoff uses jitter (first 1–1.25 s, capped at 15 s with
  a spread); admission alone does not reset retry pressure until the
  admitted socket has remained stable for 60 s. Explicit user retry or
  credential change may bypass the wait; capacity retry hints and
  authentication-required pauses retain their existing semantics.
- On reconnect the client resends pending mutations, except rows still
  waiting on their durability barrier.
- A connection notice means automatic reconnects are not working: it appears
  after 20 s without the Hub and three failed connections, then stays through
  every phase of that outage until recovery. States the server or account has
  settled (sign-in, stale authority, seat queue) do not wait for retries.

- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::fanout_delta_projection_enforces_seq_visibility_and_legacy_fallback`
- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::websocket_bootstrap_contains_only_global_state`
- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::focused_bootstrap_does_not_replay_another_session`
- Verified-by: `test:components/server-runtime/src/server/websocket_send_tests.rs::stalled_websocket_write_times_out_so_the_connection_can_reconcile`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::reconnect and reentrant observers cannot send an optimistic row before its durability barrier`
- Verified-by: `test:web/src/reconnectBackoff.test.ts::briefly admitted sockets retain exponential reconnect pressure and jitter`
- Verified-by: `test:web/src/syncStatus.test.ts::an outage earns a notice only after repeated failed reconnects, then stays until recovery`
- Verified-by: `test:web/src/storeConnection.isolated.ts::bootstrap watchdog retires a stalled socket into one automatic backoff`
- Verified-by: `test:web/src/storeConnection.isolated.ts::a failed foreground liveness probe and a stuck upgrade both back off`
- Verified-by: `test:web/src/storeConnection.isolated.ts::a phone that resumes into a dead socket reconnects at once despite grown backoff`
- Verified-by: `test:web/src/storeConnection.isolated.ts::an HTTP answer ends one backoff wait; a server that refuses sockets is not stormed`
- Verified-by: `test:web/src/earlyReconnect.test.ts::a stream of HTTP answers without sockets stays bounded`

### req-6d3c5d: Durable mutations commit before transport

A durable mutation is written to the IndexedDB outbox before it is sent. If
that write fails, the mutation is withdrawn and the source editor stays
authoritative.

- An offline send survives reload and resends the same `cmid`.
- A failed durable confirmation restores only IDs that were not concurrently
  acknowledged. A confirmed ID never reappears.
- A failed final persistence ends in `needs_reconcile` with a stable failure.
- A reconnecting socket does not refuse a steer. While it is down, or while the
  page does not know that the turn takes steering, the page first reads the live
  turn over HTTP. It steers only the chosen turn. If the read fails, the turn
  changed or steering is not available, the same send is saved to run next.
  Once a steer was posted, an unknown outcome stays held.
- A queued row steered after its turn ended keeps its place in the queue. The
  page says so as information, not as an error.

- Verified-by: `test:web/src/durableDelivery.integration.test.ts::durable mutation commits its outbox before transport delivery`
- Verified-by: `test:web/src/durableDelivery.integration.test.ts::offline durable send survives reload and resends the same cmid after reconnect`
- Verified-by: `test:web/src/durableDelivery.integration.test.ts::failed durable mutation keeps the source editor authoritative`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::durable-confirm failure does not resurrect a concurrently acknowledged mutation`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::failed final persistence remains needs_reconcile with a stable failure promise`
- Verified-by: `test:web/src/store/queueDelivery.test.ts::return to drafts preserves a legacy held steer with attachments without replaying it`
- Verified-by: `test:web/src/store/queueDelivery.test.ts::failed recovery draft persistence retains the original native delivery outbox`
- Verified-by: `test:web/src/store/queueDelivery.test.ts::a restored unknown steer is observed once and its terminal receipt stops repeated checks`
- Verified-by: `test:web/src/store/queueDelivery.test.ts::a steer whose turn ended runs once as the next turn`
- Verified-by: `test:web/src/store/currentTurnSend.test.ts::a steer pressed while the socket reconnects reaches the running turn once`
- Verified-by: `test:web/src/store/currentTurnSend.test.ts::an offline steer is saved and runs next after the reconnect`
- Verified-by: `test:web/src/store/currentTurnSend.test.ts::several offline steers keep their order`
- Verified-by: `test:web/src/store/currentTurnSend.test.ts::a steer lost after the socket dropped stays held and is never sent again`
- Verified-by: `test:web/src/pending/stagedRowDelivery.test.ts::a queued steer that came too late says that the message runs from the queue`
- Verified-by: `test:web/src/store/currentTurnSend.test.ts::a busy session whose steering support is not known yet asks the Controller`

### req-6d3c5e: Hydration is single-flight and lossless

- Concurrent `hydrate()` calls share one promise.
- A failed hydration can be retried and keeps confirmations and any live
  base.
- A cached base is adopted only if no live patch has applied. Persisted
  pending entries merge first, the live copy wins for shared IDs, and
  confirmed IDs are never resurrected.
- Closing an unchanged, unhydrated client never overwrites the durable
  outbox.

- Verified-by: `test:components/state-sync/hydration.test.ts::a failed hydration retries the read without forgetting confirmations or a live base`
- Verified-by: `test:components/state-sync/hydration.test.ts::a synchronous load failure still returns a shared rejected promise and can retry`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::closing an unchanged unhydrated client never overwrites a durable outbox`
- Verified-by: `test:web/src/stateSyncLifecycle.test.ts::sync hydration is single-flight and a late cache cannot publish after close`
- Verified-by: `test:web/src/durableDelivery.integration.test.ts::late hydration preserves live authority and restores only unconfirmed outbox rows`

### req-6d3c5f: The outbox merges deltas, never blind saves

Writers sharing one outbox record (tabs, reloads) merge inside one IndexedDB
read-write transaction.

- A peer's unseen additions are kept. Only IDs this client observed are
  removed. A peer confirmation cannot be resurrected.
- The same ID with a different client, name or arguments is
  `outbox_conflict`. That record is then fenced and nothing is sent.
- A newer cached base version is kept unless this client observed an
  explicit version reset.
- The decoder rejects the record (`snapshot_invalid`) if it has more than
  4096 pending entries, duplicate IDs, or non-JSON or oversized arguments.
- A save during unresolved load handoff, exhausted failed-read recovery
  or invalid merge fences the affected record; other records keep working.
  Baseline advances only after incorporated exact load or terminal commit.
  Peer order and canonical JSON identity are retained.

- Verified-by: `test:web/src/idbOutbox.test.ts::outbox delta retains unseen peer additions and removes only observed ids`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox peer confirmations cannot be resurrected by stale saves or disposal`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox identity rejects same-id changed client, name or arguments`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox decoder rejects corrupt envelopes, duplicate ids and non-JSON identities`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox base preserves newer cache and an observed forced version reset`
- Verified-by: `test:web/src/idbOutbox.test.ts::outbox loading rejects blind save; corrupt or unavailable reads fence future writes`
- Verified-by: `test:web/src/idbOutbox.test.ts::product uses mutation-delta persistence for all replicated state, with no blind saves`

### req-6d3c5g: IndexedDB failures degrade, never destroy

The product opens dataset schema version 2, with one connection per
transaction. The generic owner has its own captured schema/lifetime;
borrowed persistence cannot close the dataset.

- An upgrade only creates the missing store. A schema mismatch closes
  without deleting a database or store.
- `unavailable`, `open_blocked` and `open_timeout` never start a second
  native open.
- Value reads fall back to `null` and value writes are best-effort unless
  strict. Outbox writes are always strict and never replayed.
- Only the outbox's initial failed read retries, once after the native
  request/transaction has settled. A pre-transaction InvalidStateError
  permits one fresh-open retry; never replay a submitted transaction.
- Strict key listing fails closed rather than reporting a partial or empty
  list.
- Error diagnostics carry only an allow-listed native error name, never
  data.

- Verified-by: `test:web/src/idbPersistence.test.ts::IDB schema mismatch closes without a destructive database/version migration`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB fresh upgrade creates only the configured store`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB unavailable storage preserves best-effort reads and strict writes`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB strict key inspection is bounded and never reports failure as empty`
- Verified-by: `test:web/src/idbPersistence.test.ts::IDB request error retains lease until abort and never replays a submitted transaction`
- Verified-by: `test:web/src/idbPersistence.test.ts::outbox bounds failed-read recovery and keeps writes fenced with private diagnostics`

### req-6d3c5h: Local stores and owned scopes

`@cowboy/state-store` persists only through an explicit typed codec. A quota
or serializer failure still commits coherent in-memory state. A read or
decode failure falls back to the initial value without rewriting storage.

An owned scope moves from `active` to `draining` to `disposed` or
`needs_reconcile`.

- Construction is resource-free. The owner registers cleanup before
  acquisition, providers before consumers; guard fences callbacks, run
  admits tasks. Instances have separate authority and resource counts.
- Dispose seals synchronously, requests cooperative abort, returns one
  stable promise, drains admitted tasks, then releases resources in
  reverse registration order. Early release is idempotent.
- A failed finalizer stays visible as needs_reconcile without blocking
  other finalizers; pending work stays draining, not success. This is
  process-local lifetime ordering, never a distributed undo or proof of
  arbitrary external effect completion.

- Verified-by: `test:components/state-store/store.test.ts::quota and serializer failures still commit and notify coherent in-memory state`
- Verified-by: `test:components/state-store/store.test.ts::getItem/decode failures fall back without throwing or rewriting stored data`
- Verified-by: `test:components/state-store/store.test.ts::persistence requires an explicit typed codec`
- Verified-by: `test:components/state-store/owned-scope.test.ts::owned scope seals synchronously and releases consumer before provider`
- Verified-by: `test:components/state-store/owned-scope.test.ts::owned scope drains admitted tasks before releasing their dependencies`
- Verified-by: `test:components/state-store/owned-scope.test.ts::early release is idempotent and failures stay visible without preventing other cleanup`
- Verified-by: `test:components/state-store/owned-scope.test.ts::two instances have separate resources, task counts and callback generations`

### req-6d3c5j: Draft documents use per-clock CAS and receipts

Draft documents have three clocks: `revision`, `body_revision` and
`metadata_revision`. A body write checks `body_revision`, a move or rename
checks `metadata_revision`, and a create expects 0.

| Outcome | Route status |
|---|---|
| Stale clock, existing create, or edit of a deleted document | 409 with `current` |
| Invalid IDs or revision; an operation ID reused with different content | 422 |
| Operation or document purged | 410 |
| Store error | 500: retry with the same operation |

- `(owner, operation_id)` is a durable receipt, committed in the same
  transaction as the document. Replaying the same request returns the
  current document.
- Routes require reorder permission and an `x-cowboy-dataset` header that
  matches the dataset. Every row is owner-scoped.

- Verified-by: `test:components/store/src/store/draft_documents/tests.rs::sqlite_documents_preserve_conflicts_replay_and_ownership`
- Verified-by: `check:test-postgres`
- Verified-by: `test:components/store/src/store/draft_documents/tests.rs::draft_trash_purged_op_replay_restore_receipt_and_rollback_collision`
- Verified-by: `test:components/store/src/store/draft_documents/tests.rs::r3_tombstone_survives_absent_doc_and_offline_write_conflicts_after_rollback`
- Verified-by: `test:web/src/productSyncDatabase.test.ts::discardDocumentIf keeps an outbox with concurrent pending edits and retires when clean`

### req-6d3c5k: Client commands are idempotent by cmid

- A replayed Send now `cmid` returns the original reply and sends nothing.
  A command outside the receipt window, an oversized `cmid` or a full
  ledger is refused.
- A replayed submit whose echo is in the stored transcript is confirmed and
  never runs again, also after a restart or once the in-memory evidence is
  trimmed. A dispatch without an echo is not confirmed.
- An edit or removal of a row that no longer exists is `Stale`. A
  steer-reserved row is `Rejected`, so the client keeps the edit.
- A trashed session accepts only non-waking commands.

- Verified-by: `test:components/server-runtime/src/server/client_commands.rs::only_a_send_now_outside_the_receipt_window_is_refused`
- Verified-by: `test:components/server-runtime/src/server/c_auth_tests.rs::record_dispatch_provenance_defends_against_cmid_collision_across_restarts`
- Verified-by: `test:components/server-runtime/src/server/replayed_submit_tests.rs::a_replayed_submit_is_settled_by_its_stored_echo`
- Verified-by: `test:components/server-runtime/src/server/trashed_session_command_tests.rs::trashed_session_accepts_only_non_waking_commands`
- Verified-by: `test:components/server/tests/session_context.rs::session_context_cas_is_durable_and_first_send_replays_only_its_receipt`

### req-6d3c5m: WebSocket authority is rechecked and projected

- Upgrade order: capacity, dataset check, subprotocol, then origin and
  principal.
- A cookie session is revalidated before bootstrap and on every inbound
  frame. An invalid session or changed user closes the socket with 4001.
- A lost capacity lease closes it with 4429 `active_client_capacity`.
- Inbound sync mutations check permission per state. Order and folders need
  reorder permission; titles and session state need mutate permission on the
  owner.
- Drafts, preferences and automation-seen patches reach only their owner and
  are not even announced to others. Workspace order is narrowed to the
  principal.

- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::draft_announcements_reach_only_their_owner`
- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::owner_fanout_projects_its_own_workspace_order`
- Verified-by: `test:components/server-runtime/src/server/bootstrap_tests.rs::preferences_routes_and_announcements_are_account_scoped`
- Verified-by: `test:components/server-runtime/src/server/auth_capacity_boundary_tests.rs::websocket_client_labels_are_namespaced_by_authenticated_user`
