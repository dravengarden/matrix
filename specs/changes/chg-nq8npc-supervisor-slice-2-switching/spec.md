# Supervisor Slice 2: actor-owned provider switching and shared Claude start spacing

Parent architecture: `chg-vhhvwz` (General optional session Supervisor and
automatic provider switching), `chg-n24pzc` (Run Matrix on actors and retire the
legacy Hub), `chg-y04py9` (Session agents and session-owned work), `chg-0hf36e`
(Phase S3), `chg-zvd8v2` (Actor ABI v1).

## Context

Slice 1 shipped live on Workshop (`ba94808cc`): `supervisor:<session_id>` observes
opted-in Hub sessions one way and emits read-only suggestions and deduplicated
outage notifications, moving zero sessions. Two foundations now exist on `main`:

- **Stage 1/2 actor and session rules:** `RustActor` slots run pure Rust actors
  inside `home.sqlite3` without `workerd`
  (`components/server-runtime/src/actor_runtime/rust_actor.rs`), committing
  state, outgoing K1 messages, wakes, K2 effects and `CoreRows` atomically
  through `HomeWriter`. Pure session queue, flight, request and stop rules live
  in `components/session-rules/src/{flight,queue,request,stop}.rs`.
- **S1 recoverable agent advance & Claude 15 s recovery spacing:** Machines at
  `DIRECT_ERA_FENCE_PROTOCOL_VERSION` support idempotent, journalled
  `AdvanceSessionAgent` and `AbortSessionAgentAdvance` (`req-sg1a07`,
  `src/remote_runtime/session_agent_advance.rs`). Recovering or released named
  Claude accounts already space their first session starts **15 s apart**
  through a single per-account clock (`GAP = 15 s`) checked at both dispatch
  and transport (`components/server-accounts/src/server/provider_accounts/controls/{claude_pace.rs,claude.rs}`,
  `src/remote_runtime/account_gate.rs`).

This specification defines **Slice 2** — real, actor-owned automatic provider
switching on top of Stage 7 (`session:<id>` Rust actors), together with the
exact Rust safety and shared-spacing contract required when same-Machine Studio
Claude switches activate in Slice 3a (after Stage 4 and Stage 8) and the
placement of cross-Machine Studio moves (**Slice 3b**) in the delivery order. **No
product code ships in this change.**

### What the Owner Gets and When (Live Fleet Coverage)

Read-only snapshot of live non-system, non-closing owner sessions on Workshop
(`2026-12-22`, via `matrix.sessions.list`, `n = 1,186`; note `sessions.list`
does not separate trashed or managed-child flags, so opted-in-eligible sessions
are a strict subset with the same provider × runtime-Machine distribution):

| Provider | Runtime `workshop` | Runtime `attic` | Runtime `studio` | Total |
| --- | ---: | ---: | ---: | ---: |
| `codex` | 581 | 92 | 60 | **733** (61.8%) |
| `claude-code` | 0 | 0 | 209 *(150 exec workshop, 57 exec attic, 2 local)* | **209** (17.6%) |
| `antigravity` | 122 | 26 | 53 | **201** (16.9%) |
| `matrix-pi-gemini` | 2 | 1 | 15 | **18** (1.5%) |
| `matrix-pi-openai` | 6 | 0 | 6 | **12** (1.0%) |
| `matrix-pi-anthropic` | 0 | 0 | 7 | **7** (0.6%) |
| `matrix-pi-deepseek` | 3 | 0 | 0 | **3** (0.3%) |
| `deepseek-harness` | 2 | 0 | 0 | **2** (0.2%) |
| `claude-deepseek` | 1 | 0 | 0 | **1** (0.1%) |
| **Total by runtime Machine** | **717** (60.5%) | **119** (10.0%) | **350** (29.5%) | **1,186** (100%) |

**Plain delivery order and exact coverage per slice:**

1. **Slice 1 (live today):** Observation only (`Suggest` + deduplicated
   `EscalateOnce`); moves `0` sessions.
2. **Slice 2 (after Stage 7 + S2 + R0/R1 — non-Anthropic same-Machine):**
   Switches **970 / 1,186 (81.8%)** sessions (`717` on `workshop`, `119` on
   `attic`, `134` on `studio`) among non-Anthropic providers on their current
   Machine (for example `codex ↔ antigravity ↔ deepseek/pi`). **Does NOT**
   switch any of the `209` `claude-code` sessions away from Claude, and **does
   NOT** switch any session into Studio Claude.
3. **Slice 3a (after Stage 4 + Stage 8 + R2 — same-Machine Studio `claude-code`):**
   Adds same-Machine switching on `studio` under `C1`–`C10` and shared 15 s
   spacing:
   - **Outbound from Claude:** covers all **209 / 1,186 (17.6%)** Studio
     `claude-code` sessions moving to another provider already running on `studio`
     (`codex`, `antigravity`, `matrix-pi-{gemini,openai}`), preserving their
     existing split-execution keeper (`req-sg1a08`).
   - **Inbound into Studio Claude:** covers **ONLY the 134 / 1,186 (11.3%)**
     non-Anthropic sessions whose runtime is *already* on `studio` (`60` `codex`,
     `53` `antigravity`, `15` `matrix-pi-gemini`, `6` `matrix-pi-openai`).
   - **Explicit gap in Slice 3a:** **A session whose runtime is on Workshop (`717`)
     or Attic (`119`) — `836 / 970` (86.2%) of all non-Anthropic sessions —
     CANNOT switch into Studio `claude-code` in Slice 3a**, because reaching Studio
     Claude requires moving the runtime Machine to `studio` (**Slice 3b**). The
     `7` `matrix-pi-anthropic` sessions on `studio` remain outside Slice 3a.
4. **Slice 3b (directly after Slice 3a, before Slices 4–5 — cross-Machine
   runtime move `workshop`/`attic` ↔ `studio`):** Required to deliver the owner's
   explicit goal of using Studio Claude as an automatic target for Workshop and Attic
   sessions. Unlocks inbound Studio `claude-code` switching (and switch-back) for
   all **836** Workshop/Attic non-Anthropic sessions (`717` `workshop` + `119`
   `attic`), raising inbound-to-Claude coverage from `134` to **970 / 1,186**
   (100% of non-Anthropic sessions) and total bidirectional coverage to
   **1,179 / 1,186 (99.4%)**.
   - **Owner:** Supervisor & Session-Agents track (`session:<id>` Rust actor
     coordinating source and destination Machine brokers via
     `src/remote_runtime/session_agent_advance.rs` and
     `components/machine/src/machine_broker/session_agents.rs`).
   - **Prerequisites:** (a) Slice 3a green through R3b (`C1`–`C10` + shared
     15 s `claude_pace` proven on Studio); (b) a dedicated Slice 3b architecture
     spec amending `chg-y04py9`'s same-Machine rule and `req-sg1a07` /
     `req-sg1a08` with: colocated-to-split keeper handoff on Workshop/Attic so the
     workspace stays on `exec=workshop|attic` while runtime moves to `rt=studio`
     (matching the `207/209` existing split Studio `claude-code` topology),
     dual-Machine durable retirement tombstones proving the source Machine
     stopped before Studio admits agent `N+1`, and split-brain partition fault
     injection; (c) if Studio needs a broker-protocol update for cross-Machine
     admission, that Studio release goes **alone** after passing Stage 4's
     byte-identical `PassthroughBaseline` check (`chg-n24pzc` §Claude accounts).
5. **Slices 4–5 (after Slice 3b):** Missing completion evidence / unhandled
   work (`Slice 4`), then behaviour study and delegated-child L2 (`Slice 5`).

## Options & Trade-offs

| Decision | Chosen | Alternative & Why Rejected |
| --- | --- | --- |
| **Switch transaction owner** | **`session:<id>` Rust actor** owns the switch state machine, reservation fence, K2 effects, ledger commit and bound-prompt dispatch; `supervisor:<session_id>` Pack only proposes `RequestAdvance`. | **Option B: `supervisor:<session_id>` Pack drives Machine advance directly.** Rejected: splits mutable authority across two actors, lets a queue edit, Clear, Trash or owner Stop race with an in-flight switch, and makes switch recovery depend on `workerd`. **Option C: Separate `switch:<id>` coordinator actor.** Rejected: requires a two-actor reservation protocol for single-session work that `session:<id>` already serializes in one lane. |
| **Hub interoperability** | **Actor-owned sessions only (Stage 7+ / Stage 8 for Claude).** Pre-Stage 7 Hub sessions stay Slice 1 observation-only (`hub_owned_session_unsupported`). | **Dual-write Hub command bridge.** Rejected: reintroduces two-database commit races between the legacy main Store and `home.sqlite3`, violating `chg-n24pzc` and `chg-vhhvwz` Invariant 6. |
| **Claude start spacing** | **Single shared `claude_pace::Pace` clock (`GAP = 15 s`)** covering released holds, outages/restarts, AND switched-in sessions at both `dispatch` and `transport`, layered beneath Supervisor's stricter `C3`/`C5` admission rules. | **Separate switch-only timer in `AccountSwitchGate`.** Rejected: a recovering session starting at `t = 0 s` and a switched session starting at `t = 2 s` would still collide into a burst on the same Claude account. |
| **Post-`MachineAdvanced` cancellation** | **Forward settlement with auto-dispatch suppressed** (`Committed`, target stopped, bound prompt intact in queue). | **Automatic backward `AdvanceSessionAgent` rollback.** Rejected: adds a second Machine mutation under failure/revocation, risks split-brain journals and violates `req-sg1a07`'s monotonic forward recovery. |

## Decision & Invariants

### 1. Ownership Boundaries: Which Actor Owns What

| Component | Runtime & Location | Exact Ownership | Explicitly Forbidden |
| --- | --- | --- | --- |
| **`session:<id>`** | Rust `RustActor` (`COMPONENT = "session"`, `PREFIX = "session:"`, Stage 7) in `home.sqlite3` | **Sole switch owner:** durable `active_switch: Option<SwitchPlan>`, `session_agents` & active projection, queue & bound prompt identity, `flight` & `stop` rules, S3 work leases, immutable `rust_floor`, consumed causal `action_id` receipts, root-work `visited_accounts_by_custody_family` & `refused_work_ids`, anti-flap counters/cooldowns, `Gate::switching` fence, all K2 switch/dispatch effects, and atomic `CoreRows` commit. | Never delegates commit authority to a Pack; never calls `workerd` synchronously; never bypasses `AccountSwitchGate` or `claude_pace`. |
| **`supervisor:<session_id>`** | TypeScript Pack (`session-supervisor`, shared `workerd` pool) | **Advisory policy proposer only:** receives one-way `FactsChanged` + `matrix.wake`, runs pure exhaustive L1 `strategy.ts` (and optional single-slot K2 `supervisor.strategy_eval` on `escalate_l3`), emits `Suggest`, `EscalateOnce`, or K1 `InterventionRequested(RequestAdvance)` with `expected_facts`. | Never mutates `session:<id>`, `session_agents`, queue, transcript, `AccountSwitchGate`, `claude_pace`, credentials, workers or Machines. A dead/crashed/missing Pack produces **zero** actions. |
| **`AccountSwitchGate` + `claude_pace::Pace`** | Rust Core account/quota domain (`components/server-accounts/src/server/provider_accounts/controls/`, `src/remote_runtime/account_gate.rs`; moves in Stage 10 without contract change) | **Single cross-session arbiter:** canonical `outage_id` reconciliation, per-account fair FIFO wait queue, short-lived `SwitchReservation` slots, cached usage freshness/headroom & `≤ 1` Claude auto-switch per fresh observation (`C5`), clear-hold vs weak auto-pause (`C4`), global anti-rotation verification, and the **shared 15 s `claude_pace::Pace` start clock** (`dispatch` + `transport`). | Never prompts any provider, never refreshes collector usage on admission, never allows a Pack to allocate or release slots directly. |
| **Process supervisor & Machine broker** | Rust Core + Machine (`src/remote_runtime/`, `components/machine/src/machine_broker/session_agents.rs`) | **Layer 1 execution substrate:** enforces `req-sg1a02` (`agent_no` frame fencing), `req-sg1a07` / `req-dx7e2a` / `req-dx7e2b` (Rule A worker-tree exit proof, durable Machine advance journal, abort tombstones), `req-sg1a08` (placement retention / colocated attestation), and `account_gate::admits` transport gate. | Never chooses a replacement provider/account and never retries an uncertain prompt. |

**Scope boundary across slices:**
- **Slice 2 (non-Anthropic only, Stage 7):** Activates `RequestAdvance` strictly
  for owner-interactive sessions owned by `session:<id>` across admitted
  non-Anthropic vendors (`codex`, Service-admitted `named_only` `antigravity`,
  owner-listed `deepseek-harness` / `matrix-pi-{deepseek,openai,gemini}`), on
  the session's existing Machine (`session.machine_id`), single-slot FIFO. All
  Anthropic providers are excluded at L0.
- **Slice 3a (same-Machine Studio `claude-code`, Stage 8 + Stage 4):** Enables
  `sessions.supervisor_claude_switch_enabled` strictly when
  `session.machine_id` is already the pinned Studio Machine, under `C1`–`C10` and
  the shared 15 s `claude_pace::Pace` contract below.
- **Slice 3b (cross-Machine `workshop`/`attic` ↔ `studio`, directly after Slice 3a):**
  Owned by the Supervisor & Session-Agents track (see [What the Owner Gets and
  When](#what-the-owner-gets-and-when-live-fleet-coverage) above for
  prerequisites and fleet coverage); delivers Studio Claude as an automatic target
  for the `836` Workshop/Attic non-Anthropic sessions via its own cross-Machine
  handoff spec and fault-injection gate.

### 2. Integration with the Stage 7 `session:<id>` Rust Actor

`session:<id>` runs inside `ActorRuntimeHost::with_rust_actor`
(`components/server-runtime/src/actor_runtime/rust_actor.rs`) on its serialized
per-actor lane (`lanes.rs`), consuming both explicit `ActorInput::Command` and
ledger-delivered `ActorInput::Delivered::{Message, Wake, Effect, Undelivered}`.

1. **Pure session-rules fence (`components/session-rules`):**
   - `queue::Gate` (`queue.rs:14-46`) carries a durable `switching: bool` flag
     derived from `active_switch.is_some()`. While `switching == true`,
     `Gate::ready` returns `false`, stopping all automatic drains, retries,
     notice wakes, and direct sends without dropping incoming user messages
     (new owner prompts queue behind the bound head).
   - Dormancy precondition reuses the exact `session-rules` predicates:
     `flight::State::free()` (`!taken && pending.is_none() && turn.is_none()`),
     `!gate.delivery_hold`, `!gate.trashed`, `!gate.clearing`,
     `!gate.fork_staging`, `stop::State.failed == false`, `queue::Editing::Nothing`,
     zero open `MayHaveSent` / `AbandonedUnknown` prompt effects, and zero
     blocking S3 `session_work` / `library` reservations.
2. **Core transcript inbox & atomic `CoreRows` commit:**
   - Worker events (`TurnEnded`, `StatusChanged`, `Undelivered`, `Permission`,
     `WorkerStopped`) arrive in cursor order through Stage 6's Core transcript
     inbox and advance `flight` / `stop` state inside `session:<id>` turns.
   - At handover commit (Step 6), `session:<id>` emits `Decision.rows`
     (`CoreRows`) to update `session_agents`, the active agent projection, the
     `agent_switched` non-destructive boundary marker (`req-sg1a09`), and the
     immutable `SwitchReceipt` in the **same single SQLite commit** as the
     actor's new `State`. No write-behind flush gap exists between the actor and
     the transcript or agent projection.
   - `session:<id>` stays under its 64 KiB actor-state budget (`chg-n24pzc`):
     the Turn-0 handover digest (≤ 10 KiB) is stored as a content-addressed
     ledger `Object` referenced by digest, not inlined in actor state.
3. **Deterministic K2 effects owned by `session:<id>`:** Every effect uses a
   restart-stable `effect_id = sha256(home_id, session_incarnation, action_id,
   step_name)` (never `home_epoch`, never a random UUID) and runs through
   `ActorRuntimeHost` (`effects.rs`, `scheduler.rs`):

| Effect `kind` | K2 Class & `sends_prompt()` | Purpose & Crash Reconciliation |
| --- | --- | --- |
| `session.hibernate_worker` | Class 2 (`Authoritative`), `false` | Stops an idle live source worker cleanly and obtains Rule A exit proof (`tree_exited && stops_settled && admission_released`). Reconcile checks Machine worker-exit journal / live worker snapshot. |
| `session.prepare_target` | Class 2 (`Authoritative`), `false` | Checks target `ProviderBehaviorContract`, split-binding compatibility (`retain_split_binding`), colocated attestation (`attest_existing_colocated` for Antigravity, idempotent per `req-sg1a08`), Studio `PassthroughBaseline`, and Machine protocol `≥ DIRECT_ERA_FENCE_PROTOCOL_VERSION`. Sends **0 provider requests**. |
| `session.advance_agent` | Class 2 (`Authoritative`), `false` | Sends S1 `MachineCommand::AdvanceSessionAgent { session_id, operation_id, from, to }`. Machine journal guarantees exact-replay idempotency (`Outcome::Advanced` / `AlreadyAdvanced`) and distinct `pre_effect: true` refusals (`req-sg1a07`). Reconcile replays exact `operation_id` (or switches to `session.abort_advance` if abort was requested); a read-only query is **never** abort authority. |
| `session.abort_advance` | Class 2 (`Authoritative`), `false` | Sends S1 `MachineCommand::AbortSessionAgentAdvance { session_id, operation_id }`. Machine writes a permanent abort tombstone (`Outcome::Aborted`) or returns `Outcome::AlreadyAdvanced { receipt }` if the advance already committed on the Machine. |
| `session.dispatch_bound_prompt` | Class 3 (`Unverifiable`), **`true`** | The **ordinary Stage 7 prompt-send effect** for the bound owner prompt `Q` (with `Q.cmid` and local Turn-0 digest Object). Commits `MayHaveSent` atomically before touching `RemoteRuntime` (`effects.rs:193-199`), passes `account_gate::admits` (`claude::send_gate`), and **never retries** after `WorkerLost` (`scheduler.rs:208-221`). |

### 3. Exact Order: Hold → Choice → Recheck → Handover → Rollback

Every switch follows one linear, monotonic state machine in
`session:<id>.state.active_switch`:

```text
None ─(Recheck #1 + Reserve)─▶ Planned ─(Prepare + Exit + Recheck #2)─▶ StopRequested
                                  │                                         │     │
                        (abort/fail before send)             (cancel/fail)  │     │ (Outcome::Advanced)
                                  ▼                                         ▼     ▼
                               Aborted ◀────(Outcome::Aborted)──── AbortRequested │
                                                                            │     │
                                                  (Outcome::AlreadyAdvanced)└────▶│
                                                                                  ▼
                                                                           MachineAdvanced
                                                                                  │
                                                           (Local Digest + Atomic CoreRows Commit)
                                                                                  ▼
                                                                              Committed
                                                                        ┌─────────┴─────────┐
                                                 (cancel/revoke/held)   ▼                   ▼ (Recheck #3 + Pace)
                                                                     Parked            Dispatched (Class 3)
```

1. **Step 1 — Hold (Source Outage & Dormancy):** Rust Core records a confirmed
   quota/account hold on the source account/group and assigns one canonical
   `outage_id` (`(owner, custody_family, account_id, normalized_quota_group,
   reset_bucket_epoch)`). The owner's head queue item `Q` (`queue_item_id`,
   `content_digest`, `cmid`, `queue_rev`, `origin == Owner`, `not_dispatched`)
   remains parked with 0 frames sent. Once `session:<id>` is dormant
   (`flight.free()`, no blocking S3 work), it emits `FactsChanged` to
   `supervisor:<session_id>` with `expected_facts` and the L0-filtered
   candidate list.
2. **Step 2 — Choice (`supervisor:<session_id>`):** The Pack evaluates L1
   `strategy.ts` (and on `escalate_l3`, one anonymized facts-only K2
   `supervisor.strategy_eval` validated strictly by `top-arbiter.ts`). If the
   result is `switch(target_agent_id, target_agent_revision)`, the Pack sends K1
   `InterventionRequested(RequestAdvance { action_id, case_id, expected_facts,
   target_agent_id, target_agent_revision, decision_receipt })` to `session:<id>`.
   Wait/pause/error paths emit no `RequestAdvance`.
3. **Step 3 — Recheck #1 & Reservation (`None → Planned`):** Inside its
   serialized Rust lane, `session:<id>` checks, in strict order:
   - **Idempotency:** `action_id` already in `consumed_action_ids` → return
     cached receipt (no-op).
   - **Staleness:** All fields of `expected_facts` (`incarnation`, `owner_gen`,
     `clear_gen`, `active_agent_no`, `session_rev`, `queue_rev`,
     `queue_item_id`, `content_digest`, `cmid`, `outage_id`,
     `source_cause_epoch`, `account_control_rev`, `grant_rev`) match current
     state; any mismatch returns `Disposition::Stale` without burning budgets.
   - **L0 Authority & Safety:** Global kill switch on, session opted in, not
     Pinned/Trashed/Closing, owner-interactive session kind (`req-sa4k01`),
     explicit owner grant (`switch_agents` + target `agent_initiated_use`),
     exact `(target_agent_id, target_agent_revision)` active, `target_tier >=
     rust_floor`, global anti-rotation (`visited_accounts_by_custody_family`
     forbids direct and multi-hop same-custody rotation; Switch Back requires
     same `account_id`, `min_stay`, `pair_cooldown ≥ 30 m` and `reset_A <
     observed_at_ms <= now_ms`), root work not in `refused_work_ids`, anti-flap
     caps (`3/30 m`, `5/2 h`, root work `1/cause`, `2/10 m`, `3` total),
     same-Machine placement (`target.machine_id == session.machine_id`),
     Machine protocol `≥ DIRECT_ERA_FENCE_PROTOCOL_VERSION`, and Studio/Claude
     rules (`C1`–`C10` in Slice 3a; all Anthropic rejected in Slice 2).
   - **Live Source & Dormancy:** Source `outage_id` / `source_cause_epoch` is
     **still active** (if recovered, refuse `source_recovered` and let normal
     dispatch run on `from`); `Q` is still head, unedited, `origin == Owner`,
     undispatched; `flight.free()` and S3 `session_work` clear.
   - **Cross-Session Admission (`AccountSwitchGate`):** Acquire one
     `SwitchReservation` checking FIFO queue order, target `AccountState::Ok`,
     unheld group, no weak auto-pause (`C4`), fresh cached headroom (`C5` for
     Claude: `5h ≤ 75%`, `7d ≤ 80%`, age `≤ 10 m`, `≤ 1` auto-switch per fresh
     observation; `0` extra polls), concurrency cap, and for Claude the **60 s
     quiet window, `≤ 6/60 m`, `≤ 20/24 h`, `≥ 60 s` auto-switch spacing, AND
     shared 15 s `claude_pace::Pace` clock**. If waiting for spacing/FIFO,
     refuse `queued_for_pacing(next_eligible_at_ms)` and schedule 1 `matrix.wake`
     (no `Planned` state committed yet).
   - **Commit `Planned`:** Atomically persist `active_switch = SwitchPlan {
     phase: Planned, ... }`, set `Gate::switching = true`, and emit
     `session.prepare_target` plus `session.hibernate_worker` (if a worker
     process is running for `from`).
4. **Step 4 — Recheck #2 & Machine Advance (`Planned → StopRequested` or
   `Planned → Aborted`):** When `prepare_target` and (if emitted)
   `hibernate_worker` succeed with Rule A exit proof, `session:<id>` re-runs
   **Recheck #2** before touching the Machine's advance journal:
   - Source `outage_id` / `source_cause_epoch` STILL active;
   - `Q` STILL queue head with unchanged `(queue_item_id, content_digest, cmid)`
     and `queue::Editing::Nothing`;
   - No owner Cancel, Stop, Pin, Off, Clear, or Trash/library reservation;
   - `SwitchReservation` STILL valid, target STILL `AccountState::Ok` + unheld
     + unpaused + matching account generation (not revoked), Machine STILL
     connected at `≥ DIRECT_ERA_FENCE_PROTOCOL_VERSION`.
   - **Any failure here → clean rollback (`Planned → Aborted`):** Release
     `SwitchReservation`, clear `Gate::switching`, return `Outcome(not_applied)`,
     **0 `AdvanceSessionAgent` frames sent**.
   - **All checks pass → commit `StopRequested`:** Emit K2 Class 2
     `session.advance_agent` with deterministic `operation_id = action_id`.
5. **Step 5 — Point-of-No-Return Resolution (`StopRequested` ↔
   `AbortRequested` → `MachineAdvanced` | `Aborted`):**
   - If Cancel, Stop, Pin, Off, queue-head edit, source recovery, or target
     hold/revocation arrives during `StopRequested`, `session:<id>` sets
     `abort_requested = true`, transitions `StopRequested → AbortRequested`, and
     emits K2 Class 2 `session.abort_advance`.
   - Machine replies authoritatively from its durable advance journal
     (`req-sg1a07`):
     - `Outcome::Refused { pre_effect: true }` (during `StopRequested`) →
       transition to `AbortRequested` and obtain durable abort tombstone.
     - `Outcome::Aborted` (during `AbortRequested`) → commit **`Aborted`**,
       release `SwitchReservation`, clear `Gate::switching`, leave `from` active
       and `Q` untouched at queue head.
     - `Outcome::Advanced { receipt }` or `Outcome::AlreadyAdvanced { receipt }`
       (in **either** `StopRequested` or `AbortRequested`) → the advance crossed
       the irreversible boundary; transition to **`MachineAdvanced { receipt,
       dispatch_after_commit: !cancelled_or_revoked }`**.
6. **Step 6 — Handover Commit (`MachineAdvanced → Committed`):** `session:<id>`
   builds the Turn-0 handover digest locally from `home.sqlite3` transcript rows
   (≤ 10 KiB, stored as a CAS `Object`, strictly omitting refused turns and
   partial replies per `C8`, **0 bytes to source or target provider**), and
   commits atomically (`Decision.state` + `Decision.rows`):
   - Retire `from` agent with `receipt.from_exit`; activate `to` agent and
     update `sessions` projection columns;
   - Append `agent_switched` boundary marker (`req-sg1a09`) and immutable
     `SwitchReceipt`;
   - Record `to` in `visited_accounts_by_custody_family`, increment Rust switch
     counters and cooldowns, clear agent-scoped runtime/config/experiment caches
     (**explicitly preserving** the session-durable post-Batch 4 crashed-Claude
     single automatic-start counter — `agent_switched` and Switch Back never
     reset it), and mark `action_id` consumed;
   - **If `to` is a Claude account:** call `claude_pace.enroll_switched(
     target_account_id, session_id, now_ms)` on BOTH `paces.dispatch` and
     `paces.transport` **before** clearing `Gate::switching`;
   - Transition `active_switch` to **`Committed`**.
7. **Step 7 — Recheck #3 & Single Bound-Prompt Dispatch (`Committed →
   Dispatched | Parked`):**
   - If `dispatch_after_commit == false` (cancel, Pin, Off, Clear, source
     recovery, or target hold/revocation occurred after `MachineAdvanced`),
     **park without dispatch**: clear `active_switch` and `Gate::switching`,
     release `SwitchReservation`, leave `to` active and stopped with `Q` intact
     at queue head, and notify the owner.
   - Otherwise re-check `Q` at queue head (matching `queue_item_id`,
     `content_digest`, `cmid`), `flight.free()`, target account generation, and
     `controls::handoff_refusal` (including **`claude::start_wait(..., true)`**
     for Claude).
   - If `claude_pace` returns `After(wait)` or target is temporarily held: do
     **NOT** roll back `to`; clear `Gate::switching`, keep `Q` parked at queue
     head on `to`, release `SwitchReservation` on hold (or arm `wake_after(wait)`
     for `claude_pace`), and let normal single-prompt retry take its paced turn.
   - When admitted: commit `flight::Command::Dispatch` for `Q` (with the Turn-0
     digest Object attached to this first turn) and emit the **ordinary Stage 7
     K2 Class 3 effect `session.dispatch_bound_prompt`** carrying `Q.cmid`.
   - Core commits `MayHaveSent` before calling `account_gate::admits`
     (`claude::send_gate`) and writing the wire frame. Pre-send `NotApplied`
     runs `flight::Command::Return` (restoring `Q` to queue head); worker
     receipt runs `flight::Command::HandedOver` and clears `active_switch`;
     `WorkerLost` after `MayHaveSent` settles to `Outcome::Unknown` (fenced,
     never resent).
8. **Step 8 — Rollback Semantics Summary:**
   - **Pre-`MachineAdvanced` (`Planned`, `StopRequested` with `pre_effect: true`,
     `AbortRequested` → `Aborted`):** True zero-effect rollback to `from`, `Q`
     untouched, 0 target launches.
   - **Post-`MachineAdvanced`:** Forward-settle only (`Committed` + `Parked` if
     cancelled/revoked); never silently revert `session_agents` against a
     committed Machine journal.
   - **Post-commit Switch Back:** Always a new forward switch (default manual
     UI chip; optional once-only auto-return) obeying `min_stay`,
     `pair_cooldown ≥ 30 m`, `reset_A < observed_at_ms <= now_ms`, and every
     L0 / `C1`–`C10` gate.

### 4. Crash Matrix: Crash Between Any Two Steps

| Crash Window | Durable State (`home.sqlite3` + Machine Journal) | Deterministic Recovery on Restart / Reconnect | Prompt & Claude Safety Proof |
| --- | --- | --- | --- |
| **C-0: Inside `supervisor:<id>` (L1 or L3 `strategy_eval`, before `InterventionRequested`)** | `session:<id>` has `active_switch = None`; any in-flight L3 K2 effect is `WorkerLost` → `Abandoned` (0 retries). | `session:<id>` runs normally as if Supervisor off; Pack re-evaluates on next `FactsChanged` or bounded `Wake`. | 0 mutations; 0 provider frames. |
| **C-1: After `InterventionRequested` queued in ledger, before `session:<id>` turn** | Ledger delivery queue holds message; `session:<id>` untouched. | Queue delivers once; Step 3 checks full `expected_facts` and live source hold (stale plans drop with 0 budget burn). | 0 stale switches. |
| **C-2: After `AccountSwitchGate` grants in-memory `SwitchReservation`, before `Planned` commit** | `session:<id>` has `active_switch = None`; reservation disappears on restart (or expires at TTL). | Next observation starts cleanly from Step 1; leaked slot reaped automatically. | 0 Machine commands; 0 Claude starts. |
| **C-3: After `Planned` committed, before `prepare_target` / `hibernate_worker` sent** | `active_switch.phase = Planned`; `Gate::switching = true`; K2 effects unsent. | Boot restores `Gate::switching = true` and rehydrates reservation; K2 runs prepare/hibernate, then Recheck #2 aborts to `Aborted` if source recovered, TTL expired, or owner cancelled. | Still pre-advance; 0 `AdvanceSessionAgent` frames. |
| **C-4: During `session.hibernate_worker` or `session.prepare_target` (sent, unsettled)** | `active_switch.phase = Planned`; K2 Class 2 effect marked `WorkerLost`. | K2 Class 2 `reconcile()` checks Machine worker exit proof / colocated attestation idempotently (`req-sg1a08`); Recheck #2 still gates advance. | 0 provider frames; still abortable. |
| **C-5: After `StopRequested` committed, BEFORE Machine receives `AdvanceSessionAgent`** | `active_switch.phase = StopRequested`; Machine has no advance journal for `operation_id`. | On reconnect, K2 Class 2 sends exact `operation_id` if still valid, OR transitions to `AbortRequested` and sends `AbortSessionAgentAdvance` → Machine writes permanent abort tombstone and replies `Aborted`. | Never aborts from read-only query (`req-sg1a07`); tombstone fences late frames. |
| **C-6: AFTER Machine journals `AdvanceSessionAgent` (`Advanced`), BEFORE Controller stores receipt** | Machine journal records `to` for `operation_id`; Controller still in `StopRequested` or `AbortRequested`. | K2 Class 2 replays exact `operation_id` (or `AbortSessionAgentAdvance`); Machine idempotently replies `Outcome::AlreadyAdvanced { receipt }` → Controller advances to `MachineAdvanced` and commits Step 6 forward. | Zero split-brain; Machine journal is single point-of-no-return truth. |
| **C-7: AFTER `MachineAdvanced { receipt }` persisted, BEFORE Step 6 `CoreRows` commit** | `active_switch.phase = MachineAdvanced { receipt }`; `session_agents` still on `from`; `Gate::switching = true`. | Recovery replays Step 6 directly from stored `receipt`: computes local digest, atomically commits `session_agents` + `agent_switched` marker + `visited_accounts` + `claude_pace` enrollment + `Committed`. | 0 Machine RPCs; 0 provider bytes; `agent_switched` written once. |
| **C-8: AFTER Step 6 `Committed`, BEFORE `session.dispatch_bound_prompt` commits `MayHaveSent`** | `session_agents` on `to`; `agent_switched` committed; `Q` at queue head (`flight.free()`, unsent). On Controller restart `claude_pace.begin(now_ms)` sets `account.last = started`. | Recovery finds `Q` unsent on `to`, re-enrolls `Q`'s session in `claude_pace` if Claude, runs Recheck #3 (`handoff_refusal` + `claude::start_wait` ≥ 15 s post-boot gap), and dispatches once when admitted (or parks if held/cancelled). | 0 duplicate prompt; restart automatically enforces ≥ 15 s spacing. |
| **C-9: AFTER `session.dispatch_bound_prompt` commits `MayHaveSent`, BEFORE worker receipt** | K2 Class 3 effect has `sent = true`, `execution = WorkerLost`; `flight.pending = Some(epoch)`. | K2 Class 3 **never retries** (`scheduler.rs:208-221`, `req-hs7a03`): settles `Abandoned` → `Outcome::Unknown`; `session:<id>` marks `Q` uncertain (`queue::uncertain`), fences auto-drain and auto-switch, notifies owner. | **Zero duplicate send** across any crash or disconnect. |
| **C-10: During `AbortRequested` (after sending `AbortSessionAgentAdvance`, before receipt)** | `active_switch.phase = AbortRequested`; Machine either wrote abort tombstone or had already advanced. | K2 Class 2 replays `AbortSessionAgentAdvance` with exact `operation_id`; Machine deterministically returns `Aborted` (rollback) or `AlreadyAdvanced { receipt }` (forward-settle with `dispatch_after_commit = false`). | Always reaches a terminal phase; never stranded. |
| **C-11: `workerd` Pack crashes, stalls or is undeployed at ANY step** | `session:<id>` is a Rust `RustActor` with no `workerd` dependency; `active_switch` and all K2 effects live in `home.sqlite3`. | In-flight switch completes or aborts cleanly in Rust; idle opted-in sessions run identically to Supervisor off. | Zero-impact Pack failure (`req-ap5w01`). |

### 5. Mechanical Proof of the Three Hard Claude Invariants

All three guarantees are enforced in Rust Core (`session:<id>`,
`AccountSwitchGate`, `claude_pace`, `effects.rs`/`scheduler.rs`,
`account_gate.rs`) — a faulty Pack, hostile L3 reply, or crash cannot break
them.

1. **Why it can never raise the number of Claude starts:**
   - **Bound existing owner prompt only (`C2`, `C9`):** `RequestAdvance` binds
     one pre-existing owner-authored prompt `Q` already waiting in the queue.
     Supervisor never creates prompts, probes, warm-ups, keepalives, or
     `RequestFollowUp` on Claude.
   - **No speculative worker start:** `Planned`, `prepare_target`,
     `AdvanceSessionAgent`, and `Committed` launch **zero** Claude workers. A
     worker starts only at Step 7 if `Q` still passes Recheck #3,
     `handoff_refusal`, `AccountSwitchGate`, and `claude_pace`.
   - **Unchanged concurrency & zero extra polls (`C3`, `C5`):** Every switched
     session passes the same per-account concurrency ceiling and Machine
     `session_maintenance::admit` slot check as manual sessions, reads only
     already-cached usage snapshots (0 extra polls), and obeys **≤ 1**
     auto-inbound switch per fresh observation, **≤ 6/60 m**, **≤ 20/24 h**,
     and the shared 15 s `claude_pace` clock.
   - **Zero outbound Claude traffic (`C7`) & zero rotation (`C6`):** Switching
     away from Claude requires confirmed dormancy (`flight.free()`) and uses a
     local `home.sqlite3` digest (0 Anthropic RPCs); `visited_accounts_by_custody_family`
     forbids `Claude A → Claude B` and `Claude A → X → Claude B`.
   - **Preserves post-Batch 4 crashed-Claude single automatic-start limit:**
     After Batch 4, a crashed `claude-code` session gets at most **one**
     automatic start attempt shared across wakeup, scheduled draft, and notice.
     A Supervisor switch into or back to Claude **never resets** that counter
     (the counter is session-durable, excluded from Step 6's agent-scoped cache
     reset, and cleared only by an explicit owner recovery/turn on Claude) and
     **never uses** (consumes or rides on) that attempt: crashed sessions
     (`status == Crashed` or `stop::State.failed == true`) are refused at L0
     and Recheck #1 regardless of whether the single attempt is unused or
     exhausted, and a target Claude crash at Step 7 stops Supervisor without
     touching the shared crash-start budget.
2. **Why it can never resend a prompt:**
   - **Pre-dispatch admission only (`C2`):** `session:<id>` refuses switching
     when `flight.taken`, `flight.pending.is_some()`, `delivery_hold`,
     `MayHaveSent`, `AbandonedUnknown`, or trailing `Busy -> Running` holds.
   - **Immutable prompt binding across all three rechecks:** `(queue_item_id,
     content_digest, cmid)` must match unchanged at Recheck #1, #2, and #3;
     any edit/cancel/reorder aborts pre-advance or suppresses auto-dispatch
     post-advance.
   - **Single K2 Class 3 send fence (`req-hs7a03`):** `session.dispatch_bound_prompt`
     commits `MayHaveSent` before writing any frame (`effects.rs:193-199`) and
     is permanently non-retryable on `WorkerLost` (`scheduler.rs:208-221`).
     Rule A (`req-sg1a07`) and `agent_no` frame fencing (`req-sg1a02`) prove
     the retired worker exited before the new agent can ever run `Q`.
3. **Why it can never move a Claude session outside Studio (`C1`):**
   - **Same-Machine type invariant:** `SwitchPlan` and `AdvanceSessionAgent`
     have no `target_machine_id` field; Slice 2 and Slice 3a can only change
     the agent on `session.machine_id` (`req-sa4k01`, `req-sg1a08`).
   - **Strict Studio pin check in Rust:** Whenever `target.provider` is Anthropic
     (`claude-code`), L0 candidate filtering, Recheck #1, Recheck #2, and
     `AccountSwitchGate` all require: (a) `sessions.supervisor_claude_switch_enabled
     == true` (Slice 3a+, always `false` in Slice 2); (b) `session.machine_id`
     equals the pinned Studio Machine (`claude-code=<studio_machine>`); (c) Studio is
     connected with fresh `egress_facts` (≤ 90 s) and byte-identical
     `PassthroughBaseline` (`NoInet6Sockets`, `StaticIpv4`, `NativePassthrough`,
     `NativeOwned`). A session on Workshop or Attic never sees Claude as an
     admissible candidate in Slice 2/3a, and if Studio is unavailable there is
     zero fallback Machine. Cross-Machine Workshop/Attic ↔ Studio moves require Slice
     3b's dedicated dual-journal protocol.

### 6. Shared 15 s Start Spacing with Recovering Claude Accounts (`claude_pace`)

Today `components/server-accounts/src/server/provider_accounts/controls/claude_pace.rs`
spaces the first starts of sessions on a released or recovering named Claude
account **15 s apart** (`GAP = Duration::from_secs(15)`) via one per-account
clock `account.last: Option<Instant>` held in two matching `Pace` instances
(`claude.rs::Paces { dispatch, transport }`):
- `paces.dispatch` gates queue dispatch (`claude::start_wait` called from
  `session_maintenance.rs:461,481` and `controls.rs::handoff_refusal:571`);
- `paces.transport` gates wire transmission (`claude::send_gate` →
  `remote_runtime::account_gate::admits` on `EnsureSession { !adopt_only }`,
  `Prompt`, `RecoverExecutionSession`, and `StopSession(reset-*)`).

**Why existing `Round::awaits` alone is insufficient for switches:**
`Round::awaits` (`claude_pace.rs:76-80`) only delays sessions with
`created_at_ms <= round.at_ms` while a `release` or `recovery` round is open.
A session switching into Claude might have been created after `release.at_ms`,
or might switch in when no `release`/`recovery` round is open — either would
skip `GAP` or fail to stamp `account.last` for the next recovering session.

**Unified spacing contract (one clock, zero parallel lanes):**
1. **Enroll every committed Claude switch into `Pace`:** Extend
   `claude_pace::Account` with `switched: HashMap<String, i64>` (`session_id ->
   switched_at_ms`, bounded by `WINDOW_MS`) sharing the **exact same
   `account.last: Option<Instant>`** and `GAP = 15 s` as `release` and
   `recovery`. At Step 6 (`MachineAdvanced → Committed`) — and on Controller
   restart for any newly switched Claude session whose first post-switch start
   has not yet occurred — Rust calls `pace.enroll_switched(account_id,
   session_id, now_ms)` on **both** `paces.dispatch` and `paces.transport`.
2. **One turn clock across recovering, released, and switched sessions:** In
   `Pace::wait(meta, release, now_ms, take)`:
   - A session awaits its turn if `release.awaits(meta)` OR
     `recovery.round.awaits(meta)` OR `account.switched.contains_key(&meta.id)`.
   - Every awaiting session checks the **single `account.last`** against `GAP`
     (`15 s`). If `since < GAP`, `Pace::wait` returns `Some(GAP - since)` and
     extends `recovery.wanted` when a recovery is open, so recovery never closes
     early while switched sessions share the queue.
   - When `take == true` admits ANY session (recovering, released, OR switched),
     it updates `account.last = Some(Instant::now())`, marks `meta.id` started
     in `release`/`recovery`, and removes `meta.id` from `account.switched`.
3. **No `EnsureSession` + `Prompt` double-stall on the same switched session:**
   Just as `round.started.insert(meta.id)` already does for recovering sessions
   (`claude_pace.rs:193-201`), removing `meta.id` from `account.switched` when
   the first `EnsureSession { !adopt_only }` takes the `transport` turn allows
   that same session's immediate bound `Prompt` to proceed without a redundant
   second 15 s delay, while every **other** recovering or switched session sees
   the updated `account.last` and waits at least 15 s.
4. **Fair priority & layered `C3` bounds:**
   - During an active hold release or outage recovery, recovering owner-native
     Claude sessions take priority in the `(wait_since, session_id)` FIFO queue,
     and `AccountSwitchGate` enforces `C3`'s **60 s quiet window**, **≥ 60 s**
     spacing between automatic switches, **≤ 6/60 m**, **≤ 20/24 h**, and `C5`'s
     **≤ 1 auto-switch per fresh usage observation** at Step 3 before a switch
     even enters `Planned`.
   - Even if a switch was committed just before an outage or hold release, Step
     7 and `account_gate::admits` still run through the exact same `Pace`
     clock, and on Controller restart `pace.begin(now_ms)` initializes
     `account.last = Some(started)` so the first post-restart start waits a full
     15 s.
5. **No unpaced `default` Claude binding:** Because `claude.rs::holds` and
   `account_gate::named_native` govern `!provider_account_id.is_default()`,
   automatic switching into Claude admits only named Claude accounts (or a
   unified canonical account key enforced identically by `claude_hold`,
   `claude_pace`, and `account_gate`).

## Migration / Compatibility

- **Slice 2 activation prerequisites:** Hub Sunset Stages 1–7 (with Stage 6
  transcript inbox and backup verification), ledger-native S2 (`session_agents`
  and `agent_switched` in `home.sqlite3`), S3 work-lease/notice interop, S1
  Machine protocol `≥ DIRECT_ERA_FENCE_PROTOCOL_VERSION`, normalized Codex
  quota signals, `chg-vhhvwz` `MODIFIED req-zvd62w` / `req-9d9b13`, and R0
  offline replay + live `Suggest` (R1) pass.
- **Offline DeepSeek L3 calibration (decided: Option C):** Keep the 8 exported
  anonymized L3 scenarios in
  `contracts/actor-sdk-v1/session-supervisor-pack/replay-scenarios.ts` as
  fixtures (max peak `$0.002257` single pass / `$0.004514` with repeatability).
  Run the live DeepSeek comparison exclusively through the real K2
  `supervisor.strategy_eval` handler once implemented in Slice 2 — **before**
  any automatic switching is enabled — with no separate tool or runner touching
  the API key.
- **Slice 3a (same-Machine Studio Claude) prerequisites:** Slice 2 green through
  R2, `matrix/claude-account-hold`, Hub Sunset Stages 4 & 8, `claude_pace`
  unified `enroll_switched`, post-Batch 4 crashed-Claude single-attempt
  preservation, fake-only tests `claude_c1`..`claude_c10`, and explicit owner
  activation of `sessions.supervisor_claude_switch_enabled = true`.
- **Slice 3b (cross-Machine `workshop`/`attic` ↔ `studio` — directly after Slice 3a,
  owned by the Supervisor & Session-Agents track):** Slice 3a green through
  R3b, dedicated cross-Machine handoff spec (colocated-to-split keeper handoff
  on Workshop/Attic + dual-Machine retirement tombstones + partition fault
  injection), and — if Studio requires a broker update — an isolated Studio release
  passing Stage 4's byte-identical `PassthroughBaseline` check.
- **Rollback safety:** Adding `active_switch` and `Gate::switching` to
  `session:<id>` follows `chg-n24pzc` rollback-floor rules (reader release
  before writer release). Disabling `sessions.supervisor_enabled` or
  `sessions.supervisor_claude_switch_enabled` cancels all `Planned` switches,
  parks post-`MachineAdvanced` switches cleanly with queues intact, and leaves
  ordinary session execution untouched.

## Delta

### ADDED req-sw2a01: Stage 7 session actor is the sole owner of automatic provider switches

For actor-owned sessions (`session:<id>` Rust `RustActor` in `home.sqlite3`),
`session:<id>` exclusively owns the switch state machine (`active_switch`),
dormancy and `Gate::switching` fencing, K2 switch/dispatch effects, atomic
`CoreRows` agent-switch commit, immutable `rust_floor`, consumed causal
`action_id` receipts, root-work `visited_accounts_by_custody_family` and
`refused_work_ids`, and anti-flap limits. `supervisor:<session_id>` (TypeScript
Pack) only submits K1 `InterventionRequested(RequestAdvance)` proposals; a
missing, stopped or crashed Pack emits zero actions and never blocks an
in-flight switch or ordinary session execution. Pre-Stage 7 Hub-owned sessions
reject `RequestAdvance` (`hub_owned_session_unsupported`) with zero Hub writes.

- Verified-by: manual:planned for Slice 2 — Rust tests verifying `session:<id>` owns `active_switch`, Pack crash mid-switch completes cleanly in Rust, and Hub-owned sessions refuse `RequestAdvance` with zero Hub writes

### ADDED req-sw2a02: Switches execute Hold, Choice, three Rechecks, Machine Advance, atomic Handover and phased Rollback in strict order

Every automatic switch transitions monotonically through `None → Planned →
StopRequested → MachineAdvanced → Committed → Dispatched | Parked` (or
`Planned → Aborted` / `StopRequested → AbortRequested → Aborted`). Rust runs
three distinct rechecks — before `Planned` (Step 3), before `StopRequested`
(Step 4), and before `Dispatched` (Step 7) — re-verifying the bound immutable
owner queue item (`queue_item_id`, `content_digest`, `cmid`, `origin == Owner`,
`not_dispatched`), live source `outage_id` / `source_cause_epoch`, `rust_floor`,
global anti-rotation, target health/generation, and dormancy (`flight.free()`,
S3 work leases). Any cancellation, edit, target hold or source recovery before
`MachineAdvanced` rolls back cleanly to `Aborted` (using a durable Machine abort
tombstone once `StopRequested`, never a read-only query). Once the Machine
journals `Advanced` / `AlreadyAdvanced`, `session:<id>` reconciles forward via
one atomic `CoreRows` commit (`session_agents`, projection, `agent_switched`
marker, local Turn-0 digest Object excluding refused turns, `SwitchReceipt`) and
parks without dispatch if cancelled or revoked.

- Verified-by: manual:planned for Slice 2 — Rust state-machine tests covering source-recovery abort at Recheck #1/#2, queue-head edit abort, Machine abort tombstone vs `AlreadyAdvanced` race, and post-advance revoke settling to `Parked` with queue intact

### ADDED req-sw2a03: Crashes between any two switch steps recover deterministically without split-brain or duplicate prompts

Every switch I/O step uses a deterministic K2 `effect_id` derived from
`(home_id, session_incarnation, action_id, step_name)` (excluding `home_epoch`).
`session.hibernate_worker`, `session.prepare_target`, `session.advance_agent`
and `session.abort_advance` run as K2 Class 2 (`Authoritative`, `sends_prompt()
== false`) and reconcile idempotently against the Machine's durable journals.
`session.dispatch_bound_prompt` runs as the ordinary Stage 7 K2 Class 3
(`Unverifiable`, `sends_prompt() == true`) prompt effect: `MayHaveSent` commits
durably before any wire write, and any `WorkerLost` after `MayHaveSent` settles
to `Outcome::Unknown` (never retried or re-switched). Fault injection at every
boundary `C-0` through `C-11` leaves ledger and Machine journals consistent with
at most one delivery of the bound prompt.

- Verified-by: manual:planned for Slice 2 — fault-injection suite injecting Controller crash, Machine disconnect and `workerd` kill at every boundary `C-0`..`C-11`

### ADDED req-sw2a04: Slice 2 excludes Anthropic; Slice 3a Claude admission enforces zero start amplification, zero resend, Studio pinning and crashed-start preservation in Rust

Slice 2 excludes all Anthropic providers at L0. When Slice 3a enables
`sessions.supervisor_claude_switch_enabled` after Stage 4 and Stage 8, Rust
independently guarantees: (a) **zero start amplification** — only one
pre-existing waiting owner prompt, zero speculative worker starts, zero
Supervisor-authored prompts/probes/follow-ups, unchanged concurrency/slots,
zero extra collector polls, ≤ 1 auto-inbound switch per fresh observation,
≤ 6/60 m, ≤ 20/24 h, 0-byte local-digest outbound switch-away, and zero
direct/multi-hop Claude→Claude rotation; (b) **crashed-Claude single-attempt
preservation** — after Batch 4 a crashed `claude-code` session shares one
automatic start attempt across wakeup, scheduled draft and notice, and a switch
into or back to Claude **never resets** that session-durable counter (excluded
from Step 6 cache reset) and **never uses** (consumes or rides on) that
attempt, refusing crashed sessions at L0/Recheck #1; (c) **zero prompt resend**
— pre-dispatch only, immutable prompt binding across all three rechecks, K2
Class 3 `MayHaveSent` fence, Rule A exit proof and `agent_no` frame fence; and
(d) **Studio-only placement** — `SwitchPlan` and `AdvanceSessionAgent` cannot
change `session.machine_id`, Claude targets require `session.machine_id` to
equal the pinned Studio Machine with fresh `egress_facts` (≤ 90 s) and
byte-identical `PassthroughBaseline`, with zero fallback Machine when Studio is
unavailable (Workshop/Attic → Studio moves wait for Slice 3b).

- Verified-by: manual:planned for Slice 2/3a — fake-only Rust tests verifying Slice 2 rejects all Anthropic targets, and Slice 3a enforces `C1`–`C10`, byte-identical fake Studio `PassthroughBaseline`, zero non-Studio placement, zero duplicate prompt sends, and `claude_switch_never_resets_or_consumes_crashed_single_attempt`

### ADDED req-sw2a05: Switches into Claude share the 15 s account-recovery start spacing clock

Automatic switches into a named Claude account enroll into the exact same
per-account `claude_pace::Pace` (`GAP = 15 s`, `account.last`) used for hold
releases, Controller restarts, and Machine/session recovery across both
`paces.dispatch` (`claude::start_wait`, `controls::handoff_refusal`) and
`paces.transport` (`claude::send_gate`, `account_gate::admits`). At handover
commit (Step 6) and on Controller restart for any newly switched session
awaiting its first start, Rust enrolls `(account_id, session_id)` into
`Pace::switched`. Every recovering, released, or switched session competes on
the single `account.last` clock (`≥ 15 s` between any two distinct sessions'
first starts, with recovering native sessions never overtaken and no
double-charge between a single session's `EnsureSession` and its immediate
bound `Prompt`), while `AccountSwitchGate` continues to enforce Supervisor's
stricter `C3`/`C5` admission spacing on top. Unpaced `default` Claude account
bindings are refused for automatic switching.

- Verified-by: manual:planned for Slice 3a — fake-time Rust tests in `claude_pace.rs` and `claude_safety_tests` proving recovering + switched Claude sessions interleave strictly ≥ 15 s apart on one clock, Controller restart enforces the 15 s boot floor, `EnsureSession` + bound `Prompt` of one session do not double-stall, and `default` Claude bindings are refused

## Verification

- Verified-by: check:docs-index-check
- Verified-by: manual:verified with `vasco spec check --base=origin/main`, `vasco spec check-diff origin/main..HEAD --json`, `just docs-index-check`, and the repository namespace budget check
