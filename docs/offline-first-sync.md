# Offline-first synchronization

Status: design 2026-09-18; the boot path became network-independent on
2026-09-19 (see [Boot on a weak connection](#boot-on-a-weak-connection-service-worker-cowboy-v1738))
and now opens on the user's real last screen (see
[Boot presentation](#boot-presentation-service-worker-cowboy-v1740));
Phase 1 implemented on Web the same day; the
Phase 2 submission ledger, addressed results and idempotent sync, plus the
Phase 3 prefetch and sessions-list affordances, landed 2026-09-19 (see
[Implementation status](#implementation-status)). This is
the app-level contract for how Matrix Web opens, reads, composes, sends and
reconciles when the controller is slow, unreachable, restarting or when the
device is offline.
It is UX-first: implementation cost decides phase order, not whether a
behaviour is in scope.

Related contracts that stay authoritative: the Hub as sole arbiter and `seq`
owner ([core hub](architecture/02-core-hub.md)), the optimistic state-sync
engine and its durable outbox ([frontend](architecture/09-frontend.md),
[atomic outboxes](atomic-idb-outboxes.md), [product datasets](product-sync-datasets.md)),
the network action feedback grammar ([frontend](architecture/09-frontend.md#network-action-feedback)),
the Mobile compositor rules ([mobile spatial presentation](mobile-spatial-presentation.md))
and the Desktop status line ([desktop redesign](desktop-efficiency-redesign.md)).

## Why

Every open of the installed PWA today pays a full loading chain before the
composer exists, even when the device has already seen all of this data:

| Gate | Waits on | Offline result |
|---|---|---|
| `ProductAuthGate` | `GET /api/auth/status` (`no-store`, bypasses the SW) | retry page forever; the app never mounts |
| `MachineSetupGate` | `machinesLoaded`, set only by the WebSocket `machines` message | spinner forever |
| `App` active session | `sessions` WebSocket message; `sessionsLoaded` latches; 7 s stall auto-reload (`web/src/App.tsx`, `cowboy:stall-reloaded`) | `LoadingState`, then a reload that loads the same thing |
| Transcript | `GET /api/sessions/{id}/bootstrap` (`no-store`) | skeleton; composer is a sibling and already usable |

Once mounted the app is already tolerant: typing never reads `connected`,
an offline Send goes through the same durable IndexedDB outbox as an online
Send and is resent on reconnect with the same `cmid`. The gap is not the send
path. The gap is that nothing server-derived is persisted: the sessions list,
the machine registry, the last 200 events of any session, per-session config
options, and the delivery status of a failed row all live in memory only. The
device therefore cannot open without the server, cannot show what it already
knew, and cannot tell the user honestly what state it is in.

## Goals

1. Opening the app paints the last known state at once. A full-screen loading
   surface appears only when the device holds no data for this dataset at all.
2. The composer is mounted and typeable as soon as an active session can be
   resolved locally. Sending never blocks on connectivity.
3. Loading is fine-grained and prioritized: the active session first, then
   sessions the user is likely to switch to, then everything else on demand.
   Each region carries its own freshness instead of one global spinner.
4. Reconnection converges without duplicates, silent drops or unexplained
   error toasts. Every conflict class has a defined outcome and a defined
   presentation.
5. Connectivity and sync are one visible, calm status. Banners are reserved
   for states that need a decision from the user.

## Non-goals

- Client-side conflict resolution. The Hub remains the arbiter; the client
  mirrors, replays and presents outcomes.
- Collaborative text merging in the composer. Drafts are device-local.
- Creating a Machine-placed session offline. Session creation needs a
  worktree fetch on a Machine and stays online-only in this design (see
  [Open decisions](#open-decisions)).
- Cross-tab shared presentation state. The atomic outbox already keeps two
  tabs of one device from losing each other's mutations; row chrome remains
  per tab.
- Replacing the service worker strategy for immutable history pages. It stays
  as is and is extended, not rewritten.

## Current facts the design builds on

This section records the baseline the design started from;
[Implementation status](#implementation-status) lists what has changed since.

Client (`web/src`):

- The WebSocket handshake is lazy: `client_capacity`, `sessions`, `settings`,
  `sync_patch` with `resync: true` for `title`, `order`, `folders` and every
  `mobile-review:<sid>`, then `machines`, then `bootstrap_complete`. No
  transcript, queue or config options ride the socket bootstrap.
- The focused session is hydrated over HTTP by `hydrateSession()`:
  `snapshot` (tail of at most `SNAPSHOT_TAIL = 200` events and
  `SNAPSHOT_MAX_BYTES = 128 KiB`), `config_options`, and a `queue:<sid>`
  resync. It accepts no forward cursor; overlap is deduplicated by `seq`, and
  a non-overlapping tail is backfilled through `/api/history` for at most
  `SNAPSHOT_GAP_FILL_PAGES = 32` pages.
- Persisted today, dataset-fenced in IndexedDB `shared-utils-sync`/`clients`:
  `service:title`, `service:order`, `service:folders`,
  `session:<sid>:queue` (queue, drafts, in-flight optimistic rows) and
  `session:<sid>:mobile-review`. Their `base` is documented as an offline
  paint cache; their `pending` is the outbox.
- Persisted in `localStorage`: the active session id
  (`cowboy:active-session`), composer drafts per session
  (`cowboy:composer-draft:<sid>`, images inline, quota fallback strips
  images silently), pending edits of queue rows, preferences.
- Not persisted: `sessions`, `machines`, `timelines`, `hydrated`,
  `pagination`, `configOptions`, and `qStatus` (so a row the user left as
  `failed` reverts to `pending` after a reload and is resent automatically,
  the opposite of the in-tab rule).
- Connection state is spread across `State.connected`, the app-shell
  banner store (`down` / `reconnected` / `update`), `activeCapacity` and
  non-reactive module flags. Intermediate states are not representable.
- The transcript keeps an MRU of `TRANSCRIPT_SESSION_CACHE_LIMIT = 6`
  sessions; live events for sessions outside it are dropped.

Server (`src`):

- `Submit` is deduplicated by `cmid`: first against the Hub's bounded state,
  then against the stored dispatches and the transcript echo, which persists
  its `cmid`. A replay of a delivered prompt is confirmed, not run again.
- `Sync` mutation ids are deduplicated by an in-memory `SyncArbiter.seen`
  set that resets on controller restart and is never pruned. A duplicate is
  acknowledged with `Ok(())` and no patch.
- `sync_patch.version` and `machines.revision` reset on restart, which is why
  every reconnect is a forced full resync.
- Errors are broadcast to every client and carry no `cmid`, mutation id or
  code. Most plain commands silently no-op on an unknown session id.
- `reset_session` (Clear conversation) is not idempotent.
- A duplicate `permission` response still appends a new `permission_resolved`
  envelope.
- Browser clients hold fenced active-client leases; `client_capacity` can
  park a reconnecting client as `waiting` or evict it as `lost`.

## Principles

1. **Local data is a replica, never authority.** Everything painted from the
   device is labelled by freshness and replaced by the arbiter's value on
   contact. The existing `base` versus `pending` split extends to the new
   replica: replica values are paint caches, outbox entries are obligations.
2. **Typing and reading are never blocked by network state.** Only actions
   whose effect cannot be made idempotent or bound to a target are refused
   offline, and they say so in place.
3. **Honest, quiet status.** The app shows one status, only when it is not
   `live`, only once automatic reconnects keep failing, and escalates to a banner only when
   the user must decide something.
4. **Server-attributed outcomes.** Every replayed obligation ends in a
   confirmation, an addressed rejection, or a visible held state. Silent
   drops are a server bug to fix, not a client state to paper over.
5. **Compositor discipline on Mobile.** Every new chrome element on the
   swipe path is paint-only. No transform, no shadow, no `setState` on
   finger-down.

## Architecture

### 1. Local replica

A new client module owns server-derived value caches under the existing
product dataset owner. The database, store, schema version and outbox
contract are unchanged; the closed scope list in
`web/src/productSyncDatabase.ts` grows by these value-cache keys, all
prefixed `cowboy:dataset:<dataset-id>:`:

| Key | Value | Written | Read |
|---|---|---|---|
| `service:sessions` | `{ receivedAt, sessions: SessionMeta[] }` raw list before overlays | every `sessions` message, debounced 250 ms, flushed on `pagehide` | boot, before the socket answers |
| `service:machines` | `{ receivedAt, revision, machines }` | every `machines` message | boot; latches `machinesLoaded` |
| `service:boot` | `{ lastLiveAt, lastServerVersion, principalUserId }` | on `bootstrap_complete`, on socket close | boot decision and "last synced" copy |
| `service:workspaces` | last `GET /api/workspaces` answer | when the picker fetches it | New Session picker while offline (read-only listing) |
| `session:<sid>:tail` | `{ receivedAt, epoch, firstSeq, lastSeq, reachedStart, events, configOptions }` bounded to the server tail limits | on `snapshot`; during live events at most every 2 s per session and immediately on `turn_end`, `permission_request`, `lifecycle`; flushed on `pagehide` | when the session becomes active or is scheduled for prefetch |
| `session:<sid>:delivery` | `{ [cmid]: { status: "held", attempts, lastAttemptAt, lastError? } }` | when a row times out, is retried, or is retired | boot, before resend |

Rules:

- The replica uses the `persistence<S>` value-cache facade, never `outbox`.
  Writes are last-writer-wins by `lastSeq` (tails) or `receivedAt`
  (lists). A tab holding an older tail must not overwrite a newer one.
- Tails are kept for the active session plus the transcript MRU. Eviction
  follows `transcriptSessionCache`; a deleted session's keys are removed when
  the `sessions` broadcast no longer lists it.
- The replica is cleared on explicit sign-out and on a dataset change, by the
  same shutdown barrier that seals the outboxes. It is never migrated across
  datasets.
- A tail stores at most what the server tail would return. Older history
  continues to come from the immutable `/api/history` pages the service
  worker already caches.

### 2026-10-05: independent documents in the shared workspace

The production root now mounts the workspace without MachineSetupGate. Draft
needs no Machine; only Create's Session variant checks placement readiness.
The auth, dataset and local replica ownership boundaries remain unchanged.
Draft bodies still flush to their owned local replicas before entry switching;
the new workspace-order service replica participates in layout hydration.
Historical setup-gate observations below describe the pre-integration path.

### 2. Boot without gates

Boot order becomes: paint from replica, then converge. The four gates are
rewritten as freshness sources, not blockers.

| Gate today | New behaviour |
|---|---|
| `ProductAuthGate` | The auth layer keeps its own small cache of the last successful status (`me`, `user_id`, deadlines, `capturedAt`) in `localStorage`. A network failure with a cached principal whose earliest deadline has not passed mounts the apps in `offline (cached identity)` and keeps probing with the existing backoff. `401`, `403`, `200` with a different `me`, or a passed deadline keep today's behaviour. `src/auth/*` still never imports the store. |
| `MachineSetupGate` | `machinesLoaded` latches from `service:machines`. With no machines cached and no sessions cached the gate keeps its splash; if the device is offline in that state it shows the honest empty screen described below. |
| Active session | `resolveActiveSession` runs against replica sessions plus `cowboy:active-session`. The stall auto-reload is removed whenever a replica exists; it stays only for the nothing-cached case. |
| Transcript | Renders the tail from `session:<sid>:tail` immediately with a cached caption. The skeleton appears only when no tail is cached. The bootstrap fetch then merges by `seq` and fills any join gap. |
| Composer | Mounts as soon as the active session resolves. No change to enablement rules. |

The one unavoidable blocking screen is "nothing cached for this dataset":
first sign-in on this device, or after sign-out. Its offline copy is
"Matrix is offline and this device has nothing cached yet" with Retry; it
never spins silently.

Boot timelines after this change:

- Warm, online: module load, replica paint (sessions, active tail, queue,
  drafts, machines), socket opens in parallel, `bootstrap_complete` flips the
  status to `live`, the active bootstrap merges the tail. No spinner at any
  point; the only visible motion is the cached caption fading.
- Warm, offline: identical paint. Status pill says `Offline`. Typing, sending
  to the queue, switching between cached sessions, reading cached history
  pages all work. Non-cached sessions show a read-only empty state with the
  composer still usable.
- Cold, online: unchanged from today except that the second open is warm.
- Cold, offline: the honest empty screen.

### 3. Hydration scheduler

One scheduler owns every non-bootstrap fetch so priorities are explicit and
a session switch can preempt background work.

| Priority | Work | Trigger | Concurrency |
|---|---|---|---|
| P0 | socket handshake and its bootstrap | `connect()` | 1 |
| P1 | active session bootstrap with forward cursor, join-gap fill | session open, `bootstrap_complete`, foreground | 1, abortable on switch |
| P2 | tails for sessions with `status: busy` and the transcript MRU | after P1 settles; on `sessions` changes | 2 |
| P3 | Desktop hover or Mobile long-press prefetch of a sidebar row | pointer intent, 150 ms | 1 |
| P4 | older history pages | scroll (existing) | 1 per session (existing) |

Rules: the same session is never fetched twice concurrently; P2 and P3 are
cancelled when P1 starts; background fetches pause while the device is
offline and while the tab is hidden; nothing in the scheduler gates a send.
The existing send-latency fixture remains the guard that replica hydration
adds no time to the send path.

Freshness is tracked per session as
`{ source: "replica" | "live", lastSeq, syncedAt, gap?: { afterSeq, beforeSeq } }`
and drives the transcript caption and the gap divider.

### 4. One sync status

A new `syncStatus` store derives one value from the socket, capacity,
`navigator.onLine`, heartbeat age, the auth pause, the dataset fence and the
outboxes:

```ts
type SyncPhase =
  | "live"            // bootstrap complete, heartbeat fresh
  | "connecting"      // socket opening or backoff wait; retryAt
  | "waiting"         // client_capacity waiting/channel_limit; position
  | "degraded"        // socket open, heartbeat older than 30 s or repeated fetch failures
  | "offline"         // navigator offline: this device has no network
  | "unreachable"     // network up, but attempts >= 2 without reaching the server
  | "auth_required"   // 4001 or 401; local data preserved
  | "fenced";         // dataset changed; reload required

interface SyncStatus {
  phase: SyncPhase;
  since: number;                 // when this phase began
  retryAt?: number;
  position?: number;             // capacity queue
  lastLiveAt?: number;           // from service:boot on cold start
  outbox: { pending: number; held: number; sessions: string[] };
  updateReady: boolean;          // orthogonal
}
```

`State.connected`, the banner store and `activeCapacity` remain as inputs;
all presentation reads `useSyncStatus()`. `reconnectNow()` is the single
retry action.

### 5. Outbox classes and delivery metadata

Every mutation the UI can issue is assigned one of four classes. The class
decides what the button does offline and what replay does on reconnect.

| Class | Semantics | Members |
|---|---|---|
| A. Queue and replay | idempotent by id or by absolute value; safe after any reconnect | `submit`, `add_draft`, `schedule_draft`, `edit_draft`, `remove_draft`, `activate_draft`, `move_draft`, queue edit/remove/reorder, `title`, `order`, `folders`, `mobile-review`, `set_config_option`, `set_paused`, `reorder_sessions`, `delete_session` (soft delete, undoable) |
| B. Queue, bound to a target | replayed only if the target still exists in the same state; otherwise retired with an addressed outcome | `cancel` (bound to the running turn), `permission` (bound to `request_id`), `edit_queued` and `remove_queued` (bound to the row), `retry_turn` |
| C. Live only | effect is not idempotent or needs a Machine round trip now | `reset_session` (Clear), Compact, `POST /api/sessions/{id}/reload`, Provider auth and uninstall, `new_session`, usage refresh |
| D. Local only | never leaves the device | composer drafts, pending edits, viewport, folder collapse, preferences |

Class C controls stay enabled. Pressing one offline resolves through the
existing `NetworkActionFeedback` failure path in place with "Needs a
connection"; no modal, no disabled-without-explanation.

Every outbox-backed write runs the same local durability barrier: the client
adopts that record's exact delta baseline (`hydrate()`) before writing, and the
mutation reaches the transport only after the IndexedDB transaction commits.
The service states (`title`, `order`, `folders`, `mobile-review`) run it too —
their surfaces are interactive while the boot read is still in flight, so a
rename authored then is not evidence that the record is loaded. A failed
barrier rolls the optimistic value back, reports `sync_durable_write_failed`
with the record's storage code, and names that code in the notification. A boot
read that never adopts its baseline leaves the record write-fenced for the
page's lifetime, so it reports `sync_outbox_hydrate_failed` at that moment
rather than staying silent until the first user write fails.

Delivery metadata per queued row is persisted in `session:<sid>:delivery`
so a row's user-facing state survives reload:

| State | Meaning | Persisted | Replayed on reconnect |
|---|---|---|---|
| `saving` | durability barrier running | no | n/a |
| `queued` | committed locally, socket not live | via outbox | yes |
| `sending` | frame left the tab, awaiting confirmation | via outbox | yes |
| `held` | timed out, user chose not to retry yet | yes | no, until Retry |
| `rejected` | addressed server outcome; needs a decision | yes | no |

Automatic retry: a `sending` row is probed after 10 s (a snapshot refresh,
and a socket recovery when the link has been quiet) and owned by the 60 s
acknowledgement timeout; a `pending` row on a live socket gets one silent
resend at its 20 s stall deadline. When either ends without a Hub refusal,
the row is `held` (a transcript prompt is parked in drafts, below). Rows that
time out because the phase is not `live` simply return to `queued`; a timeout
is not evidence of failure when the socket is down.

Native current-turn operations are the HTTP exception: after durable admission
one serialized receipt owner per operation replaces the ordinary WebSocket
probe and acknowledgement watchdog, including time behind a preceding steer.
Only the original gesture can POST the captured target. Reconnect and Check
receipt observe the stable identity, and a terminal receipt is not polled again.

**Watchdog totality.** Every unconfirmed phase has exactly one owner that ends
it, and the shipped phases (`committing`, `pending`, `sending`, `failed`) name
theirs in `deliveryStallMs`. `sending` is owned by the acknowledgement timeout;
`pending` on a live socket and `committing` are owned by the stall deadlines
reconciled in `commitQueue`; `pending` with the socket down is deliberately
unbounded, per the paragraph above. A row that cannot reach a terminal phase is
a bug, not a quiet wait: it shows a spinner no user can act on. Adding a phase
means adding its owner.

## User experience

### Notice gate

Reconnecting is automatic, so a notice means the retries are not working. One
gate (`syncNoticeDelay` in `web/src/syncStatus.ts`) serves the Mobile pill, the
sessions drawer caption and the Desktop connection notice:

| Phase | Shown after |
| --- | --- |
| `connecting`, `unreachable` | 20 s since the Hub was live **and** 3 failed connections (the lost one plus two retries) |
| `degraded` | 20 s in the phase (about 50 s of silence) |
| `offline` (device has no network) | 5 s |
| `waiting`, `auth_required`, `fenced` | 1.5 s; the server or account has settled these |

The clock covers the whole outage, not one phase, and a shown notice stays
until recovery. The failure count keeps a page resumed after a long sleep from
presenting an outage before it has retried.

The open session's "Waiting for Machine … to reconnect" notice follows the same
rule: 30 s while the Machine is still redialling, at once when the Controller's
60 s reconnect grace has already expired. Between the 2026-12-17 reconnect fixes
and 2026-12-21, every Controller restart and ordinary drop of Studio, Workshop and
Attic recovered within 20 s; the one longer gap was a real network outage
(141 s). In-place state (the outgoing row, Settings, the Desktop status
line) stays immediate.

### Mobile

**Status pill.** The one connection indicator on the Agent surface: a
tinted pill centred under the system clearance in the same language as the
transcript's activity pills, paint-only, no transform, no shadow, present
only when an outage has earned a notice (§Notice gate) so a foreground blip
or a Controller restart never flashes. The transcript tail paints nothing about transport (the
former "Reconnecting…" tail row is gone) and the Composer never reads it.
Tapping the pill opens an `ObsidianSheet` with the phase, last synced time,
queued count, the sessions that hold unsent rows with an Open action, and
the actions Retry now, Reload, and Update when ready. The full-width banner
is retained for decisions only: sign-in required, dataset changed, update
ready. `MobileConnectionBanner` narrates the update it is about to apply;
it carries no action.

**Transcript.** A cached tail shows a one-line caption above the newest row:
"Cached · updated 3 min ago". It fades when the session becomes `live`. A
join gap that the fill could not close renders an inline divider at the gap
position: "Some messages not loaded · Load"; it never leaves a blank hole.

**Rows.** Existing chrome stays: `saving`, `sending`, `syncing`, `failed`.
Queued rows add the authored time ("Written 14:02 · sends when online").
`held` rows offer Retry, Edit (returns the text and attachments to the
composer) and Discard. `rejected` rows show the server reason and the
actions that fit it (see the conflict catalog).

**Outgoing.** A prompt the Hub has accepted but not yet handed to the agent
stays visible in the conversation. When the Hub will send the head of the
queue by itself (the agent is running or starting, or dispatch is deferred on
resource admission or a reconnecting Machine) and the queue is neither paused
nor held for an edit and no new agent is staged, the transcript owns only the
eligible, confirmed head row (Owner-written, with a client id, not wrap-up or
scheduled) as an outgoing user bubble. The Queue panel is the exact
complement on Mobile and Desktop: follow-ups stay in the list, with counts
and controls matching its rows. A pause, edit hold, or staged agent switch
hands the head back to the Queue panel without a second copy. The bubble
names what delivery waits for, most specific first:
the session's Machine reconnecting or updating (the browser's own `Live` says
nothing about the Controller↔Machine link), the Hub's resource admission, the
agent starting, then "Sending…". While the row is still queued, Cancel moves
it to drafts with its text and attachments (`queued_to_draft`); it never
deletes. A row that leaves the queue for the agent stays, without Cancel,
until its echo is in the presented timeline, for at most 8 s; a row requeued
under a new id is matched by client id and never shown twice. Cancelling
the head to Drafts lets the next eligible head take its place. If the Hub's
dequeue patch arrives before its busy status, follow-ups stay in the panel
through that handoff rather than briefly claiming the transcript. A stopped agent
with no such wait is not mirrored: its rows need an explicit Send now. The
Queue panel keeps its usual controls (order, clear, edit, send now) for the
rows it displays; reordering or clearing the visible tail does not move or
remove the outgoing head as a side effect. The actual queue remains the
source for delivery decisions, ordering, durability, recovery and
deduplication.

A transcript prompt whose acknowledgement or stall deadline ends without a
Hub refusal is not left in the transcript as a red row. Its fate is unknown
and the conversation has often moved on, sometimes from another device, so it
is parked in the session's drafts (cmid `recovery-<id>`) before its local
retry record is retired, with a quiet "Saved to drafts" notice. It is never
resubmitted automatically. A deadline only counts time the page could observe
an echo: a timer that fires late because the page was frozen, or while it is
hidden, offline or within the first seconds after resuming or reconnecting, is
re-armed after an authoritative snapshot check instead of parking. Parking
itself first refreshes the session snapshot, so a prompt the agent already
received is confirmed rather than saved. If the original echoes later, through
the live stream, a reconnect snapshot or after a reload, an unchanged parked
draft is removed when its original payload can be verified; in particular,
matching text or an attachment count alone must not delete edited bytes.
Hub refusals, a wedged local write
and queue edits or moves stay `held` with their inline chrome; a draft save
failure also leaves the held row in place.

Earlier unconfirmed sends are resolved at the next authored send, before the
new message enters the durable outbox or reaches the Agent. A compact decision
shows a short text preview and attachment count, without internal image tokens:

- **Ignore & send** saves each earlier message, including attachment bytes, as
  a durable draft before retiring its local retry record and sending the new
  message. The old message is never resubmitted by this choice.
- **Retry old** retries the original message identity and pauses the new send;
  the composer retains the new text and attachments.
- Closing cancels the new send and preserves both old and new content. A draft
  save failure stays in the decision and sends nothing new.

A steer pressed while the socket is down goes over HTTP if a fresh read confirms
the chosen turn. Otherwise it is saved as a Next turn send at the front of the
queue, behind earlier steers saved the same way, and leaves on reconnect.

For native steering, the receipt action is Check receipt, not Retry send.
A send whose captured turn ended first (`turn_unavailable`) runs as the next
turn when the page that made it reads the receipt. Any other definitive refusal,
or one first read after a reload, offers Return to drafts followed by the owner's explicit
Next turn choice; unknown content can be preserved in Drafts after the warning
that the original effect may still arrive. Neither of these choices automatically sends
the old content. A native operation targeting an existing saved source cannot
clone that source; ignoring its local receipt leaves the original Queue/Draft
and the Controller reservation alone. Recovery drafts are excluded from bulk
or scheduled activation.

Held messages have no permanent session-list warning, transcript banner or
floating attention reminder. Their existing inline delivery state and draft
recovery remain available. Pending offline sends retain their ordinary queue
indicator. This flow changes delivery orchestration only, not editor, IME,
selection, image-paste or caret behavior.

**Sessions drawer.** Connection state is app-level, not per session, so the
floating pill hides while the drawer is open and the drawer carries its own
inline line at the top of the list: "Reconnecting… · list from 3 min ago",
tappable into the same sheet. Row status dots keep meaning agent status. A
row with pending rows shows a small badge with the count. Sessions
without a cached tail show a subdued "Not cached" glyph while the Hub is not
live so the user knows before tapping.

**Reconnect.** The pill turns green "Synced" for 2 s, then disappears.

**Attention.** Earlier messages are handled by the pre-send decision above.
They do not raise the Mobile connection pill or add another session-list badge.

### Desktop

**Status line segment.** Always present, next to connection and worker state:
`● Live`, `◌ Reconnecting · 4 s`, `⏳ Waiting for a seat (2nd)`,
`⊘ Offline · 2 queued`, `⊘ Can't reach Matrix`, `⚠ 1 needs attention`, led
by a dot in the phase tone. Tooltip carries last synced time and the retry
countdown. Region hints yield width before this segment does, so a narrow
window never clips the connection state. Click opens the command palette filtered to
`Reconnect now`, `Retry held sends`, `Reload app`, `Update now`.

**Connection notice.** The status line alone was too quiet: a lasting outage
went unnoticed until a send sat waiting. Once an outage has earned a notice
(§Notice gate), a tinted chip
appears in the Prompt pane header, where the eyes are when writing. The
header has a fixed height, so the chip never moves the editor or its caret
(an earlier strip above the editor pushed the text down on every flap). It
shows the phase and the retry countdown, last sync age and queued-message
outcome on one line, with Retry now; its hover hint adds whether the device
or the server is the thing to check. On recovery it flashes "Reconnected"
and leaves. A shorter outage stays
in the status line only. While the server is not live the send button and its
shortcut hint read "Queue", because that is what a send does.

**Banners.** Only sign-in required, dataset changed, and update ready. The
update banner no longer counts down while the user is composing; it fills with
the download instead, and pressing it takes the update at once.

**Update policy (both products).** A deployed build is applied by the client
itself by default. Settings → Appearance → Web updates selects automatic
countdown or click-to-update. The mode and delay are device-local persisted
preferences shared by Desktop and Mobile; the default is automatic, 3 seconds.

Worker controller changes are only a reason to check the deployed module entry,
never proof of an update. A delayed claim can take over a page that already runs
that build. All lifecycle signals use the same coalesced bundle probe; an
unchanged entry or failed/offline check leaves the running page intact. Update
telemetry records the triggering signal and both loaded and deployed entries.

Connection open/close and foreground probes now use that same module-entry
authority through `clientConnection.ts`; `/version` sampled after boot cannot
stand in for the bundle a cached page actually loaded. Concurrent probes are
coalesced, identical update hints preserve one download, and a newer target
invalidates an older in-flight download before it may trigger navigation.
Reload telemetry is written at the actual navigation, rather than detection.
An explicit worker refresh that arrives during an older background refresh
waits for it and performs a fresh lookup before acknowledging readiness;
joining a pre-deploy download cannot authorize a same-build reload. Offline
probe failures also release the lifecycle dedupe window so recovery can
check again immediately.
A tab records its last attempted source/target pair in `sessionStorage`: if
the next document still runs that source and sees that target, automatic
application stops at the existing retry control. A user retry or a different
target can proceed. Native clients without a controlling worker navigate to a
fresh `cowboy-update` URL instead of replaying `location.reload()`; after the
module starts the transient parameter is removed for future cache-first boots.

The 2026-10-19 incident contained six recorded macOS updates that returned to
the same bundle in a 36-hour query window (including two at 18:44:43 and
18:44:47 +08:00). Worker takeover previously announced an update without
comparing bundle identities; `70146d1f` closed that initial trigger. The shared
connection path and navigation guard close the remaining bypass and repeat
paths. These are reload findings; they do not prove the exact WebKit callsite
that retained IOSurfaces during the separate WindowServer crash.

The download and the swap are separate. The bits are fetched the moment a
deploy is detected, ungated — what interrupts someone is the reload, never the
download — and the service worker reports each landed batch, so the update bar
fills with the real count and only promotes the shell once the whole boot
closure is cached. Nothing replaces a running build before its replacement is
here; no intent waives that.

The swap is then taken by whichever road arrives first. For positive countdowns, an
update is never applied while any of these hold — composer text or attachments
present, IME composition active, a row in `saving`/`sending`, a running turn in
the active session, or an editor in use — and when all clear, both products
apply after the configured countdown that starts only once the bits are here. A
busy moment rewinds it to its start rather than freezing it, and the check
re-arms every second so the reload lands on the first real pause. An editor is
in use while a composition is open, or while its window has keyboard focus and
it was typed in during the last 60 seconds: Desktop rests the caret in the
composer for the whole session, so focus alone would hold an update until a
manual reload. Typing in the last 20 seconds holds without the focus: a mouse
click on another session moves the caret out of the composer and opens an
empty one, which is the middle of writing a prompt, not a pause. An update is
also held while any draft's attachment bytes are still on their way to the
database (`draftsDurable`). A configured
delay of 0 explicitly applies immediately after the complete download, even
when the idle gate is closed. Manual mode still downloads in the background
but never applies without a press. Changing mode or delay takes effect for an
already-pending update; positive delay changes restart the full countdown.

While any download is running, the surface is a 3 px
translucent line at the top edge of the app, under the system clearance, with
no words and no touch target. It is not news and it is not actionable: the bits
arrive at the speed of the network. The bar — the words, the version, the press
— appears with the thing it announces. A user-requested download or retry uses
the same thin line; its retained intent still applies the build when ready.

The bar states what happened and draws what pressing it does as an outlined
pill, rather than phrasing the whole thing as an imperative sentence: a
full-width tinted slab at the top of a screen already means "notice" in this
app, so a verb inside one reads as a notice phrased oddly, not as a control.
The pill is decoration — `pointer-events: none`, `aria-hidden` — so the touch
target stays as wide as the screen and a screen reader hears one control. Its
words name what the *next* press does: Reload when the build is waiting, Cancel
once a press is already standing, Retry after a paused download, Try again
after a rollback. A swap already under way offers no pill at all.

Or by press: the whole update bar is the control, on both surfaces. A press
outranks the idle gate and the dwell, which exist to protect someone who did
not ask. It is never disabled while the download runs — a press then means
"take it as soon as it lands", so nobody has to watch a progress bar for
permission to say what they already decided — and after a paused download it is
also the retry. The bar is its own progress bar: one paint-only background fill
over a darker track, no extra node, no transform and no shadow, so it can live
over the phone's moving chrome (`mobile-spatial-presentation.md` §2.1). Its
full state is simply the bar's ordinary solid colour, and it snaps rather than
sweeps for a build that was already cached. The percentage never reads 100
before the bits are here.

A download that does not finish keeps this build running and tries again a
minute later. An update is always applied on the next launch.

**A build that does not start is put back (both products).** Downloading the
whole build before the swap removes the network from the failure modes, but a
build that downloads perfectly can still fail to run, and a PWA that boots into
a broken build is bricked until the next deploy. The service worker's
two-generation cache is the way out: the build the user was running moments ago
is still whole, document and hashed assets alike.

Knowing *that* it failed is the hard part — a crash during boot looks like a
slow boot, and a user who kills a white screen leaves no error behind. So the
swap is written down and the build that follows has to sign for it:
`swapping` written immediately before the reload; `booting` written by an
inline script in `index.html` before the first module, because one of the
failures watched for is "the entry chunk never evaluated"; and the marker
removed once the build has stayed up for 8 s. A load that finds `booting`
already there is therefore the load after one that reached the document and
never came up, which is the one signature a white screen leaves. A marker older
than 30 minutes, or from a clock that moved backwards, accuses nobody.

On that signal — or on the error boundary catching a crash while a swap is
still unsigned — the page asks the worker to put the previous generation's
shell back, and navigates to a fresh `?cowboy-rolled-back=` URL. Never a
reload (WKWebView replays the document that just failed) and never a
recovery param (those are network-first, and the network holds exactly the
build being run away from). The rollback is marked in a version-scoped state
cache, so the worker stops promoting that deploy and the next deploy clears the
rejection for free. The bar then carries a warning-toned notice naming the
build that did not start, and a press is what lifts the rejection and tries
again. After two failed starts the deploy is broken rather than unlucky: the
surface says nothing at all until a different build is deployed. A device with
no cached predecessor falls through to the ordinary forward recovery.

A chunk that could not be fetched is not that signal. It means the server was
away, as it is for several seconds while a deploy restarts the Controller, so
it takes the forward recovery and waits, even inside an unsigned swap. Every
rollback and every module recovery removes the marker before it navigates;
otherwise the next document reads `booting` and rolls back again.

### Copy

| Phase | Pill / segment | Detail sheet or tooltip |
|---|---|---|
| `connecting` | Reconnecting… | Retrying in 4 s. Your messages will send automatically. |
| `waiting` | Waiting for a seat (2nd) | Another client holds this account's active seat. |
| `degraded` | Connection unstable | Last heard from Matrix 45 s ago. |
| `offline` | Offline · 2 queued | This device is offline; check its network. Last synced 3 min ago. Everything you write is saved on this device. |
| `unreachable` | Can't reach Matrix · 2 queued | The network is up but the Matrix server is not answering; check the VPN or the server. Last synced 3 min ago. Everything you write is saved on this device. |
| `auth_required` | Sign in to sync | 3 queued messages will send after you sign in. |
| `fenced` | Reload required | This device was signed in as a different account. |
| reconnect flash | Synced | |
| attention | 1 message needs attention | |

## Conflict catalog

The arbiter serializes; the client replays pending obligations on the
arbiter's value. Most concurrency therefore converges without a decision.
This catalog lists every case where replay is wrong, ambiguous or invisible,
and fixes each with a server outcome and a presentation.

| # | Case | Outcome | Presentation |
|---|---|---|---|
| 1 | `submit` queued offline; the same `cmid` was already dispatched (device reloaded, or controller restarted) | server dedupes against a durable per-session submission ledger and confirms the id | row confirms silently |
| 2 | `submit` queued offline; session deleted, provider uninstalled, or view-only meanwhile | addressed `not_found` / `rejected` | `rejected` row: "This session is gone" with Move to another session (existing `move_draft`) or Discard |
| 3 | `submit` queued offline to a session that is now `busy` | Hub places it in the queue | row shows "Queued · sends after the current turn" |
| 4 | Several devices queued prompts to one session while some were offline | arrival order at the Hub; no reordering by authored time | rows show the authored time so the user can see why the order differs |
| 5 | `edit_queued` or `remove_queued` for a row that was already dispatched | addressed `not_found` | edit: text parks as a new draft via the existing orphan claim; remove: quiet notice "Already sent" |
| 6 | `cancel` pressed offline; on reconnect the targeted turn already ended or a new turn runs | server ignores a cancel whose `turn_seq` no longer matches | notice "The turn already finished" or "A newer turn is running" |
| 7 | `permission` answered offline; already answered elsewhere | addressed `already_resolved`, no duplicate envelope | card shows "Answered on another device" |
| 8 | Rename or reorder on two devices | last writer at the Hub wins; both are absolute sets | none; the list converges. A base-aware rename with a Keep / Use mine prompt is a Phase 4 option |
| 9 | Folder create or move replayed across a controller restart | folder mutations are idempotent by id server-side; a same-id same-name create is a no-op confirm | none |
| 10 | `delete_session` offline; the session received new messages meanwhile | soft delete applies; retention keeps it 3 days | row deletes with an Undo notice while offline; on reconnect nothing further |
| 11 | Session cleared (`reset_session`) elsewhere while a tail is cached here | snapshot carries `transcript_epoch`; a mismatch discards the cached tail instead of merging | transcript replaces cleanly; caption "Conversation was cleared" once |
| 12 | Long offline: more than 200 events plus more than 32 fill pages | forward cursor returns `gap` bounds | inline gap divider with Load |
| 13 | Auth expired while offline | reconnect returns 401 or 4001; local data and outboxes preserved | `auth_required` banner; after signing in as the same user the same dataset resumes and drains |
| 14 | Different account signs in on this device | dataset fence, existing behaviour | `fenced`; retained records stay recoverable through Settings → About → Storage |
| 15 | Two tabs, one device | atomic outbox deltas (existing); replica writes guarded by `lastSeq` | none |
| 16 | Client parked by capacity on reconnect | `waiting` with position; obligations stay queued | pill "Waiting for a seat (2nd)" |
| 17 | Replay partially fails with an unaddressed broadcast error | addressed results replace broadcast errors for client-originated commands | only the originating row shows the reason; other clients are not toasted |
| 18 | Held row after reload | `held` persisted in `session:<sid>:delivery` | a held transcript prompt is parked in drafts; other rows stay held; never auto-resent |
| 19 | Composer draft with images hits `localStorage` quota | drafts move to the dataset-scoped IndexedDB with text mirrored to `localStorage` for synchronous seed | no silent image loss; a pending paste placeholder is still lost on crash and stays documented |
| 20 | Update becomes ready mid-composition | update policy above | no reload on its own; the bar narrates its download and stays pressable |

## Server changes

Required for correctness of replay (Phase 2); the client design assumes them
and degrades to today's behaviour without them.

1. **Durable submission ledger.** Persist `cmid` on the user-message
   envelope, or a `submissions(session_id, cmid, seq)` table, bounded per
   session. `Submit`, `force_submit`, `requeue_prompt`, `add_draft` and
   `schedule_draft` dedupe against the queue, drafts and this ledger. The
   focused-session bootstrap returns `confirmed_cmids` for its tail so a
   reloaded client can retire outbox entries.
2. **Addressed command results.** A new `Outbound::CommandResult { ref, outcome, detail }`
   where `ref` is `cmid`, mutation `id` or `request_id` and `outcome` is
   `ok | not_found | stale | already_resolved | rejected`. Unknown-session
   no-ops become `not_found`. Broadcast `error` stays for genuinely global
   failures only.
3. **Idempotent sync by id, with confirmation.** Folder mutators accept a
   same-id replay as a no-op; a duplicate `Sync` re-emits a `sync_patch`
   carrying the id in `confirmed`. `SyncArbiter.seen` is pruned per session
   removal and bounded.
4. **Forward cursor.** `GET /api/sessions/{id}/bootstrap?after_seq=N`
   returns events after `N` when they are within the retained window,
   otherwise the tail plus `gap: { after_seq, before_seq }`. The response
   and `SessionMeta` carry `transcript_epoch`, incremented by
   `reset_session`.
5. **Target binding.** `cancel { session_id, turn_seq }` and
   `permission { request_id }` return `stale` / `already_resolved` without
   emitting a new envelope.
6. **Sessions revision.** `Outbound::Sessions { revision, sessions }` and
   `SessionMeta.updated_at_ms`, for freshness copy and cheap diffing. The
   full list stays; it is small.

`reset_session` remains live-only and is never placed in an outbox.

## Client changes

| Area | Files | Change |
|---|---|---|
| Replica | new `web/src/replica.ts`, `web/src/productSyncDatabase.ts` | value caches, closed scopes, eviction, sign-out clearing |
| Boot | `web/src/auth/ProductAuthGate.tsx`, `web/src/auth/authStatus.ts`, `web/src/setup/MachineSetupGate.tsx`, `web/src/App.tsx` | cached-identity mount, replica-latched gates, stall reload only without replica, skeleton only without tail |
| Store | `web/src/store.ts` | replica hydration in `connect()`, reducer writes, `after_seq` hydration, delivery metadata, addressed results, held-aware resend |
| Status | new `web/src/syncStatus.ts`; `components/app-shell/connection-banner.tsx` | derived phase, retry action, banner limited to decisions, idle-gated update |
| Scheduler | new `web/src/hydrationScheduler.ts` | priorities, preemption, offline pause |
| Mobile | `web/src/mobile/shell/*`, new `MobileSyncPill.tsx`, `MobileSyncSheet.tsx`, `MobileConnectionBanner.tsx` | pill, sheet, caption, gap divider, drawer badges |
| Desktop | `web/src/desktop/DesktopStatusLine.tsx`, `web/src/desktop/commands/*` | segment, palette commands, tooltip |
| Rows | `web/src/Composer.tsx`, `web/src/Transcript.tsx`, `web/src/localFirstDelivery.ts`, `web/src/durableDelivery.ts` | `held` / `rejected` states, Edit action, authored time |
| Drafts | `web/src/draftStore.ts` | IndexedDB attachments with `localStorage` text mirror |
| Protocol | `web/src/protocol.ts` | `CommandResult`, `after_seq`, `transcript_epoch`, `revision` |

## Phasing

Ordered by user-visible value; each phase ships independently.

1. **Open instantly, type immediately** (client only). Replica for
   sessions, machines, active tail and config; gate rewrite; unified status
   with the Mobile pill and Desktop segment; idle-gated updates; persisted
   `held`; cached caption; drawer badges. Replay risk is unchanged from
   today.
2. **Trustworthy replay** (server and client). Submission ledger, addressed
   results, idempotent sync by id, forward cursor with epoch, target
   binding; client retires or flags outbox rows from addressed outcomes;
   conflict rows 2, 5, 6, 7, 11, 12.
3. **Fine-grained prefetch and richer offline reading.** Scheduler P2 and
   P3, drafts in IndexedDB, gap divider, workspaces cache, "Not cached"
   glyphs.
4. **Optional.** Base-aware rename prompt, offline session drafts that are
   created on reconnect, cross-tab status via `BroadcastChannel`.

## Acceptance

Deterministic Bun tests cover status derivation, scheduler ordering and
preemption, replica write guards and eviction, delivery metadata across a
simulated reload, and the conflict table outcomes as reducer cases. The
pinned-Firefox conformance runner adds one suite: load online, populate the
replica, go offline, reload, assert first paint from the replica with no
splash, type, send to the queue, reconnect, assert exactly one server echo
per `cmid`. The send-latency fixture must show no regression.

Manual matrix on the physical iPhone PWA and a Desktop window:

| # | Scenario | Expected |
|---|---|---|
| 1 | Warm open, online | no spinner; live within the existing reconnect budget; caption fades |
| 2 | Warm open, airplane mode | full UI from the replica; pill `Offline`; type and queue; switch between cached sessions |
| 3 | Cold open, airplane mode | honest empty screen with Retry |
| 4 | Queue three messages offline, reconnect | all three echo once, in order, pill flashes `Synced` |
| 5 | Same as 4 but the controller restarts in between | still exactly once (Phase 2) |
| 6 | Session deleted from Desktop while the phone holds a queued prompt | `rejected` row with Move / Discard (Phase 2) |
| 7 | Update ready while typing on Desktop | no reload; applies after idle or on next launch |
| 8 | Sessions drawer swipe with the pill visible | 1:1 tracking, no dropped frames |
| 9 | Auth expiry while offline, then reconnect | `Sign in to sync`; after login the outbox drains |
| 10 | Two tabs, one device, both queue offline | both rows survive and both drain once |

## Implementation status

### Boot presentation (service worker `cowboy-v1740`)

Making boot network-independent removed the wait. It did not remove the
*impression* of one: the app still opened on a centred spinner and then cut to
a finished screen. Matrix is client-rendered and per-user, so it cannot be
pre-rendered at build time — but it can pre-render itself. Three layers, each
a strict improvement on the one below, and each optional:

| Layer | What it paints | When |
|---|---|---|
| 1. Boot shell | a static skeleton of Matrix's own layout (rail, bottom-anchored feed, composer, nav) in `index.html`, coloured from `cowboy:boot-theme` | with the document |
| 2. Last screen | a sanitized static copy of the resting screen the user left, mounted in a closed shadow root above the app | as soon as Cache Storage answers |
| 3. Live app | React, replacing content in place | when the active session's content is on screen |

Layer 1 is the floor: whatever else fails, the first frame reads as Matrix
rather than as a blank canvas or a spinner. `BootSkeleton.tsx` renders the
same markup, so `main.tsx`'s Suspense fallback, the auth gate's pre-probe view
and the setup gate's pre-list view are all one shape — nothing flashes between
the document's first frame and the app's first paint. `bootSnapshot.test.ts`
holds the two copies together.

Which chrome that skeleton wears — Desktop rail or Mobile bottom nav — is the
app's own last answer, replayed from `cowboy:boot-surface`. It cannot be
derived in CSS: `classifySurface` reads `navigator.maxTouchPoints` and the
native host and has no width term at all, so an iPad in landscape is touch and
a narrow desktop window is not. Before that key has ever been written the
shell approximates with `(pointer: fine) and (hover: hover)`, undone by
`(any-pointer: coarse)`, in that order.

The first screen is followed by what a conversation needs to be read: Markdown,
the highlighter and their stylesheet. They belong to the stored boot set, and
`readingParts.ts` reads them whole, with growing pauses after a failure, before
they are imported, because WebKit never asks again for a module that failed.
While they are missing a message is shown as text in its bubble. No stylesheet
link may hold up that look: WebKit applies no new `<style>` while one loads, and
Emotion adds each rule as one, so Vite's links start with `media="print"`
(`looseStylesheets` in `web/bootAssets.ts`).

Every other `import()` is guarded in the same way. `web/lazyParts.ts` wraps
Vite's preload helper: it reads the files of a view whole, a few times if
necessary, and imports the view only then. What the stored app holds is not read
twice. After the last attempt the view fails with the words of a missing part,
and the error card recovers the page.

A page always leads somewhere. Before the app runs, the start guard offers
**Open again** after 30 seconds. A stored app opens without a network. Where only
the service worker is stored so far, it answers a start without a network with a
small page that has **Try again** and opens the app once the service answers.

WebKit passes the messages of a `MessageChannel` through its network process. If
that process ends, a message on its way is lost, and React, which posts its own
steps this way, would never draw again. `next/install/start-guard.js` therefore
brings a `setImmediate` for WebKit that notices a lost step; React uses it.

Layer 2 is the SSG-like part. `bootSnapshot.ts` captures a few seconds after
the screen settles, re-armed whenever what is on screen changes, and only from
a *resting* screen: no sheet, dialog, drawer, keyboard, gesture, placeholder,
message still shown as source text because Markdown has not arrived,
Review page or turn in flight.

Saving the screen *as the user leaves* looks like the obvious design and does
not work. Writing to Cache Storage is asynchronous, and a document being
discarded does not stay alive to finish it, so the write is simply lost;
measured, a real navigation away saved nothing while a hand-dispatched
`pagehide` on a live page saved fine. `pagehide` and a backgrounding
`visibilitychange` are kept as best-effort extras, with a 60 s backstop, but
what the next open restores is the capture that already happened while the app
was alive.

The capture clones `#root`, drops everything outside the viewport (the overlay
cannot scroll, and this is what keeps a long transcript small), pins image and
media boxes, records scroll offsets, strips scripts and event handlers, and
serialises only the CSS rules that can still match. A capture of a real mobile
session is about 113 KB: 25 KB markup, 75 KB CSS, 13 KB `@font-face`.

Snapshot format 2 replaces textareas, inputs, contenteditable regions and whole
CodeMirror editors with empty boxes of the same dimensions. Editable text and
attachment widgets belong to the live draft, which can change after capture;
replaying them would briefly show already-sent content on the next open. The
loader rejects format 1, including its synchronous hint, so existing saved
screens cannot replay that content after this update. Live draft persistence
and restoration are independent of this presentation cache.

Cache Storage cannot answer inside the first frame, so a document that simply
painted the skeleton and replaced it a moment later would read as a flash —
placeholder shapes appearing and then being swapped for content is exactly the
jank this design exists to remove. Each capture therefore also writes a small
synchronous hint to `localStorage` (everything but the markup and CSS). The
document reads it before its first paint and, when it matches this open, holds
the placeholder shapes back behind `html.boot-restoring` while still painting
the canvas colour. That hint is judged by the same predicate as the record it stands for
(`window.__cowboyBootEligible`, defined once). Two copies of the rule drifted
apart immediately: the hint checked only the viewport and the age, so a
snapshot belonging to another session held the skeleton back and then released
it — exactly the flash it exists to prevent. Every path that declines the
saved screen reveals the skeleton, so no route ends on a bare canvas, and the
grace timer behind them is a safety net for Cache Storage never answering
rather than a deadline the parse can lose: a real phone fires a short timer on
time while the parse runs long, which would show the placeholder and then
replace it.

The overlay is also mounted before it is shown: `opacity: 0` so the browser
actually renders it and therefore fetches the faces the saved screen uses,
then revealed once `document.fonts.check` passes FOR THAT SCREEN'S OWN TEXT.
A bare family name only pulls the default unicode subset, so a Chinese
transcript would be drawn in a fallback and reflow when the real subset
arrived. Text drawn in a fallback has different metrics from the same text in
the real face, and the app repaints it in the real one — which is a jump a
moment after the content appears. The wait is bounded.

The hand-off is a removal, not a cross-fade. The overlay is only let go once
the app has painted the same screen, and dissolving one copy of that screen
through another doubles every glyph for a fifth of a second, which reads as a
flash rather than as a transition.

The saved screen's font-face rules remain in the document after hand-off.
Removing them with the overlay can repaint the live transcript in a fallback
face before its lazy font CSS import completes, even with cached font bytes.
The reading family is selected in a layout effect before the first React paint.

Session layout also has a single hand-off. Local replica adoption waits for the
local title/order/folder reads to settle, concurrently with the replica reads;
queue recovery and network admission do not depend on that wait. Each socket
buffers its session, machine and sync-patch baseline until `bootstrap_complete`
and reduces that batch synchronously before notifying React. Cached content
stays visible throughout reconnect, admission/auth controls pass immediately,
and an abandoned socket cannot publish an incomplete layout. Later live updates
retain their normal presentation cadence.

Measured with a real capture, saved screen mounted by CPU speed:

| CPU | Saved screen on screen | Placeholder shown |
|---|---|---|
| full speed | 29 ms | never |
| 4x slower | 257 ms | never |
| 10x slower | 500 ms | never |
| 20x slower | 1043 ms | never |

A snapshot that does not match this open — a different session, say — is
declined synchronously, so the skeleton paints immediately instead of waiting.

The overlay is a picture, never the app: closed shadow root (no shared ids,
selectors or focus), `inert`, `aria-hidden`, `pointer-events: none`. It is
shown only when every one of the user, the viewport, the colour scheme, the
session about to open and a 7-day age check agree, and it is sanitized again
on mount. `signalBootReady()` cross-fades it out two frames after the live
app has painted the active session; a 4 s safety timeout guarantees a stuck
app can never hide behind a picture of itself. `clearBootSnapshot()` runs on
sign-out, a login answer and a changed account.

Measured with a warm cache and EVERY response delayed by 12 s, mobile
viewport (in-page observer, Chrome, fake Hub):

| Moment | Time |
|---|---|
| document starts executing | 4 ms |
| boot skeleton on screen | 11 ms |
| the user's last screen on screen | 18 ms |
| handed over to the live app | 903 ms |

Not implemented: capturing the Review page (its content is the workspace, read
over the network), restoring a snapshot for a different session than the one
being opened, and any snapshot at all where Cache Storage is absent (native
WKWebView) — those fall back to layer 1.

### Boot on a weak connection (service worker `cowboy-v1738`)

Phase 1 opened from the replica only when requests FAILED. A weak connection
is slow, not failed, so four steps still waited on the network and the
installed PWA showed a white page, then a long splash, on every open:

| Step | Before | Now |
|---|---|---|
| App shell | the service worker answered navigations network-first with no timeout, so the document itself waited | cache-first; the deployed shell is fetched behind it and promoted only once its boot assets (`cowboy-boot-assets`, emitted by `vite.config.ts` for both surfaces) are cached, so the launch after a deploy is just as instant. A new worker generation opens from the previous generation's shell until its own is ready. Explicit `cowboy-update` / `cowboy-recover` navigations stay network-first |
| Identity | `ProductAuthGate` awaited `/api/auth/status` and used the cached principal only after the probe failed | mounts at once from a still-valid cached principal (`bootAuthDecision`); the probe runs in the background, is bounded to 10 s, is never superseded by a newer probe, and still tears the app down on a login answer or another account |
| Dataset | every IndexedDB read awaited `GET /api/sync/dataset` (8 s timeout), so the replica could not paint | the adopted dataset is remembered per user (`localStorageDatasetCache`); `connection()` still verifies it before socket admission, fences the owner and forgets the record when the Service was replaced |
| Surface chunk | `Suspense fallback={null}` painted white while the lazy surface evaluated | the same splash as the static document |

Applying an update downloads the deployed shell and its boot assets through
the worker first (`cowboy.refresh-shell`) and reloads only when they are
cached; on a weak connection the running build stays and the banner says the
download did not finish, instead of clearing every cache and reloading into a
white page.

The boot closure includes the Desktop Cockpit's nested lazy import, the lazy
chunks its first screen always mounts (`cockpitChunks` in `web/bootAssets.ts`;
a test fails when the shell gains one that is not listed), both
surfaces' recovery identities, and their static JS/CSS dependencies. A direct
network-first recovery navigation still returns the document immediately,
but may not promote it to the offline shell before that closure is cached.
The recovery facades must stay in that list: without a network a retry opens
the cached shell and imports only the recovery identity, so a missing facade
makes every retry fail the same way. Mobile removes the recovery parameter
once its surface module has loaded, so later reloads are cache-first again.

When a module cannot load and Matrix cannot be reached, the crash card says it
is waiting, probes with backoff (and at once on `online` or return to the
foreground) and reopens the app itself. At most two automatic reloads run per
tab until a surface stays up for eight seconds; manual retries are counted
apart, so presses made offline do not cancel that reload. After two recoveries
that led back to the card it offers **Clean restart**: the worker downloads the
shell and every boot asset again over the cached copies and removes nothing, so
a failed download leaves the cached app usable. Queued messages, drafts and
settings are kept. After a render crash it also leaves the open session.
Desktop's pre-module recovery guard probes these assets and bounds document
replacements separately from readiness retries (see
[Desktop bundle recovery](../web/src/desktop/FOCUS.md#desktop-bundle-recovery)).

Measured with a warm cache and EVERY response delayed by 12 s (in-page
observer, Chrome, fake Hub; `web/src/serviceWorkerShell.test.ts` holds the
worker's contract):

| Build | Document | Session list | Transcript |
|---|---|---|---|
| before | 12.0 s (white until then) | never within 45 s | never |
| now | 7 ms | 0.4 s | 1.1 s |

The numbers now equal an undelayed open. The launch that installs this
worker is still served by the old one; every later launch is cache-first.

Phase 1 shipped as a Web-only release (service worker `cowboy-v1722`):

- `web/src/replica.ts` owns the paint caches through new closed
  `ProductCacheScope` keys (`service:sessions`, `service:machines`,
  `session:<sid>:tail`, `session:<sid>:delivery`) on the existing dataset
  owner; sign-out discards them inside the same shutdown barrier as the
  outboxes, while an expired sign-in or a changed dataset only seals them.
- `web/src/replicaTail.ts` bounds a stored tail to the daemon's snapshot
  limits and detects a restarted transcript epoch by seq overlap, since the
  server does not yet carry `transcript_epoch`.
- `store.ts` paints replica sessions and machines in `connect()`, restores a
  cached tail in `openSession()`, persists tails on checkpoints, tracks
  `sessionsSource` / `transcriptSources`, persists held deliveries, derives
  the sync status (`useSyncStatus`, `retrySyncNow`, `canApplyUpdateNow`).
- Gates: the auth gate mounts from `cowboy:auth-status-cache` on a `retry`
  probe and keeps polling; the setup gate latches from the replica and names
  an empty offline start; the stall auto-reload fires only with no replica.
- Presentation: `MobileSyncPill` with its detail sheet, the Desktop status
  line segment, `TranscriptCachedCaption`, the update banner restricted to
  the update decision and gated by `canApplyUpdateNow`.

Phase 2 shipped as a Controller and Web release (service worker
`cowboy-v1725`):

- Submission ledger: the Hub keeps a bounded window of client `cmid`s it
  handed to a worker, and the user echo persists its `cmid` beside the event
  (`components/store/src/persistence.rs`, read back by both stores). `submit` and
  `force_submit` dedupe against the queue, that window and the restored log,
  and answer a replay with a queue patch confirming the id; `add_draft`
  confirms a replayed draft the same way. `requeue_prompt` releases the id
  when a crashed turn hands the prompt back. Hub-synthesized ids
  (`cowboy-*`, `__*`) stay reusable and never take part in this dedupe.
- Addressed results: `Outbound::CommandResult { session_id, cmid, outcome,
  message }` with `not_found` for a submit, draft, scheduled draft, edit or
  removal whose session is gone, `rejected` for a session the principal may
  not mutate or a view-only system session, and `stale` for an
  `edit_queued`, `remove_queued`, `edit_draft` or `remove_draft` whose row
  already left the queue or drafts (those commands carry the outbox mutation
  id as `cmid`). The Web store holds a refused row with the reason as its
  caption; for `not_found` it parks the content in the opened session's
  drafts before retiring the orphan, and for `stale` it keeps an edit's text
  as a new draft, retires the mutation and says so once (conflict 5).
- Idempotent sync by id: a duplicate `Sync` delivery re-emits a `sync_patch`
  confirming the id; a folder `create` that already produced the identical
  folder for the same actor is confirmed after a restart; the per-session
  `queue:` and `mobile-review:` dedupe sets are dropped with the session.
- Cleared transcripts: a snapshot whose tail carries a `context_cleared`
  boundary drops every cached row before it without paging history, and a
  join gap the fill cannot close truncates the unjoined prefix instead of
  leaving a hole; ordinary scrollback pages it back on demand.

Phase 3 shipped in part with the same release (service worker
`cowboy-v1730`):

- Hydration scheduler P2: `web/src/hydrationScheduler.ts` ranks busy sessions
  first, then the transcript MRU newest first, skipping the opened and the
  already hydrated sessions and capped below the MRU limit. The store runs
  at most two background bootstraps after the opened session's bootstrap
  settles, on `bootstrap_complete`, on `sessions` changes and on foreground,
  and cancels them when a session is opened or the socket closes. A
  prefetched tail lands in the replica like any snapshot.
- Sessions list: a paint-only badge counts a session's unsent or held rows
  (`useSessionObligations`), a "not cached" glyph marks sessions without a
  cached tail while the Hub is not live (`useCachedTailSessions`), and the
  Mobile drawer shows its own tappable connection line once the presentation
  notice gate passes while the floating pill hides.
- Drafts in IndexedDB (service worker `cowboy-v1732`, conflict 19): a
  composer draft's attachment bytes are written to the dataset-scoped
  `session:<sid>:draft` cache while localStorage keeps the text with its
  inline tokens and a flag; the bytes are read back once the product
  database knows its dataset and a mounted composer adopts them, or drops
  the tokens of images that are gone (`web/src/draftRestore.ts`). Without a
  database the old text-only quota fallback still applies; a pending paste
  placeholder is still lost on a crash.
- Drafts survive the reload that restores them (2026-10-11 field loss: a
  pasted image vanished when the update reload followed a mouse session
  switch). The store module loads before a reloaded page has bound its
  account, so its first database read fails. A failed read is not an absent
  record: the mirror keeps its tokens and its promise, a composer writing its
  seed back keeps both and leaves the record alone, and
  `retryDraftRestore` reads the bytes when the dataset is known
  (`openSocket`). The merge works on the live draft, so text typed and images
  pasted meanwhile stay, and an image deleted meanwhile stays deleted. New
  attachment bytes start their database write at once rather than after the
  typing pause; writes for one session are ordered, so a save cannot land
  after the discard that followed it; a draft sent before the database
  answered has its record discarded instead of coming back. Dropping an
  orphaned token no longer collapses every run of spaces in the draft. The
  text is stored on every change even while an image is still encoding, and
  an image that settles after its composer was replaced is handed to the
  store (`composer/draftHandOff.ts`).
- Queue/Draft row edits in IndexedDB: the attachments of a session's
  in-progress row edits are one `session:<sid>:edits` record keyed by
  `kind:id`; each edit's localStorage record keeps its text, tokens and a
  flag. They used to live whole in localStorage, where one pasted screenshot
  could exceed the quota and the fallback kept only the text. The contract is
  the composer draft's: a failed read keeps the promise, the restore runs
  again when the dataset is known (`retryPendingEditRestore`), an open row
  editor adopts the bytes when they arrive, an edit still waiting for its
  bytes is neither rewritten in the database nor claimed for parked-draft
  recovery, and an update waits for bytes in flight (`pendingEditsDurable`).
  Without a database the localStorage record is the fallback; its quota path
  now removes only the image tokens instead of collapsing the text's spacing.
- P3 hover prefetch: a mouse resting on a Desktop sessions row for 150 ms
  fetches that tail ahead of the P2 queue (`prefetchSessionTail`).
- Conflict 7 (Controller and Web release, service worker `cowboy-v1734`):
  the Hub appends no second `permission_resolved` row for a request already
  resolved in the session log, so an answer given on two devices at once
  resolves once; the first broadcast already clears the other device's card,
  so no addressed `already_resolved` result is needed. "Already resolved"
  means a resolution newer than that id's latest `permission_request`: the id
  is the agent's JSON-RPC request id and starts over with every agent
  process, so an older resolution under the same number is a different
  request and must not swallow this one. Creating a session
  while Matrix is unreachable now says "Needs a connection" in place instead
  of the browser's fetch error, and Stop while unreachable says so too
  instead of dropping the tap (`cancelTurn`, class C; service worker
  `cowboy-v1735`).
- One indicator per surface (service worker `cowboy-v1731`): the transcript
  tail's "Reconnecting…" row is removed on both products; the Mobile pill is
  restyled to the transcript pills' tinted language; "needs attention"
  excludes the opened session, lists sessions with an Open action, and can
  be hidden until a new row is held (`useHeldDeliveries`, `attentionCount`).

Not yet implemented: the forward bootstrap cursor with `transcript_epoch`
(a plain `after_seq` cursor is unsafe while canonical rows such as tool calls
and streaming messages are updated in place under their first seq; it needs
a per-row update watermark first), a turn-bound `cancel` outcome (`stale`),
the sessions `revision`, the Mobile long-press prefetch, and the inline gap
divider (superseded by dropping an unjoinable prefix). The New Session
picker already lists workspaces from the replicated Machine registry, so a
separate `service:workspaces` cache is not needed.

## Joining live events and snapshots

`web/src/streamFold.ts` folds raw streamed text into the same rows as the
Controller (`components/store/src/persistence/blocks.rs`): one row per message
under the sequence of its first chunk. A subagent, Call or widget row never
interrupts a message; every other event does. Change both sides together.

- The bootstrap reads `subagent_state.watermark_seq` before the rows, so the
  rows contain every event up to it. A text row of this device in that range
  is part of a Controller row and is not kept beside it. An event in that range
  that arrives later is dropped.
- The rows can contain a few later chunks. Their place in the message decides
  when this device received the message from its start on one connection.
  Otherwise they are kept, and one more read after the message settles it.
- Texts are never compared to find a repetition.
- Nothing is carried across a new socket: events can be missing, and a
  restarted Controller can use an unstored sequence again.

## Open decisions

- **Cached identity offline.** Decided 2026-10-13: the app opens on the last
  principal whenever Matrix cannot be reached, even past the earliest known
  session deadline (service worker `cowboy-v1920`). A device that reports
  itself offline opens at once instead of waiting for the probe; an online
  device still waits for the bounded probe and opens on the stale principal
  only when that probe fails with a network or 5xx answer. The principal is
  cleared on explicit sign-out and superseded by the login answer, another
  account or the lock screen the moment the server says so. Cached history
  pages already live in the service worker cache today, so this widens
  reading, not exposure class. The native shell's loader follows the same
  rule for a WebView that exposes Service Workers (see
  `apps/native-shell/loader/index.html`): once the app has been reached from
  that shell, later launches hand off without probing, so an offline launch
  opens the app's cached shell. iOS WKWebView exposes Service Workers only
  with App-Bound Domains, which the shell now declares
  (`limitNavigationsToAppBoundDomains` and `WKAppBoundDomains`); until a
  build with that declaration is on the device, an offline launch there shows
  the loader's offline card.
- **Offline session creation.** Deferred to Phase 4. Until then New Session
  stays a Class C action with an in-place "Needs a connection" outcome.
- **Rename conflicts.** Last writer wins is proposed as sufficient; a
  base-aware prompt is listed as optional because the cost lands in the
  arbiter and the frequency is low.

### Cached transcript recovery (2026-10-01)

A replica tail makes history readable, but does not acknowledge the live
bootstrap. Focused cached transcripts keep retrying failed bootstrap requests
with 750 ms, 2 s, 10 s, then 30 s backoff while visible and connected. A 200
response without the session's snapshot is still a failure. Superseded requests
cannot apply snapshots or schedule retries. Returning to the foreground retries
a cached transcript even when its WebSocket remained healthy.

The cached caption shows retrying or failure and offers **Retry sync**. Only a
real snapshot removes it; receiving unrelated WebSocket traffic is insufficient.
Queue source retries retain their separate finite failure behavior.

The loopback browser regression uses the actual product store, IndexedDB and
WebSocket with synthetic data: `just transcript-recovery-browser BROWSER BUNDLE`
after `just send-latency-bundle BUNDLE`. It restores an old partial answer,
receives two 503s and an empty 200, then checks automatic recovery, exact
canonical content and removal of the cached caption.
