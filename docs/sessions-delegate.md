# `sessions.delegate`: one validated action to hand a task to an executor

Status: decided design, 2026-12-04, revised after the high-risk design review
(see 'v1 scope'). Thin wrapper over `sessions.create`; no new state machine. Strategy (planning, choosing executors, verification) stays in
the `prepare-delegation` / `dispatch-plan` skills.

## Why

Delegations dispatched with raw `sessions.create` repeatedly failed on
mechanical details: presets must be `provider/preset`, `cwd` must be a
workspace id, executors start from the default branch and miss unmerged
predecessor commits, every brief repeated the executor contract, and executors
could not read the planner's review results so the planner pasted them (its
own output tokens). This action makes those steps deterministic.

## Action

`control.apply` name `sessions.delegate`, input:

```ts
{
  preset: string,                 // required, "provider/preset"; provider derived from it
  cwd?: string,                   // workspace id; default: the caller's execution workspace
  machine_id?: string,            // default: the caller's execution Machine
  title: string,                  // as sessions.rename
  task_id: string,                // [A-Za-z0-9._-]{1,64}
  owns?: string[],                // <= 32 repo-relative paths/globs, informational
  base?: {commit: string} | {branch: string}, // commit = full 40/64-hex SHA
  brief: string,                  // the task text written by the planner, <= 64 KiB
  share_calls?: string[],         // <= 8 managed call ids owned by the caller
  wait_ms_before_async?: number   // passed through to the sessions.create wait
}
```

## Behaviour

1. **Validate before creating anything**, each with a fixed, actionable
   refusal that echoes no input: preset format and existence for that
   Provider (`preset_unavailable` with the valid ids); workspace id
   (`unknown_workspace` with the valid ids); Machine placement (same rules as
   `sessions.create`); `task_id` and `base` formats; `share_calls` ownership
   and terminal state (`call_not_shareable`).
   The runtime search tries the planner's runtime first, even across Providers,
   then the Controller's ordered per-Provider preferences
   (`--provider-preferred-runtime-machine` or
   `MATRIX_PROVIDER_PREFERRED_RUNTIME_MACHINES`), then the selected execution
   Machine, the Service default from
   `project-placement.json`, and remaining enrolled Machines in ID order.
   Candidates must still satisfy hard `--provider-runtime-machine` restrictions,
   project placement policy, and the existing readiness and preset checks.
   A non-colocated planner remains limited to its execution and runtime Machines;
   preferences cannot expand that scope. The chosen runtime is passed explicitly
   to session creation; directory runtime defaults do not replace it.
2. **Compose `initial_prompt`** deterministically:
   - the executor contract, a versioned constant (`EXECUTOR_CONTRACT_V4`
     or `EXECUTOR_CONTRACT_V4_GOAL` for a goal-enabled executor) in sync with
     the `dispatch-plan` skill
     (STATUS / QUESTION / EVIDENCE lines, stop only for listed cases, finish
     within the turn, no reviews, integrate latest default branch and
     re-verify, commit, report once; goal-enabled executors report STATUS only
     on their terminal turn). Version 4 requires presenting reviewable
     deliverables via `docs.present` with `request_feedback:true` when the brief
     or repository policy requires human approval. Discover active plugin
     guidance with `help:docs`, stop with `needs_context` naming the `doc_id`,
     and execute only explicit planner-relayed approval citing that ID and
     digest. Presentation is not asking the human. Version 3 added that
     executors talk only to the planner: they never ask the human or start a
     login, authorization or approval flow, and report `needs_context` instead.
     Version 2 tells executors to wait for background commands they started with their own tools; version 1 named
     Matrix's `commands.read`, which native-first defaults no longer offer to
     Codex and Claude executors. The constant comes first so executors on
     the same Provider and model share an identical prompt prefix;
   - a header: `[Matrix delegation] task <task_id> from <planner session id>
     ("<planner title>"); owned paths: <owns or "as stated below">`;
   - if `base`: `First, before anything else: git merge --no-edit <sha>` (or
     `git fetch origin <branch> && git merge --no-edit FETCH_HEAD`), and
     report a merge conflict as `blocked` without resolving unrelated code;
   - if `share_calls`: one line per call naming how to read it
     (`matrix.calls.result("<id>",{offset:0,chars:12000})`);
   - the planner's `brief`.
3. **Create** through the existing `sessions.create` path with `notify:true`
   (forced) and the composed prompt, inheriting all its authorization, the
   creator link, placement and the `wait_ms_before_async` behaviour.
   If the planner is filed in a folder, creation uses that folder's defaults.
   Before preparing the workspace or starting the worker, the Controller
   copies the planner's effective memory and call switches, calls-per-turn
   budget, compatible call targets and review preferences, and capability
   flags. Enabled and disabled switches both survive a change of Provider
   defaults. An existing folder MCP binding takes precedence; otherwise
   current or pending session bindings are prepared in the executor's own
   scope (requiring split execution). When the planner has bindings, the
   executor waits for its selected MCP policy to be prepared instead of
   launching without it. The planner's binding epoch and app view grants
   are not copied. A delegated Codex session disables prompt
   suggestions only when its pinned Provider package declares support.
   The chosen executor preset stays intact and paid cache keepalive consent
   is never inherited.
4. **Record** a session setting `delegation_task:<child>` =
   `{task_id, owns, planner, base, contract: "v4", shared_calls}` written with
   the creator link, readable through `sessions.info` (`delegation` field) and
   shown as the task id in the Tasks pane watch row.
5. **Shared call reads.** `calls.result` / `calls.inspect` from the child
   session are allowed for exactly the ids in its `shared_calls`, when the
   call's parent is the child's creator and owner matches. Read-only; never
   continue, cancel or reuse. Revoked automatically when the child or the
   call is deleted.
6. **Receipt**: the `sessions.create` receipt plus `task_id`.

## Out of scope

Workspace start-point at a commit on the Machine (the `base` merge step is the
v1 mechanism), any new delegation state or lifecycle, executor reviews.

## Tests

Validation refusals (each case, nothing created); prompt composition (with and
without base/share_calls; contract constant included verbatim); creation
through the same path (notify forced, wait passthrough); setting recorded and
exposed; effective settings applied before preparation across Provider
defaults, with the existing widening check retained for ordinary creation;
shared reads allowed only for listed ids, creator's calls, same
owner, terminal state; denied for other sessions and after deletion; receipt
replay.

## Delegation watch: wake the planner only when it must decide

Principle: Matrix observes executors deterministically (no tokens) and wakes
the planner only when a planner decision is needed or a delegation reached a
terminal point. Things only the owner can resolve go to the owner directly.
Every delegation ends in exactly one planner-visible terminal event.

### Watch scope: until the executor settles, not one turn

The `queue.submit`/`sessions.create` watch follows one prompt's turn. A
delegation instead watches the executor **session** until it settles:
idle, empty queue, no in-flight prompt, and no pending background work of its
own (its managed calls, background commands, subagents, workflows or
notices). Turns the executor starts for itself (woken by its own background
notice) and turns started by the owner typing into the executor are covered,
so a completion can never happen outside the watch. A session-level watch
replaces the per-turn watch for `sessions.delegate` (and for follow-ups sent
to a delegated executor with `notify:true`).

### When the planner is woken

| Executor state | Planner woken? | What happens |
| --- | --- | --- |
| Settled; last reply has `STATUS: done` / `done_with_concerns` | Yes, once | Completion notice with the reply tail (verification needed) |
| Settled; `STATUS: needs_context` / `blocked` | Yes, once | Decision notice with the question |
| Settled without a `STATUS` line | Yes, once | Notice flags "no status line"; planner corrects once |
| A turn ended, but the executor is not settled (background work pending, more queued) | No | Watch continues |
| Turn stopped abnormally: rate limit / quota, refusal, provider error | Yes, once | Planner decides (wait, switch preset, stop) |
| Crashed / interrupted, or workspace preparation failed | Once, after one automatic `sessions.retry` attempt for transient preparation failures | Notice with the cause if the retry did not recover it |
| Waiting on a tool approval or an in-session question | **No** | Owner is notified directly (Web Push + Tasks needs-you) after 2 min; planner learns at settlement |
| Executor Machine offline / reconnecting | **No** | Owner is notified after 15 min offline; planner learns at settlement |
| Busy with no observed activity for 30 min (unheld) | Yes, once per delegation | Stall notice: planner may wait, correct or cancel |
| Executor deleted / trashed | Yes, once | Terminal notice |
| Watch older than 24 h | Yes, once | Expiry notice with current state |
| Controller restart | Per restart catch-up | Same rules after recovery; never silent |

All planner notices are capped per delegation (default 6) so a looping
executor cannot drain the planner's budget; the cap is reported in the last
notice.

### Fewer wakes when several executors finish together

When more than one delegation notice for the same planner is queued and not
yet dispatched, the dispatcher delivers them as **one** prompt (one turn, one
read of the planner's context) instead of one turn each. Each notice keeps
its own id and settles from the combined turn's echo and `TurnEnd`; a
combined delivery never merges notices with owner prompts or other kinds.
No artificial delay is added: only notices that are already waiting are
combined.

### Prompt cache

- Fewer, meaningful wakes are the first saving: intermediate turn ends,
  owner-only conditions and machine outages no longer cost a planner wake.
- While a planner waits, a wake inside the effective cache lifetime is warm;
  beyond it, phase B heartbeats (`docs/session-heartbeat.md`) keep it warm
  only when measurements prove it pays; otherwise the single cold wake is
  accepted as the cheapest outcome. Delegated work that is blocked on the
  owner or offline never keeps the planner warm.
- Notices are compact and decision-oriented (state, status line, question or
  evidence summary, read hint), so a routine wake needs little reasoning.

### Corner cases covered by tests

Executor self-continues through its own background notices; owner types into
the executor mid-task; executor queues more work for itself; reply missing a
status line; status says done while background work is still pending (not
settled, no wake); rate-limit stop; crash before start with brief queued
(automatic retry once); approval pending then resolved (owner notified,
planner not woken); Machine offline then back; stall; deletion; 24 h expiry;
two and three executors settling within one dispatch window (one combined
turn); notice cap reached; Controller restart at each step.

## Planner shows as working while delegations are open

Owner requirement: while any delegation a planner started has not reached its
terminal event, the planner session must look like it is still working, even
though its own turn has ended.

- **State.** `SessionMeta` gains a derived, read-only `awaiting` summary:
  `{delegations: n, oldest_started_at_ms, needs_owner: bool}`, computed from
  the planner's open delegation watches (and recovered watches after a
  restart). It is not a session status: the planner stays `running` (idle),
  so the owner can still type to it, and nothing about dispatch changes.
  It clears exactly when the last open delegation emits its terminal event
  (completion, decision, failure, expiry, deletion), including when that
  notice is still queued for the planner.
- **Sessions list (Desktop and Mobile).** A planner with `awaiting.delegations
  > 0` shows the same loading icon as a busy session (no "Working" badge),
  with a compact count (e.g. `2 delegated`). `needs_owner` (an executor waits
  for the owner's approval or answer, or its Machine is offline) uses the
  existing attention treatment so the owner sees where to act.
- **Planner transcript.** Below the last message, the unified Background
  work dock lists delegates alongside calls, reviews and native tasks.
  It shows a status glyph, task identity, compact model/effort and elapsed
  time or owner-attention reason. Selecting a delegate opens the executor
  through normal session selection. Pending owner inputs remain answerable
  below the matching row; the dock does not occupy the composer.
- **Push and accuracy.** Updates ride the existing peer-watch update
  broadcast (no polling). If the Controller cannot establish the state (watch
  registry unavailable), show nothing rather than a stale spinner.
- **Tests.** Spinner appears on delegate, persists across the planner's idle
  period and a Controller restart (recovered watches), shows attention for
  owner-only conditions, clears on each terminal kind, never blocks sending
  to the planner; Desktop and Mobile browser conformance in light and dark.


## v1 scope (after the design review)

The review (Codex sol-6-2-max, 13 high) showed that a session-level settle
watch and combined notice dispatch reopen the same core problems as the
earlier delegation protocol (settle racing new work, every self-continuation
path, evidence lost across restarts, batch claims). v1 therefore keeps the
shipped, reviewed per-prompt watch and implements only the following. The
sections "Delegation watch", "When the planner is woken" and "Fewer wakes when
several executors finish together" are deferred and are **not** part of v1.

1. `sessions.delegate` as specified above, **without `share_calls`** (and
   without automatic `sessions.retry`). Review findings for an executor are
   written into a Matrix document or the brief.
2. **Pending-work line in the completion notice.** When a watched executor
   turn ends, the notice adds one informational line if the executor still
   has its own pending background work (managed calls, background commands,
   subagents, workflows, scheduled wakeups or drafts), e.g.
   `Executor still has 1 call and 1 command pending; it may continue on its
   own. Send a notify:true follow-up if you need its final result.` This is a
   snapshot, never a settlement decision.
3. **Owner-only conditions go to the owner.** The existing reminders for a
   pending tool approval or in-session question are sent to the owner (Web
   Push and Tasks needs-you), not into the planner. A new owner alert fires
   once when a watched executor's Machine has been offline for 15 minutes.
   The no-activity reminder still goes to the planner. All remain advisory
   and never end the watch.
4. **Planner shows as working** (section above), derived from the planner's
   open watches in the peer-watch registry: while any executor is working for
   the planner the planner session shows the loading icon and the live line;
   when the last open watch ends (its notice has been produced), it clears.
5. The wait-on-spawn implementation is reviewed in code review for the
   detached-writer case (a response already gone must never mark the result
   delivered; it then goes to the notice path).

## Delivery modes

| Scenario | Decision | Reason |
|---|---|---|
| 1. Initial task | `sessions.delegate` (the brief is the new session's first turn) with notify; add `wait_ms_before_async` (cap 60 s) only when the task should finish within a minute; otherwise end the planner turn. | No running turn exists; ending the planner turn protects its prompt cache; the inline wait catches short tasks without a wake. |
| 2. Answer to an executor question | `queue.submit` `next_turn`, `notify:true`. | The executor's turn has ended; steering would be refused (`promptRequired`). |
| 3. Mid-run correction | `queue.submit` with the delivery `queue.options` recommends: Claude `next_checkpoint`, Codex `current_turn`, Antigravity `next_turn` with `front:true`. `not_delivered` means the turn already ended: resubmit as `next_turn` with `notify:true` under a new operation (the first outcome is definite). Hard stop: `interrupt` with `target`. | Keeps the executor's cache hot and stops wasted work; the retry costs one in-turn tool call, not a wake (F6). |
| 4. Scope addition | `next_turn` (FIFO) with `notify:true`. | Never mix new scope into an active commit/STATUS boundary. |
| 5. Completion/failure notices to the planner | Queued `next_turn` notices; never steered into a busy planner. Reads already withdraw stale call/command/subagent notices (F8). Coalescing deferred until D21 data shows bursts worth a ledger change. | Steering breaks the planner's reasoning; coalescing is high-risk for little measured gain (F7). |
