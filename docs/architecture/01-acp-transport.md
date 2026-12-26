# Transport — ACP

Every agent is driven over the **Agent Client Protocol (ACP)**: JSON-RPC 2.0
over stdio. cowboy depends on the official **`agent-client-protocol`** crate
(the same one Zed uses). The stable ACP v1 wire schema is independent of the
Rust SDK's major version. The SDK surface is isolated behind `src/acp.rs`
(client) and `src/acp_bridge.rs` (server).

cowboy implements the crate's **`Client`** trait and connects to each agent (the
agent is the ACP *server*). This is the crate's primary supported use — no
"play both sides" proxy tricks.

## Role split

```mermaid
flowchart TB
    H["Hub<br/>(state + fan-out)"] --> CMD["cmd_rx<br/>per session"]
    CMD --> RS["run_session<br/>command loop"]
    RS -->|"prompt / cancel /<br/>set_config_option"| AG["agent subprocess<br/>(ACP server)"]
    AG -->|"session/update<br/>notifications"| NOTE["notification handler"]
    NOTE -->|"Event::Update"| H

    style H fill:#eef2ff,stroke:#6366f1
    style AG fill:#dcfce7,stroke:#16a34a
```

## One thread per agent

`run_agent()` (`src/acp.rs`) is spawned on its **own OS thread** with a
current-thread Tokio runtime. This is the only place agent I/O happens. The flow
inside `agent_main()`:

1. **Spawn** the subprocess (`Command::new(spec.command).args(spec.args)`), then
   move it into a **per-agent cgroup** (`src/cgroup.rs`) so its entire process
   subtree can be reaped in one shot on teardown (see *Turn liveness*).
2. **Connect** over the child's stdin/stdout (`ByteStreams`).
3. Build the `Client` with three handlers:
   - **`on_receive_notification`** → `handle_session_notification()`: translate
     each ACP `SessionUpdate` into a Hub `Event` (most pass through verbatim as
     `Event::Update`; `config_option_update` is special-cased).
   - **`_claude/sdkMessage`** → `handle_native_activity()`: combine the selected
     Claude behavior's native execution state with the prompt lifecycle, so
     background-task continuations report Busy even after a prompt has returned.
   - **`on_receive_request`** → the **permission handler**: for *system*
     sessions, auto-approve; for human sessions, enqueue a pending request with a
     oneshot channel so a human (any client) can answer it. The request keeps
     its real JSON-RPC id, and SDK cancellation clears the pending UI request.
4. **Run** the connection loop (`run_session`) and **race it against
   `child.wait()`** — if the agent *process exits* before yielding control
   (→ `Crashed`), that's caught here. A still-*alive* agent that simply stops
   responding mid-turn is caught separately by the idle prompt watchdog (see
   *Turn liveness* below).

## Capabilities advertised

cowboy advertises a **minimal client**: no `fs`, no `terminal`. Agents that ship
their own tools (Claude Code's Read/Write/Bash, etc.) then operate **directly on
disk themselves** — cowboy never has to build a PTY backend or fs sandbox. This
is the single biggest scope-reducer in the design.

It does advertise the presentation capabilities it renders: `session.compaction`,
`session.notices`, form/URL `elicitation` and `subagents`. With `subagents`, a
notification may belong to a child session rather than the one Matrix opened;
`handle_session_notification` routes those through `src/acp_subagents.rs`
before anything else, so a child's messages, tool calls, usage and
configuration never reach the parent (see [subagents](../subagents.md)).

## Handshake & session start

`run_session()` performs the ACP handshake:

```mermaid
flowchart TB
    INIT["Initialize"] --> CAP["read caps<br/>(resume? / load_session?)"]
    CAP --> NATIVE{"native id?"}
    NATIVE -->|no| NEW["NewSession<br/>(persist id)"]
    NATIVE -->|yes| FAST{"resume supported?"}
    FAST -->|yes| RESUME["ResumeSession<br/>(no replay)"]
    FAST -->|no, load supported| LOAD["LoadSession<br/>(compat replay)"]
    FAST -->|neither| ERROR["fail closed<br/>(preserve id)"]
    RESUME --> MODE["mode + config"]
    LOAD --> MODE["mode + config"]
    NEW --> MODE
    MODE --> LOOP["command loop"]

    style INIT fill:#eef2ff,stroke:#6366f1
    style LOOP fill:#dcfce7,stroke:#16a34a
```

- **Resume** uses the agent's own session id (`agent_session_id`, persisted in
  storage). Matrix prefers ACP `session/resume`, which restores native state
  without returning prior messages. Older agents may fall back to
  `session/load`; only that compatibility path suppresses replayed updates
  because Matrix already holds the event log. If neither capability exists,
  startup fails closed instead of silently replacing the native thread.
- **Resumability** is narrower than having an id. Providers persist a native
  thread lazily: `session/new` returns an id before any transcript or rollout
  exists, so a thread becomes resumable only once a prompt has started in it
  (or it was itself resumed). The Controller derives this from its durable log
  (`Hub::agent_session_id_for_resume`); the worker and Machine broker carry it
  as `WorkerSnapshot::native_thread_materialized`, and every Machine-initiated
  relaunch (generation cutover, fallback, Provider roll) resumes only
  `resumable_agent_session_id()`. An empty context therefore reopens with
  `session/new` rather than crashing on a strict resume.
- **Startup liveness** is bounded per phase (`initialize`, session
  establishment, configuration). Only a pre-initialize stall is retried; an
  ambiguous session operation is surfaced once with its actual method name.
- **Mode setup** uses a Zed-style default: if the agent advertises a
  provider-specific full-access mode, cowboy selects it to avoid permission UX
  friction (`bypassPermissions` for Claude Code, and `yolo` for a Provider
  package that selects `acp_session_mode_yolo_v1`; Codex exposes the equivalent
  as a config option).
- **Config options** (mode / model / effort chips in the UI) come from the agent.
  Codex returns them in the session response; Claude sends them later via a
  notification. The Zed bridge waits briefly for the first options before
  completing `session/new`, then continues forwarding live updates. A
  `acp_session_mode_yolo_v1` Provider uses session *modes* instead of config
  options for approval selection, so cowboy synthesizes a `"mode"` config chip
  for the UI. No first-party Provider selects that contract since Gemini's
  retirement; it remains a supported Provider SDK behavior.
  **Grok** exposes model/reasoning choices through `x.ai/sessionConfig`; Matrix
  projects them as standard chips and maps its permission extension to a
  dedicated Default / Auto / Always Approve selector.

## The command loop

The loop awaits `cmd_rx` (routed from the supervisor) and translates each
`AgentCommand`:

| Command | ACP action |
|---|---|
| `Prompt(blocks, cmid)` | echo each block into the timeline (first tagged with `cmid` for optimistic reconcile), then `PromptRequest`. On success push `TurnEnd`, then `Running` once native execution is also idle; Grok additionally queues a local `_x.ai/session/info` context refresh. On error (incl. subprocess death) push `TurnEnd` + `Crashed`. A live-but-silent turn is recovered by the idle prompt watchdog after 15 minutes of no turn progress (see *Turn liveness*). |
| `Cancel` | `CancelNotification` |
| `Permission { request_id, option_id }` | resolve the pending oneshot, push `PermissionResolved` |
| `SetConfigOption { config_id, value }` | A synthesized session-mode `mode` and Grok's `session_mode` → `SetSessionModeRequest`; Grok `model`/`reasoning_effort` → compatibility `session/set_model`; Grok `permission_mode` → `_x.ai/yolo_mode_changed`; otherwise typed `SetSessionConfigOptionRequest` (string ids and booleans), whose refreshed options are pushed back to the Hub |

**Prompt origin:** every Cowboy-echoed `user_message_chunk` carries a durable
`promptOrigin` object so the timeline can tell senders apart. The role stays
`user` because ACP only has that slot for a prompt; origin names who actually
sent it.

| `actor` | Known `source` values | Who sent it |
|---|---|---|
| `human` | `composer` | The person typed or attached it |
| `cowboy` | `auto-resume` (historical), `schedule` | Matrix issued the prompt (`__cont__`, `__wake__`, `__sched__`) |
| `agent` | `runtime`, `review` | The agent runtime injected it (a Grok `<system-reminder>`, or Grok Build's design-review writer follow-up) |

New senders add a `source` string under one of those three actors. They do not
invent a fourth actor. Historical continuation echoes retain `autoResumed: true`
so old transcripts keep the muted-note path.

Inbound ACP `user_message_chunk` events from the agent are classified the same
way. A Grok background-task reminder is stamped `actor: agent`,
`source: runtime`, `provider: grok`. Grok Build design-review writer
follow-ups (no reminder tags) are stamped `source: review` and never count
as a human question.
Grok also re-emits the accepted prompt as `user_message_chunk`. Matrix already
echoed that prompt (with `promptOrigin`), so the inbound copy is dropped.
`derive` hides the same replay in already-persisted logs: a `lifecycle: busy`
between the two copies would otherwise become a second user bubble.

**Historical continuation tagging:** a persisted `cmid` starting with the
retired `__cont__` prefix is `cowboy` / `auto-resume`. The UI renders it as a
resumed-turn note rather than a user bubble; Matrix no longer creates these
prompts.

## Turn liveness: activity-based idle recovery

An agent can stay **alive** yet never return a turn's prompt response — e.g. it
spawned a shell command that never exits (an unbounded `until …; do sleep; done`
poll loop) and the CLI blocks at turn-end waiting for that child, or a model
request hangs after the last thought with no further `session/update`.
`child.wait()` doesn't fire (the process lives), so `prompt().await` keeps
waiting and the session sits `Busy`.

A wall-clock timeout from turn *start* is the hazard: an earlier 5-minute
watchdog force-ended a real, actively-generating turn (the cancel yielded in
~11ms) because first token on a huge context can be silent that long, and
dropping the prompt future crashed the connection. The clock that is safe to
trust is **last agent-streamed turn progress**:

- **Dead subprocess → automatic.** `agent_main` races the connection against
  `child.wait()`. Process exit → `Crashed` (queue holds; a resend/open revives).
- **Live progress resets the clock.** Every `session/update` except usage,
  session-info, and available-commands snapshots counts, including Codex
  `terminal_output_delta` (live broadcast, omitted from the canonical
  transcript so an unbounded `tail -f` cannot evict history). A pending
  human permission is not a wedge. A silent open tool is: Grok
  `exit_plan_mode` stays `pending` until the host confirms, and reconnect
  `available_commands_update` frames must not reset the clock. A subagent's
  own updates count too: a parent waiting on a working child is not silent.
- **A wait the provider scheduled is not silence.** Claude's SDK answers a 429
  by sleeping until the limit resets, streaming nothing meanwhile. Matrix
  subscribes to its `api_error` frames, waits out a retry that lands inside the
  idle window, and ends a longer one immediately as a turn failure carrying the
  provider's own reason — model, limit and reset time. See
  [claude-stream-recovery.md](../claude-stream-recovery.md).
- **15 minutes of true silence → Cancel, then recycle.** The prompt watchdog
  (`src/acp.rs`) sends `session/cancel` and **keeps awaiting** the prompt future
  for 60s (agent-acp's cancel floor is ~30s). If the agent still will not yield,
  it SIGKILLs the session cgroup. The UI also surfaces silence after 5 minutes
  (`⏱ 已等待 Nm无响应` in `web/src/Transcript.tsx`) so the human can Stop
  earlier. The badge must not appear while a tool is open or terminal output is
  still arriving — last-item size alone would lie, because those deltas never
  become a render row.
- **Subtree containment stays.** Each agent still runs in its own cgroup
  (`Delegate=yes`, fail-open); teardown `cgroup.kill`s the whole subtree so a
  leaked, `setsid`-detached poll loop can't outlive the agent.

The real upstream fix still lives in the agent: don't write unbounded poll loops
(use a bounded `timeout` / max-iterations) so turns close on their own.

## Scheduled wakeups (`ScheduleWakeup`)

`ScheduleWakeup` is a built-in Claude Code `/loop` tool: the agent calls it to be
re-invoked at a future time (a loop iteration, a deferred self-check). In a
normal CLI the loop runtime fires it — but under ACP **cowboy is the runtime**,
and it used to ignore the tool, so the wakeup never fired: the deferred work
latched until the user's next message, which it then *consumed* (the user's real
message went unanswered). cowboy now honors it:

```mermaid
flowchart LR
    TC["ScheduleWakeup tool_call<br/>rawInput.{prompt,delaySeconds}"] -->|intercept| H["handle_session_notification"]
    H -->|arm + persist| SCH["scheduler task<br/>(one pending / session)"]
    SCH -->|fire at T| SUB["hub.submit(__wake__…)"]
    SUB --> TURN["own turn<br/>(idle→dispatch, busy→queue)"]
    style SCH fill:#eef2ff,stroke:#6366f1
    style TURN fill:#dcfce7,stroke:#16a34a
```

- **Not for Anthropic Providers** (`src/remote_runtime/wakeups.rs`): the Claude
  CLI wakes itself inside its worker, so the Controller arms nothing for it.
  One that an earlier release stored ends without a prompt.
- **Intercept** (`handle_session_notification`): the `ScheduleWakeup` `tool_call`
  is still pushed verbatim (timeline unchanged); the side effect is arming
  `crate::scheduler` with `{prompt, delaySeconds}`.
- **Scheduler** (`src/scheduler.rs`): one background task, one pending wakeup per
  session (latest wins — the `/loop` re-arms each turn), `sleep`-until-soonest.
- **Fire**: `hub.submit(…, "__wake__…")` — the wakeup runs as its OWN turn
  (idle → dispatch, busy → queue), so it never piggybacks on a user message
  (fixing the eats-the-turn symptom). The `__wake__` cmid flags the echo so the
  UI shows a "↻" self-fired turn, not a user bubble.
- **Persisted** (migration `0011_scheduled_wakeups`, `ON DELETE CASCADE`):
  upsert on arm, delete on fire; re-armed on startup with overdue ones firing
  immediately (catch-up), so a deploy/restart doesn't drop a pending wakeup.
- **Runaway guard**: a consecutive-fire cap (reset by any human turn) stops a
  self-re-arming loop from burning the token pool unattended.

## Accepted limitation

ACP is a lowest-common-denominator surface; native CLI features it can't express
are not exposed. cowboy mitigates (not eliminates) this by passing
provider-specific `session/update` variants through verbatim as `Event::Update`
and **not over-normalizing** what ACP already gives. Choosing ACP is choosing
this tradeoff deliberately.

## SDK and capability boundary

The crate is strict: it rejects unknown `sessionUpdate` variants rather than
passing them through. Matrix therefore upgrades the SDK deliberately and uses
typed stable variants where behavior depends on them. `usage_update` is mapped
directly to ephemeral session usage; it is not detected by serialized field
names or appended repeatedly to durable history.

A completed `compaction_update` that no `usage_update` accompanied since the
compaction began (its `in_progress`) leaves the last reading as history: the
Hub stamps it with `compacted_at_ms` (persisted in `sessions.last_usage`), the
Composer meter shows unknown ("Compacted · updates after the next reply") and
neither idle hibernation nor context renewal reads it, until the agent's next
live `usage_update` replaces the reading. A worker's counter-only reconnect
snapshot does not. Codex reports the recomputed context before the completion
and Claude Code the retained tokens at its boundary, so only a Provider that
reports nothing (Antigravity's `/compact`) shows the unknown state. No usage
probe runs for it: every way to ask `agy` would be another prompt.

SDK 2's JSON-RPC request cancellation is enabled for permission waits and the
stdio bridge's long-running prompts. Experimental session fork, ACP protocol
v2, and native MCP-over-ACP remain off the production path until their schemas
stabilize and Matrix has an explicit ownership model for forked sessions and
client-provided MCP lifetimes.
