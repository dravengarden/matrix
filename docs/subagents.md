# ACP subagents

Matrix is an ACP client for subagents (`unstable_subagents`, schema 1.13). The
worker declares `clientCapabilities.subagents: {}` in `initialize`, so an
adapter runs each subagent as its own child ACP session instead of an opaque
tool call of the parent. Matrix shows each child as one live row of the parent
session, routes its permission requests to the person, and can stop it alone.

## What the adapters send

Both production adapters choose the standard form only when the capability is
an object (Claude `dist/acp-subagents.js` `clientSupportsSubagents`, Codex
`subagentProtocol` in `dist/index.js`).

| | claude-agent-acp 0.99.1 | codex-acp 2.5.0 |
|---|---|---|
| Announcement | `subagent_update` on the parent (title, description = role, `capabilities.cancel: {}`, `state: running`) before any child traffic (`announceNativeSubagent`) | `subagent_update` with `capabilities: {}`; `cancel` is toggled later to `{}` / `null` while a turn of the child runs (`publishCancellation`) |
| Child traffic | Ordinary updates whose `sessionId` is the child (`toChild`), including its tool calls, messages and `config_option_update` | Same; the child also gets `session_info_update` and model configuration |
| Parent transcript | The Agent/Task tool call is hidden (`routeRfdLaunch`); the delegation prompt and the reply become linked `session_message`s (`linkedSessionMessages`, `launchReply`) | The `spawnAgent` collab call is consumed (`StandardSubagentEventRouter.handle`); no `session_message` is sent, the reply is the child's last message |
| Work state | `idle` + `end_turn` / `cancelled` / `error` (`rfdEndState`); `requires_action` while a child request is open (`awaitingUser`) | `idle` per child turn end (`turnEndState`); `unknown` when the thread closes |
| Stop one | `session/cancel` with the child id stops only that task (`cancelChildSession` → `stopTask`) | `session/cancel` with the child id cancels it and its descendants (`cancelChild`) |
| Parent cancel | Spares background children (`perTaskStopAffordance: true` in the RFD form) | Cascades to children |
| Nesting | A grandchild is announced on its parent child's session | Same |

Matrix's Codex delta series (`third_party/codex-acp`) does not touch subagent routing.

Antigravity (`agy` 1.5.x) declares no subagent capability and its own
subagents run past the turn, so its proxy hosts them instead (design
[Subagents](antigravity-real-accounts-design.md#subagents)): the `Subagent`
facade tool starts another `agy` session inside the parent's turn and the
proxy sends this same form (`subagent_update` before child traffic, the
delegation prompt as a linked `session_message`, the child's own updates and
permission requests under its session id, `idle` with a stop reason at the
end; `session/cancel` of the child id stops only that child, and a parent
cancel or turn end stops all). The child's reply is its last message once idle.
A model label is reported only when agy confirms the child's model, and usage
is not reported: the proxy has no per-child token counts, and adding them waits
for a probe of what the pinned agy reports on a child's prompt result.

The label comes from the child's configuration as agy confirmed it: the new
session's `configOptions`, then the full set the last replayed parent setting
(`session/set_model`, `session/set_config_option`) answered with. The proxy sends
the worker exactly one `config_option_update` with that `model` option (a complete
select option; a choice list over 32 KiB is sent empty). agy's own
`config_option_update` frames for a session the proxy opened are withheld by
default, until agy confirms the session closed: only a child that started with
nothing replayed onto it hears them. Once
settings were replayed onto a child, none can be ordered against the replays, and
an abandoned or late session has no worker row, so those stay withheld. A replay
whose answer lists no model leaves the model unknown, so the child has no label
(and no model attribution) rather than the default's.

## Routing (worker)

`src/acp_subagents.rs` owns the registry; `handle_session_notification` in
`src/acp.rs` calls it before any root-only projection:

- A notification whose `sessionId` is a known (or evicted) child is folded
  into that child and never reaches the parent timeline, usage, configuration
  options, completion capture or managed final text.
- A root `subagent_update` registers or patches a child (`null` clears a
  field). One from a child session registers a nested child.
- A root `session_message` (or chunk) sent to a known child is its delegation
  prompt; one received from it is its result. Unlinked messages stay ordinary
  root updates.
- Any other root update is unchanged.

Each change publishes a complete `cowboy_subagent` snapshot as an ordinary
`Event::Update` of the parent: `sessionId`, monotonic `revision`,
`parentSessionId`, labels, `state`, `stopReason`, `error`, `cancellable`,
`prompt`, `result` (the linked reply, else the last message once idle),
counts and the latest 24 activity entries (tool title/status, message text).
Text is bounded (600 bytes per entry, 8 KiB for prompt/result); streamed text
alone republishes at most once per second and is flushed by the next
structural change or root update. Thoughts and plans of a child are not kept.

A snapshot also carries the child's `model` and `usage`. The model is the
display name of the child's own `model` configuration option (both adapters
send the child a `config_option_update` with one choice: Claude
`childModelOption`, Codex `subagentConfigurationOptions`), else
`_meta["_claude/model"]` of its `usage_update`, else the only row of an idle
state's `_meta.quota.model_usage`. `usage` holds the counters of an idle
state's ACP `usage` when an adapter reports one; neither production adapter
does today (Claude `rfdEndState`, Codex `turnEndState`), so the row shows tokens
only once one does.

## No longer reporting

A snapshot's `reporting` is `false` while a child is `running`, the parent has
no turn in progress, and the child sent nothing for ten minutes since the
parent's turn ended (`QUIET_AFTER`, checked once a minute). A child waiting on
the person (`requires_action`) is never quiet. Any later traffic of the child
publishes it as reporting again. Clients also treat a working row as not
reporting after a worker exit, crash or a new worker's `starting` lifecycle,
until a newer snapshot arrives. The row then reads "Not reporting" in a
neutral tone: Matrix claims neither success nor failure, and Stop is offered
only while the worker still grants it. An `idle` snapshot without a stop
reason reads "Ended: outcome unreported", never Done
([background-tasks.md](background-tasks.md#32-display-groups-presentation-only)).

## Persistence and presentation

The Controller's `EventReducer` keeps one durable row per `(session, child)`:
a later snapshot reuses the first row's seq (an UPSERT), survives turn ends,
and does not split a parent message that streams around it. That position is
the child's durable transcript anchor (`transcript_anchors`), shared by the Hub
and the store writer across restarts and eviction. The Controller stamps each
snapshot with `observedSeq` and the worker `incarnation`; clients render the
snapshot with the highest `observedSeq` (else `revision`) at the row's first
position (`web/src/derive.ts`), and the focused bootstrap plus a lookup repair
any cached row whose terminal snapshot the reconnect tail did not carry. See
[background-tasks.md](background-tasks.md) §4.

`web/src/TaskRow.tsx` draws one compact row on Desktop and Mobile: title,
model and counts, a Stop button while `cancellable`, and the state chip last.
The row never expands: its default action (a Desktop Conversation widget,
`Tab` selects it) opens the Background tasks inspector, where
`SubagentDetail` (`web/src/SubagentCard.tsx`) shows the prompt, the bounded
activity and the result. Stop asks first with the same `ConfirmSheet` as the
session's Stop (Mobile's inset card, Desktop's centered dialog); `Keep running`
sends nothing. On Desktop, `x` on the selected row opens that confirmation
(`conversation.stopSubagent`, see `web/src/desktop/FOCUS.md`).

## Observed transcripts

The bounded snapshot answers "what is it doing"; the observed transcript shows
everything the child did, with the same `<Transcript>` as a session or a
Call's conversation. It is presentation only: nothing here changes how an
adapter runs a subagent, what Matrix declares in `initialize`, or what the
parent or child model sees.

**Worker.** `route_subagent_notification` (`src/acp_subagent_routing.rs`)
makes every routing decision first, then offers each of a known child's own
updates (not `subagent_update` or linked `session_message`s, which the
snapshot presents) to `AgentSink::observe_subagent`. The worker bounds it to
1 MiB (`runtime_wire::bound_observed_update`) and emits it as a
`cowboy_subagent_event` runtime update (`{childSessionId, update, dropped?}`)
into the ordinary outbox, but never waits: it only `try_lock`s the outbox, and
a busy outbox or one with 4,096 unacknowledged events drops the update and
counts it for that child, whose next emitted update carries `dropped`. It does
so only while the latest prompt carried `observe_subagents` (a
`CoreCommand`/`WorkerCommand::Prompt` `serde(default)` field the Controller
sets). Replayed history during `session/load` is suppressed before routing,
as for the parent.

**Machine.** Runtime protocol 7 (`SUBAGENT_OBSERVATION_PROTOCOL_VERSION`)
marks a Controller that keeps observations. For a Controller connection
negotiated below it (a rollback while workers still observe, or queued
observations replayed to it), the broker replaces each observed update with
an inert steering result without a `cmid` (`retire_observation`): the runtime
sequence stays contiguous and that Controller stores nothing. A worker that
reconnects to a broker negotiated below version 7 (a Machine rollback) retires
them itself at egress, including replays.

**Controller.** `subagent_transcripts::divert` takes these updates out of the
runtime projection before `apply_event`, so they never enter the parent
timeline, the Hub log or the reconnect tail. A bounded queue (8,192; overflow
counted per child) feeds one write-behind writer, separate from the session
store writer, which:

- fences replays by `(worker_epoch, runtime_seq)` against the newest stored
  row of that incarnation;
- honours a transcript Clear through a fence recorded when the Clear is
  admitted (`subagent_transcripts::fence`, before the replacement worker
  starts), never by waiting in the store writer: updates received before it
  are skipped, rows already written are deleted by this writer alone (the
  Clear transaction does not touch them) once before the next batch or right
  after a batch that ran across it; a fence wakes the writer even with no
  further update. A failed deletion is retried before each batch and every
  5 s, holding that session's post-Clear updates until it succeeds; the
  session's cached state is forgotten. A Controller crash between a
  write and that deletion can leave pre-Clear rows; they are presentation
  only;
- forgets cached children only between batches, never mid-batch;
- strips U+0000 before binding, as PostgreSQL JSONB requires;
- coalesces streamed text chunks of one message (same kind and `messageId`)
  into one row while its serialized size stays within 128 KiB;
- trims a larger update (text first, then `content`, `rawOutput`,
  `rawInput`, `locations`) and marks it `_cowboy.truncated`;
- keeps at most 20,000 rows per child, then one final `limit` gap row;
- writes dropped counts as `cowboy_observation_gap` rows.

Rows live in `subagent_events` (migrations `0084` / SQLite `0058`), keyed by
`(session, child, seq)`, deleted with the session and, through the fence, by
Clear. A failed write
loses rows, never agent work. `GET /api/sessions/{id}/subagents/{child}/transcript`
returns the newest page, an older page (`before_seq`) or rows after a cursor
(`after_seq`, with `more_after` when the row or byte limit stopped it), at most
200 rows or 2 MiB, under the session's ordinary read authorization.

**Web.** `useSubagentTranscript` (`web/src/SubagentTranscript.tsx`) loads the
newest page when a subagent is selected, then reads strictly one request at a
time, each bound to the selection that queued it: the first read starts from
the newest page (or after the newest cached row), forward reads follow the
merged rows (a row the writer may still extend is read again) and drain
`more_after` pages in runs of 50 that queue their own continuation, polling
every 1.5 s while the subagent works and twice after it stops; "Show earlier
activity" pages back. `observedTimeline` (`web/src/observedTranscript.ts`) prepends the
delegation prompt as the first user message and hides gap rows behind "Some
activity was not recorded". A subagent with observed rows reads like a Call:
Desktop shows its transcript beside the details (which then omit the bounded
activity), a phone opens the transcript first with Details one level deeper.
A subagent with no observed rows (older worker or Controller, or a run from
before the release) keeps the snapshot details unchanged.

## Per-model usage

Both adapters end a prompt with `_meta.quota.model_usage`, one row per model
with the turn's `token_count`:

- claude-agent-acp 0.99.1 `turnQuotaMeta`/`quotaMeta` (`dist/acp-agent.js`):
  rows from the SDK's `result.modelUsage` increments, which also count Task
  subagents, sidechains and internal calls; its `usage_update` names the
  model in `_meta["_claude/model"]` (`attachUsageModel`, since 0.81).
- codex-acp 2.5.0 `buildQuotaMeta` (`dist/index.js`): one row for the current
  model (`currentModelId` without a `[…]` suffix); its `usage_update` has no
  model, and a subagent's `usage_update` reports only its last turn's context.

The worker (`src/acp_model_usage.rs`) adds the rows of every turn it ran and
carries the totals on the session usage as `raw._cowboy.modelUsage` (model,
total/input/output/cached-input tokens, turns), republishing the last usage
when a turn adds rows. Session info lists one row per model when there is
more than one, and names the context's model when the adapter does. The totals
cover the current worker: a new worker starts again from zero, like the
context figures. A Codex subagent on another model shows that model on its
own row only; codex-acp reports no per-model tokens for it.

## Permissions and elicitations

A child's `session/request_permission` and session-scoped
`elicitation/create` travel the existing permission channel. The worker adds
`_cowboy.subagent: { sessionId, title }` to the presented tool call; the
transcript record, the Desktop approval dock and the Mobile overlay name the
subagent. A subagent's request stays pending across the parent's turn end.
System, Full Access and managed read-only sessions answer child requests
exactly like their own, so a managed child never waits on a person. An
`elicitation/complete` names only the elicitation, so it resolves a child's
pending URL elicitation exactly like the parent's.

## Stopping the whole session

A parent Stop still stops everything. After cancelling the parent, the worker
also sends `session/cancel` to every child that is working and currently
cancellable, because claude-agent-acp spares background children on a parent
cancel in the subagents form. Codex cascades on its own; the extra cancel is
harmless there.

## Stopping one subagent

Web sends `cancel_subagent { session_id, subagent_session_id }`; Matrix MCP
exposes the same command as `sessions.cancel_subagent`. The
Controller refuses it unless the Machine speaks protocol 40
(`SUBAGENT_CANCEL_PROTOCOL_VERSION`) and the session's live worker reports
`supports_subagent_cancel`; it never queues the stop for a later worker. The
Machine forwards `WorkerCommand::CancelSubagent` only to such a worker and
otherwise acknowledges a refusal, which the Controller shows as an error. The
worker sends `session/cancel` for the child only while that child is working
and its adapter grants `cancel`. All wire additions are new variants or
`serde(default)` fields; no existing command changes meaning.

## Turn lifecycle

Child traffic counts as turn progress for the idle watchdog and marks the
current prompt as having visible output, so a parent waiting on a long
subagent is never cancelled as silent or replayed. Working subagents raise the
session's background level (`max` with the SDK's own count), so a subagent
that outlives the prompt keeps the session unsettled and blocks unattended
Provider reloads. The parent's own turn completion, steering and queue are
unchanged.

## Releases

| Part | Component |
|---|---|
| Capability, routing, snapshots, child stop | worker generation (Machine release) |
| Child model/usage, `reporting`, per-model usage totals | worker generation (Machine release) |
| `CancelSubagent` routing, protocol 40 | Machine |
| Durable row coalescing, `cancel_subagent` inbound and MCP action, protocol gate | Controller |
| Bridge forwarding (`matrix serve-acp`) | the `matrix` CLI the ACP client starts |
| Row, activity, Stop confirmation and key, request attribution, not reporting, model breakdown | Web |
| Observed child updates (`observe_subagent`, `observe_subagents` prompt flag) | worker generation and Machine (wire field) |
| Retiring observations for a protocol-6 Controller | Machine (runtime protocol 7) |
| Observed transcript storage, writer and read API | Controller |
| Observed transcript view | Web |

A Web without the row ignores `cowboy_subagent` updates. A Controller without
coalescing stores one row per snapshot. Without a protocol-40 Machine and a
current worker, Stop is refused. Snapshots from an older worker carry no
`model`, `usage` or `reporting` (read as reporting) and its usage has no
breakdown; the Web then shows neither, and still marks a row not reporting
after a worker change. Every addition is an optional field. An older worker
or Machine ignores or drops `observe_subagents` and sends no observed
updates; the Web then keeps the snapshot details.

## ACP bridge clients

`matrix serve-acp` (`src/acp_bridge_subagents.rs`) projects each
`cowboy_subagent` snapshot for its client. A client whose `initialize`
declared `clientCapabilities.subagents` gets the standard form: a
`subagent_update` on the parent (or on the child that launched it) with the
labels, `capabilities.cancel` while Stop is possible and the state (`unknown`
while not reporting); the delegation prompt and result as linked
`session_message`s; and the child's tool calls and message text as updates of
the child session, each delivered once. Its `session/cancel` for a child
session becomes `cancel_subagent`, and a child's permission request is asked in
the child session. Any other client gets one `tool_call` per subagent
(`cowboy-subagent:<child>`, kind `think`, title `Subagent: <title>`), updated in
place with a status (`in_progress` while working or not reporting, `failed`
when stopped or failed, else `completed`) and a text naming the prompt,
progress, model and result; a child's permission request is asked in the
parent with `Subagent <title>:` in its title. The projection follows the
bridge's replay and catch-up order, ignores older revisions and restarts when
the client reloads the thread.

## Known gaps

- Per-model totals live in the worker and restart with it.
- A bridge client sees a child's tool titles and statuses and its message
  text, not tool output or thoughts; the snapshot does not keep them.
- The observed transcript starts with the first worker and Controller that
  both speak it; earlier runs keep the snapshot. Reading a provider's own
  stored child history to backfill them is not implemented, and must never
  use `session/load` or resume for inspection.
- A child's permission and elicitation requests stay in the parent
  transcript; the observed transcript does not repeat them.
- The view polls while the subagent works instead of receiving pushed rows.
