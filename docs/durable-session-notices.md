# Durable session notices (design)

Status: **Step B draft, not implemented.** Revision 1 (2026-12-04), baseline
`origin/main` at `7504b5a13`. Step A (the in-memory watch extended to
`sessions.create`, steering-safe turn boundaries and bounded reminders) shipped
separately; see `docs/agent-api.md`, "Session completion notices".

Revision 1's high-risk design review (Codex `sol-6-2-max`) found prerequisites
in the Controller core that any "exactly once across a restart" notice needs
first, plus design fixes. Open before revision 2:

- Runtime ACK can precede the write-behind commit of an echo or `TurnEnded`, so
  a crash can erase the only completion evidence: keep replay until watched
  evidence commits, else report `unknown`.
- An accepted prompt can wait in dispatch preflight or write-behind queue
  persistence with no durable record: require acknowledged queue or hand-off
  admission before promising a watch; withdrawal needs committed evidence.
- `stopped` needs authoritative closure of the attempt's worker epoch and a
  committed writer watermark, not a flush plus a timer.
- Clear deletes the transcript and writes its divider separately: capture the
  Clear generation at admission and order settlement against it.
- Watch and notice ids must include durable session incarnations
  (`initial:<id>` recurs when an id is recycled).
- Steering echoes must use the shared turn-boundary predicate (done in Step A
  for the in-memory watch) and the echo lookup needs an indexed exact-`cmid`
  query.
- Claimed notices need the shared per-row claim reconciler, not only an
  unclaimed-row pass.
- Tracked notices need a fresh server-generated namespace; reclassifying
  `session-notice:` would change existing queue rows and pre-upgrade ids.
- Medium: receipt/watch atomicity, durable read fallback, stale reminders,
  in-place streaming activity, atomic capacity, store copy, CLI creation via
  the in-session Agent API grant.

## 0. Background and decision

The goal is a reliable "plan with one agent, execute with another" loop across
Providers, for example a Claude planner handing a plan to a Codex
`sol-6-2-medium` session and answering its questions. A full *Supervised
Delegation* protocol (delegation records, child report actions, Matrix-authored
child prompts, turn ledgers) went through five high-risk design reviews without
converging: every revision had to reach deeper into Matrix internals (turn
identity, delivery paths, Clear, deletion writers). On 2026-12-04 the owner
chose the smaller path described here:

- **Mechanism (Matrix):** make the existing session completion notice durable,
  let `sessions.create` arm it for the first prompt, and add bounded advisory
  reminders while a watched turn waits on the human or makes no progress.
- **Policy (skills):** planning, orthogonal task splitting, topological
  dispatch, the child's status convention, answering and verification.

Every child turn is started by a prompt (the planner's, or the human's), so one
watch per planner prompt already covers a multi-round exchange: brief →
question → answer → … → done. Matrix still never authors a prompt into the
watched session.

## 1. Current behavior (unchanged semantics)

`control.apply queue.submit` with `notify:true` (or `matrix session prompt
--notify`) watches the prompt's own turn: the first `TurnEnd` after its echoed
user message. When it ends, Matrix queues one `[Matrix] Session … finished the
turn for your message …` prompt into the sender with the stop reason and the
last 1,200 characters of the reply (`docs/agent-api.md`, "Session completion
notices"; `peer_notices.rs`; `hub_peer_notice.rs`). Outcomes: finished, stopped
before finishing, withdrawn from the queue, target deleted.

Gaps this design closes:

1. The watch is Controller-process memory (2 s poll, 24 h cap, 256 watches): a
   restart loses it and replays report `notify:"lost"`.
2. Evidence comes from the bounded hot window, so a long turn can end as
   "result no longer in memory".
3. The notice itself is a non-durable `session-notice:` prompt.
4. `sessions.create` with `initial_prompt` cannot be watched.
5. A watched turn blocked on an approval or a human question, or making no
   progress, says nothing until it ends (possibly never).

## 2. Watch records

A watch is a durable row, keyed by the watched prompt:

`session_watches`: `watch_id` PK (`<target_session_id>:<cmid>`),
`owner_user_id`, `sender_session_id`, `sender_registration` (the sender's
creation timestamp, to detect a recycled id), `target_session_id`,
`target_registration`, `cmid`, `kind` (`submit|create`), `state`
(`watching|settled`), `outcome_json`, `echo_seq`, `turn_end_seq`,
`reminders_json` (raised reminder identities), `admitted_at_ms`,
`settled_at_ms`.

### 2.1 Admission from `queue.submit`

Admission rules stay as today (`peer_notices::admit`): a non-empty next-turn
prompt to another ordinary session of the same owner; the existing refusals
(`notify_requires_next_turn`, `notify_requires_another_session`,
`notify_unavailable`) remain. The in-memory 256 cap becomes a durable cap: at
most 64 open watches per sender and 256 per owner (`capacity`).

After the submit is accepted, the watch row is inserted **before** the receipt
is returned, with the retry schedule `Spawn::finish` uses for the creator link
(100/400/1600 ms). If it still cannot be written the receipt says
`notify:"unavailable"` with the existing wait command, and no notice is
promised. A crash after the queue accepted the prompt and before the row
committed leaves the operation receipt unrecorded, so a replay reports
`pending`/`unknown` exactly as today; the caller then uses the wait command.

`replayed()` no longer compares process generations: a replay reports the watch
row's state (`watching`, or `settled` with its outcome). Receipts written by an
older Controller (with `watch` set and no row) still report `notify:"lost"`.

### 2.2 Admission from `sessions.create`

`sessions.create` accepts `notify:true` only with a non-empty `initial_prompt`.
The creation path already reports which creation-owned id the first prompt uses
(`execution-initial:<child>` on the execution path, `initial:<child>` on the
same-Machine path); `Spawn::finish` inserts the watch row for that id, in the
same retry block that persists the creator link and before the receipt is
written. The receipt gains `notify`, `target` and `prompt` as for
`queue.submit`. A failed watch write never fails the creation (a retry would
duplicate the session): the receipt says `notify:"unavailable"`.

## 3. Observation

### 3.1 Evidence

A watch settles from **committed** evidence, so a restart or a long turn cannot
lose it:

- the persisted queue (the prompt is still queued);
- `prompt_dispatches` (the Controller handed the prompt to a worker; written
  before hand-off, keyed by `(session_id, cmid)`);
- the persisted transcript: the user-message echo carrying `cmid`, searched from
  the dispatch's position onward, then the first `TurnEnd` after it, or a
  user-message echo with another cmid before any `TurnEnd` (a later prompt
  started without a turn end: `interrupted`).

The in-memory `prompt_progress` remains a fast path; any decision it makes is
re-checked against committed events before settlement.

### 3.2 Triggers

- The post-commit `TurnEnd` hook in `store_writer.rs` (next to the swarm and
  workflow hooks) checks open watches on that session.
- A 15 s reconcile pass, also run at startup, re-evaluates every open watch from
  committed evidence. It replaces the per-watch 2 s polling task.

### 3.3 Outcomes

Settlement is one conditional update (`state = 'watching' → 'settled'`) that
also inserts the notice row (§4), so a watch settles and notifies exactly once.

| Evidence | Outcome |
| --- | --- |
| echo, then a committed `TurnEnd` | `finished` with the stop reason and the reply tail read from committed events |
| echo, then another prompt's echo before any `TurnEnd` | `interrupted` |
| echo, no `TurnEnd`, worker no longer live and the store writer flushed past the epoch's last event for one reconcile interval | `stopped` with the persisted status |
| not queued, no dispatch record, not echoed | `withdrawn` (removed or moved to drafts) |
| dispatch record, no echo, session idle with nothing in flight for one reconcile interval | `not_delivered` |
| target transcript cleared while watching | `cleared` |
| target missing, or its registration changed | `gone` |
| sender missing or its registration changed | settled silently (no notice) |
| open for 7 days | `expired` (the wait command still works) |

A watch never settles from a status projection alone (`Crashed` may precede a
late `TurnEnd`); `stopped` requires the flush and liveness conditions above.

## 4. Durable notices

The notice becomes a tracked kind on the shared delivery, as call, subagent,
swarm and workflow notices are:

- `NoticeKind::Session`, prefix `session-notice:` (the existing
  `PEER_NOTICE_PREFIX`), client message id `session-notice:<target>:<cmid>`
  for the final notice and `session-notice:<target>:<cmid>:r<n>` for reminders.
- Table `session_notices` with the `subagent_notices` column set and an echo
  index, wired into `agent_model.rs` (including `is_reserved_call_notice_cmid`,
  so no client can forge one), `store/managed_calls/notice_delivery.rs`,
  `projection.rs::NOTICE_TABLES`, `prompt_origin` (`session_notice`, as today),
  `remote_runtime/notice_recovery.rs` (payload from the row) and
  `store/copy.rs`.
- Recovery mirrors subagent notices: a pass at startup and every 30 s pages
  through rows that are `enqueued` without a dispatch claim and submits them by
  exact id; claimed rows go through the shared claim reconciliation, which
  settles ambiguous sends as `unknown` and never resends them; Machine-reconnect
  wakes are the shared ones.
- Before delivery the existing checks still apply (sender exists, not closing,
  same owner), plus the sender registration check.
- Notice text keeps today's wording, adds the target's Provider and preset, and
  for `finished` reads the reply tail from committed events.

## 5. Reminders

While a watch is open and its prompt is running, the reconcile pass raises
advisory reminders. Each is a notice; none settles the watch.

| Reminder | Identity | Raised when |
| --- | --- | --- |
| `approval_pending` | worker epoch + request id | a permission request pending > 2 min |
| `human_question` | worker epoch + request id | an elicitation pending > 2 min |
| `no_progress` | echo seq | the turn is open with no new committed event for 30 min, and none of the holds |

Holds for `no_progress`: queue or session paused, hibernation, Machine
disconnected or reconnecting, workspace preparation, `meta.resource_wait`,
account fence, and a pending approval or question (reported as their own
reminder). At most 3 reminders per watch; the identity is recorded in
`reminders_json` in the same transaction as the notice row, so a reminder is
raised once.

The reminder names the session and the waiting request, and says plainly that
only the human can answer an approval or an in-session question. The sender can
answer a question that the child put in its reply only after the turn ends
(the skill convention, §7).

## 6. Bounds and authority

- Watches are created only by an explicit sender action (`queue.submit` or
  `sessions.create` with `notify:true`). Each produces at most one final notice
  and three reminders.
- Notices keep Matrix origin and never reset the scheduler's unattended-turn
  guard, as today. Child turns remain governed by the existing creator grants
  and Provider pacing; nothing here adds a path into the watched session.
- Watches and notices follow the owner of both endpoints; registration checks
  stop a recycled session id from inheriting a watch.

## 7. Skills (separate deliverable)

Provider-neutral `SKILL.md` shipped with the Matrix plugin:

- `delegate-task` (planner side): write a self-contained brief (objective,
  owned paths, constraints, verification command); create the executor with
  `sessions.create` + `initial_prompt` + `notify:true`, choosing Provider and
  preset; end the turn; on each notice, read the reply and status, answer with
  `queue.submit notify:true` within the mandate or escalate to the human, and on
  `done` verify the evidence itself (run the checks, read the diff).
- The brief carries the executor convention: end every turn with
  `STATUS: done | done_with_concerns | blocked | needs_context`, followed by
  `QUESTION:` when a decision is needed and `EVIDENCE:` (commits, checks). The
  notice's reply tail makes it visible without an extra read.
- `plan-and-dispatch`: tasks declare `owns`, `depends_on`, `verify`,
  `executor`; dispatch in topological order, in parallel only for disjoint
  ownership; integrate each accepted result before starting dependents (the
  dependent's brief names the commit to merge first); one final review.

## 8. UI

Tasks pane gains open watches of the current session (target title, Provider
logo, preset, watched prompt, state, last reminder), so a planner's executors
are visible at a glance; a row opens the target session. Desktop and Mobile.

### 8.1 Owner input on delegated watches

The Controller's existing live watch projection (`GET /api/sessions/{id}/watches`)
adds `inputs` for each open watch on a `sessions.delegate` executor. Ordinary
watches retain their existing state, attention and reminder behavior. Inputs
disappear as their child requests resolve or the watch settles. The same
`peer_watches_updated` WebSocket invalidation is published for an addition,
removal or replacement, even when the watch's coarse attention is unchanged.
The parent session's live `awaiting.inputs` counts distinct pending owner
prompts (not a duplicate for every watch of the same child).

Each input has `kind` (`permission`, `question` or `call_approval`), `child`,
`request_id`, `title` and `summary` (at most two lines and 240 characters).
Native options are `{id, label, kind}`; a question with an ACP elicitation
also carries the original `elicitation` payload. Summaries use a tool title
and its first argument's display metadata, not file contents or tool output.
The live pending-request index retains up to eight presentation records of
at most 4 KiB per session, independent of the hot transcript. A request whose
details no longer fit or are no longer available is still counted; if its
event has also left the hot tail, its row has no fabricated answer choices.

A managed-call approval is the same aggregate owner prompt as the child's
`call_approval` broadcast: its row's `request_id` is the first presented
approval id, and `request_ids`, `prompt_revision`, `reason` and `items` retain
the original values (including all presented ids, not only displayed items).
An answer must bind to that presented set. Approval expiration is checked
on observation, not inferred from cached rows.

The watch route checks visibility of both endpoints and their recorded
owner. Answers continue to use the child's existing permission, question
and call-approval endpoints. The projection adds no authority and never
sends a message or wakes the parent agent.

At delivery time, an input push (`req:perm:`, `req:approval:` or
`peer-input:`) for an executor with an open visible parent watch rechecks
the pending child request. It retains the original intent's recipient,
preferences, dedupe key and tag but opens
`/?session=<parent>#input=<child>:<request_id>` (the fragment value is URL
encoded). Permission occurrences resolve their event sequence to the live
request id, consulting durable history for evicted events. Call approval
occurrences focus the aggregate row. Prefer the original planner's watch,
otherwise the oldest visible open watch. Without such a watch, or for other
notification categories, the existing destination is unchanged. The
service worker carries the bounded opaque input id through display and
click, preserving the existing `#task=` navigation for ordinary alerts.

## 9. Phases and acceptance

1. **Mechanism:** migrations (Postgres and SQLite), watch admission and
   replay, `sessions.create notify`, committed-evidence settlement, `TurnEnd`
   hook and reconcile pass, notice kind and recovery, reminders, docs
   (`agent-api.md`, help text, CLI `--notify` on `matrix session create`).
   Tests: restart before and after the watch row; replay reporting the watch
   state; old-generation receipts; long turn whose echo left the hot window;
   interrupted, withdrawn, not delivered, cleared, gone and expired; `Crashed`
   followed by a late `TurnEnd`; recycled target and sender ids; notice
   recovery for unclaimed and claimed rows; reminder dedupe and holds; capacity.
   Live acceptance on OVH: Claude Opus planner creates a Codex
   `sol-6-2-medium` session with `notify:true`, receives a `needs_context`
   status, answers with `queue.submit notify:true`, survives a Controller
   restart mid-turn, and receives the final `done` notice.
2. **UI:** Tasks pane watches.
3. **Skills:** `delegate-task`, `plan-and-dispatch`, dry run on a real plan.
4. **Explicit skill entry:** `/` picker with deterministic skill injection
   (separate design).

Later candidates (each needs its own design): structured child reports, Matrix
delivered answers or nudges, pinned start commits, cross-Machine watches.
