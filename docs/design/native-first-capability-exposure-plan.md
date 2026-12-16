# Native-First Capability Exposure, Code Intelligence, and Cross-Provider Delegation Plan

> **Historical rollout record and remaining native-first acceptance tracker.** Current normative requirements: [req-g10007](../../specs/domains/agent-api/skills-and-bindings.md#req-g10007-native-first-capability-exposure), [req-md6j3y](../../specs/domains/agent-api/skills-and-bindings.md#req-md6j3y-native-first-defaults-are-not-new-capability-grants), [req-2e2834](../../specs/domains/execution/worker-and-machine-lifecycle.md#req-2e2834-native-background-activity-is-an-independent-retention-pin). The retained plan below records historical design/task evidence and outstanding acceptance work; historical defaults and task instructions are not a second normative contract. No new activation or acceptance is asserted. See [the bounded release record](../releases/native-first-capability-exposure-2026-12-05.md).

**Status:** Revision 2 (2026-12-05), decision-complete. Revision 1 (Gemini
Neon Extra, commit `3af4ea72e`) was reviewed against the code, production data
and live probes by an independent Opus Max reviewer; §0 records every finding
and its resolution. This revision is the design review for the high-risk parts
(configuration schema, permission widening, Machine protocol, hibernation);
tasks are dispatched per §9.

---

## 0. Review record (Revision 1 → Revision 2)

| # | Severity | Finding (evidence) | Resolution |
|---|---|---|---|
| F1 | critical | Revision 1's `structured_output_invalid` repair turn rested on a false premise. Every one of the 19 failures with that code (Controller DB) has the final text `This content was flagged for possible cybersecurity risk…` (OpenAI's cyber safety filter), not malformed JSON; 12 more flagged results were recorded as **completed** (4 analysis, 8 review). A repair turn would re-send the flagged context and cannot recover the spent tokens. | D14: classify a flagged final text as the existing error code `refusal` with detail `cyber_flag` for every purpose, and tell the caller to switch Provider. No repair turn. |
| F2 | high | `managed_calls::lifecycle::Record` is `deny_unknown_fields`; a persisted `repair_attempts` would make the row undecodable by a predecessor Controller, and `active_managed_calls` collects rows fallibly, so one such row stops recovery of every active call after a rollback. | No `Record` field is added anywhere in this plan. |
| F3 | high | Revision 1 stored the per-session override inside `SessionTools` (`deny_unknown_fields`). A predecessor Controller fails to parse it and `hub_session_override` silently falls back to an empty override, re-widening that session's calls/memory switches; `tools.session_set` also replaces the whole document, losing the new field. | D4: separate settings key `session_capabilities:<id>` with its own CAS revision and control operations. `SessionTools` is unchanged. |
| F4 | high | `auto/off/all` choices cannot express the owner's Provider × run-mode axis, nor enable one combination (for example `codex:remote`). | D3: each Service key is a list of `<provider>:<mode>` selectors. |
| F5 | high | Revision 1's release activated `.#matrix-machine-release`, which advances the worker generation (owner confirmation required), and edited `src/agent_mcp.rs`, which ships only with workers. `main` already differs from the pinned `cowboy-workers` interface (`components/wire/src/machine_protocol.rs`, `managed_calls/protocol.rs`), so `.#matrix-machine-host-release` cannot be built until the pin advances. | §7: every owner-mandated default ships in a Controller release plus Plugin releases (R1). Machine-side items (preflight, Codex background guard) are merged dormant and activated only in the owner-confirmed Machine release (R2). `src/agent_mcp.rs` is not changed: it already maps absent status keys to `false`. |
| F6 | high | The new logical `delivery:"steer"` with atomic fallback would compose an asynchronous steer outcome (reported by the worker) with a durable re-queue inside one operation; a crash between them risks duplicate delivery. It saves one in-turn tool call in a rare scenario. | D20: no new delivery mode; the scenario table uses the existing modes and the `not_delivered` receipt. |
| F7 | high | Drain-time coalescing rewrites the Phase 2A notice ledger (multi-claim, SQL echo projection) and its default 2 s debounce adds latency, against the hard standard. Its motivating incident (three stale `bg-command-notice` wakes) is already removed: Codex/Claude no longer start Matrix commands, and reading a terminal command already withdraws its notice. | Deferred. D21 adds a record-only drain metric so the remaining opportunity can be measured first. |
| F8 | medium | Revision 1 D22 already exists: `background_commands.rs:614` and `subagents.rs:1083/1125` withdraw notices on terminal reads; `peer_notices.rs:444` withdraws reminders when a watch settles. | Removed. |
| F9 | medium | "Empty guidance when calls are disabled" cannot work as written: no launch switch carries `calls.enabled` to the Machine (`SessionExtensions` has only memory switches), and `callGuidance` returns the built-in fallback prompt when guidance is empty. | Removed. The review Plugin guidance becomes one ~200-byte pointer line instead of ~920 bytes of policy (D16). The Codex/Claude built-in fallbacks are used only on Machines without a call profile and change at their next routine Plugin release. |
| F10 | medium | The two Codex unknowns were open, and the proposed Python probe broke the Bun/TypeScript toolchain rule and was not a deterministic gate. | Closed by live probes (§1 E3). D22 specifies the hibernation guard. |
| F11 | medium | `review_incomplete` has two classes in production: (a) Claude design reviews of an empty snapshot ("nothing to review"); (b) Codex reviews that found 9–40 findings but declared themselves incomplete because earlier-round findings or call ids were referenced but not supplied. A contract text change must also keep recognising the old suffix, or `review::prompt` appends a second contract. | D15 (contract v2 with legacy recognition) and D18 (`nothing_to_review` preflight). |
| F12 | medium | Silence must cover `help("index")` operation lists, `help("read")`/`cowboy://sdk/v1`, `help("actions")`, v2_compact exact operation cards and `help("blitz")`; the help `revision` must change when exposure changes. | D5, D6. |
| F13 | medium | Revision 1 kept read/stop access only for Swarm/Workflows records. Commands and subagents need the same when switched off mid-session. | D7: only creation verbs are refused. |
| F14 | medium | A policy module that reads Swarm/Workflow readiness while those modules call it would add a module cycle (layering ratchet). | D2: the policy module is pure; readiness stays with the callers. |
| F15 | low | Codex does not fall back from `next_checkpoint` to `current_turn`: `src/acp.rs:4592` answers `not_delivered`. | Corrected in §4.5. |
| F16 | low | Acceptance commands: plugin runtime tests need `node --import ./tools/register-memory-client.mjs --test …` or the `just` recipes. | Corrected per task. |
| F17 | low | The Antigravity proxy already treats absent status keys as false (`extensions.mjs:159-175`). Its five-minute status refresh now carries live policy changes, so it stays. | Revision 1 t3 reduced to the inline-wait change, moved to T7. |
| F18 | low | Shadow replies need no new `"shadow"` field; post-edit Off uses the existing `Refused{reason}` outcome. | D11. |
| F19 | low | A `design` flag on `calls.start` duplicates `purpose:"design_review"`. | D17 accepts `focus`/`task`/`base`/`fresh` only. |
| F20 | low | A new per-session settings prefix must be registered (persisted and tombstoned) and carried across continuations. | D4, T1 owns `settings_keys.rs` and `session_context/inheritance.rs`. |
| F21 | low | Revision 1 quoted raw line counts for the structure ratchet, which counts production lines. | Executors run `just structure-check`; extract before growing an offender. |
| F22 | high | Revision 1 let three tasks edit Plugin sources without version changes. `tools/check-plugin-components.ts` (part of `just check`) refuses `unchanged Plugin version has changed source or binding`, and `components/registry.json` is append-only, so parallel edits would both fail the gate and collide on the appended component release. | Only T6 (Codex) and T7 (review, Antigravity) change Plugin sources; they run in sequence and each bumps the affected versions and appends one component release in its own commit, following commit `dd22b0197`. No other task touches `plugins/`, `components/provider-runtime/` or `third_party/`. |

Owner-facing observations (no plan change): the flagged calls name OpenAI's
"Daybreak access" application at
`platform.openai.com/settings/organization/status-and-access`; only the
account owner can apply. Claude callers' high-risk reviews route to Codex by
default, the population most exposed to the flag.

---

## 1. Evidence

- **E1 — Cyber safety flags.** `managed_agent_calls` (Hawk Controller,
  read-only): 31 calls whose final text begins with the OpenAI cyber flag. 19
  failed as `structured_output_invalid` (≈88.7M total tokens, all Codex), 12
  completed (4 analysis, 8 review, all stop reason `EndTurn`).
- **E2 — `review_incomplete`.** Of the latest 24: 8 Claude design reviews
  stopped because the snapshot had no change against base (75k–275k tokens,
  one 17M); 16 Codex reviews returned 9–40 findings yet set
  `review_complete=false` because earlier-round findings, call ids or external
  sources were referenced but absent.
- **E3 — Codex native probes (2026-12-05, `codex/sol-6-2-medium`).**
  - A (native, Hawk, `sess-1796432422945`): a background `exec_command` process
    lived in the worker unit; `sessions.hibernate` killed it; after wake
    `write_stdin` → `Unknown process id 68330`.
  - B (remote, OVH runtime → Hawk, `sess-1796432422946`): the native subagent
    ran `hostname; pwd` on **hawk** in the session worktree. Native subagents
    execute on the target.
  - C (same remote session): the background process ran on Hawk in the
    `cowboy-execution-*` unit, survived hibernation as an orphan, and after
    wake `write_stdin` → `Unknown process id 9512`.
  - Neither session reported `background_tasks > 0`, so nothing refused the
    hibernation.
- **E4 — Populations.** All 72 Antigravity sessions are bound (runtime OVH,
  target Hawk). All Claude Code sessions are bound (OVH → Hawk). Codex sessions
  are mostly native on Hawk, some bound OVH → Hawk.
- **E5 — Live records.** No active swarm, workflow, subagent or background
  command exists.
- **E6 — Worker interface.** `flake.nix` `retained-worker-interface-files`
  includes `components/wire/src`; HEAD already differs from the pinned worker
  (Protocol 63 peer waits), so the next Machine release necessarily advances the
  worker pin.

---

## 2. Goal and Non-Goals

### Hard standard (owner, non-negotiable)

Matrix may offer capabilities, but **by default it must not affect the
agent**: no wasted tokens, no added latency, no degraded agent performance.
Where a Provider has a native capability, Matrix's counterpart defaults **off
and silent**: absent from `matrix_status` and every help/SDK surface, no
resident prompt text, and refused with a pointer to the native tool if called.

### Goals

1. One capability policy per session from **Provider × run mode** Service
   defaults plus a per-session override (T1), silent in status (T1) and in
   every help/SDK surface (T3).
2. Background commands and subagents on only for `antigravity:remote`; Swarm
   and Workflows off for every Provider; Antigravity remote mode frozen and
   recorded (T1).
3. `code.*` at highest cost-effectiveness: on-demand reads kept, search/outline/
   symbols/checks off, post-edit diagnostics measured in shadow mode with no
   injection (T2), and no inline post-edit wait in Antigravity (T7).
4. `calls` / `review.start` / `sessions.delegate`: one-line resident pointer
   (T7), two model-facing verbs (T3), honest failure classification, review
   contract that stops discarding findings, record-only call telemetry (T4),
   submit-time preflight (T5).
5. A decided delivery mode per delegation scenario and Provider (§4.5), with no
   new delivery mode.
6. Codex native background commands survive Matrix hibernation by blocking it
   while they run, as Claude's already do (T6).

### Non-goals

- Implementing Antigravity native mode (another session). This plan only makes
  native sessions inherit the native-first defaults through `RunMode`.
- Extending Swarm or Workflows (code kept, off).
- New compensating features for Antigravity remote mode (frozen).
- Notice coalescing (deferred, §4.5), call token caps, repair turns.
- Web UI for capability overrides (no UI design in this plan).
- Executors never bump Plugin versions, sign, publish, release or deploy.

---

## 3. Capability Matrix (defaults)

`RunMode`: `remote` iff `SessionMeta.execution_binding.is_some()`, else
`native`. Selectors match `meta.provider` exactly (`codex`, `codex-deepseek`,
`claude-code`, `claude-deepseek`, `antigravity`, `grok`, …).

| Capability | `codex*` (both modes) | `claude*` (both modes) | `antigravity:remote` | `antigravity:native` | Other |
|---|---|---|---|---|---|
| `commands.*` | off → `exec_command` + `write_stdin` | off → `Bash run_in_background` | **on** | off → `run_command` | off |
| `subagents.*` + proxy `Subagent` | off → native multi-agent (runs on target, E3-B) | off → `Agent` | **on** | off → `invoke_subagent` | off |
| `swarm.*` + proxy `Swarm`/`SwarmBoard` | off | off | off | off | off |
| `workflows.*` + proxy `RunWorkflow`/`StopWorkflow` | off | off | off | off | off |
| `code.diagnostics` / `hover` / `summary` | on (on demand) | on | on | on | on |
| `code.search` / `outline` / `symbols` / `checks` / `check` | off | off | off | off | off |
| Post-edit diagnostics | shadow | shadow | shadow (inline wait 0) | shadow | shadow |
| `calls.*`, `review.start`, `sessions.delegate` | on (Tools policy) | on | on | on | on |

"Off" is silent everywhere (D5, D6) and refused with the code in D7.

---

## 4. Decisions

### 4.1 Capability policy and configuration

- **D1 — RunMode.** `RunMode::of(meta)`: `Remote` iff
  `meta.execution_binding.is_some()`; else `Native`. Selector tokens `remote`
  and `native`. *Reason:* matches the split-execution boundary with no new
  field (E4: every Antigravity session today is bound). The Antigravity native
  session must launch without an execution binding; if it needs one, it extends
  `RunMode::of`, the single derivation point (recorded in the freeze doc).
- **D2 — Pure policy module.** New
  `components/server-runtime/src/server/capability_exposure.rs` computes
  `CapabilityPolicy` from (a) hard invariants, (b) the per-session override,
  (c) Service selectors. It reads no Machine readiness and calls no Swarm,
  Workflow, subagent or command module. Callers combine policy with their
  existing readiness checks (`background_commands_ready`,
  `parent_supports_subagent_worktrees`, `session_supports_swarm`,
  `session_supports_workflows`, `language_servers_allowed`). *Reason:* one
  decision point without a module cycle (F14). API:

  ```rust
  pub enum RunMode { Remote, Native }            // as_str(): "remote" | "native"
  pub enum PostEditMode { Off, Shadow, Inject }  // serde snake_case; Off < Shadow < Inject
  pub enum Capability { Commands, Subagents, Swarm, Workflows, CodeReads, CodeExtras }
  pub struct CapabilityPolicy {
      pub run_mode: RunMode,
      pub commands: bool, pub subagents: bool, pub swarm: bool, pub workflows: bool,
      pub code_reads: bool, pub code_extras: bool, pub post_edit: PostEditMode,
  }
  pub fn policy(state: &AppState, meta: &SessionMeta) -> CapabilityPolicy;
  // (code, message) per D7; also emits cowboy.capability.refused
  pub fn refusal(capability: Capability, meta: &SessionMeta) -> (&'static str, &'static str);
  ```

  Hard invariants: `meta.system || meta.closing || meta.trashed_at_ms.is_some()
  || meta.is_orchestrated_child() || hub.is_managed_child(&meta.id)` forces
  `commands`, `subagents`, `swarm` and `workflows` false; code and post-edit
  fields are not affected (their own paths keep their existing guards).
- **D3 — Service keys (Scope::Service, Reload::Live).** New
  `PatternSyntax::CapabilitySelector` in `src/config.rs`: each entry is
  `<provider>:<mode>`, provider `*` or `[a-z0-9][a-z0-9-]{0,63}`, mode
  `*|remote|native`; `Kind::Patterns { max_items: 32, syntax: CapabilitySelector }`.
  A session matches an entry when the provider part equals `meta.provider` or
  is `*`, and the mode part equals its RunMode or is `*`.

  | Key | Default | Meaning |
  |---|---|---|
  | `capabilities.commands` | `["antigravity:remote"]` | Matrix background commands |
  | `capabilities.subagents` | `["antigravity:remote"]` | Matrix subagents (incl. proxy `Subagent`) |
  | `capabilities.swarm` | `[]` | Swarm |
  | `capabilities.workflows` | `[]` | Workflows |
  | `capabilities.code_reads` | `["*:*"]` | `code.diagnostics`/`hover`/`summary` |
  | `capabilities.code_extras` | `[]` | `code.search`/`outline`/`symbols`/`checks`/`check` |
  | `capabilities.post_edit_observe` | `["*:*"]` | post-edit observation (shadow) |
  | `capabilities.post_edit_inject` | `[]` | post-edit delivery to the model (implies observe) |

  Post-edit default: `Inject` if `post_edit_inject` matches, else `Shadow` if
  `post_edit_observe` matches, else `Off`. *Reason:* fleet-wide operator
  switches enforced by the Controller belong in `matrix-service.toml`
  (`docs/configuration.md` "Where a setting belongs"); a selector list is the
  Provider × run-mode axis (F4).
- **D4 — Per-session override.** Settings key `session_capabilities:<session_id>`
  (`SESSION_CAPABILITIES_PREFIX` in `components/store/src/model/settings_keys.rs`,
  added to `SESSION_STATE_PREFIXES`, `is_persisted_setting_key` and
  `session_setting_id`). Document (`deny_unknown_fields` is safe: only new
  Controllers read this key):

  ```json
  {"schema":1,"revision":3,"commands":false,"post_edit":"inject"}
  ```

  Fields `commands`, `subagents`, `swarm`, `workflows`, `code_reads`,
  `code_extras` (bool) and `post_edit` (`"off"|"shadow"|"inject"`) are optional;
  absent inherits the Service default. Writes are compare-and-set on
  `revision` (mismatch → `revision_conflict` carrying the current document),
  using `store.compare_and_put_setting` like
  `send_delivery::set_policy`. Continuations and duplicates copy the source
  document with `revision: 0` (`session_context/inheritance.rs`, beside the
  delivery policy copy). *Reason:* rollback-safe and free of lost updates (F3).
- **D5 — Control operations and widening.**
  - Read `tools.capabilities` `{session_id}` → `GET /api/sessions/{session_id}/capabilities`
    returning `{run_mode, defaults:{…policy from selectors…}, override:{…}|null,
    effective:{…CapabilityPolicy…}, revision}`.
  - Write `tools.capabilities_set` `{session_id, body:{revision, values:{commands?:bool|null, …, post_edit?:"off"|"shadow"|"inject"|null}}}`
    → `PUT /api/sessions/{session_id}/capabilities`; `null` clears a field.
  - Widening = any boolean false→true or a higher `PostEditMode` than the
    target's current effective policy. Through the Agent API it is refused for
    **every** target with `tools_widening_denied` (add the case to
    `tools_widening` in `components/server-agent-api/src/server/agent_api/control.rs`,
    mirroring `tools.session_set`). The owner's authenticated HTTP request may
    widen. HTTP handlers use `AuthenticatedProductRequest` + `session_is_visible`
    like `agent_tools::session`.
- **D6 — Silent status (T1), help and SDK (T3).**
  - `status()` emits `commands`, `subagents` (`{enabled:true,worktrees}`),
    `swarm`, `workflows` only when enabled (policy && readiness), and
    `orchestrator_accepted` only when true. `src/agent_mcp.rs` and the
    Antigravity proxy already read absence as false.
  - `call_error`'s `invalid_help` hint says `see matrix_read({help:"index"})`
    instead of listing every topic.
  - `components/server-runtime/src/agent_api.rs` gains
    `pub struct HelpExposure { commands, subagents, swarm, workflows, code_reads, code_extras: bool }`
    (`HelpExposure::ALL` for tests and the static revision) and
    `help(topic, &HelpExposure)`, `help_for_profile(topic, profile, &HelpExposure)`,
    `revision_for(&HelpExposure)`. The `sdk!` macro also emits
    `SDK_PARTS: &[(&str, &str)]` so `help("read")` (and therefore
    `cowboy://sdk/v1`) concatenates only enabled parts. `CODE_SDK`/`CODE_TYPES`
    split into `CODE_READS_*` (diagnostics, hover, summary) and `CODE_EXTRAS_*`
    (search, outline, symbols, checks).
  - `help("index")` drops disabled operations from `read`/`actions` and
    disabled topics from `help`; drops topic `code` when both code switches are
    off; never lists `code.post_edit` (adapter-internal, still callable).
  - `help("actions")` (and its `review`/`receipts` aliases) emits the
    `commands`/`subagents`/`swarm`/`workflows` pointer keys and the
    `commands.*` comment lines only when enabled.
  - v2_compact: `exact_operation_help` and comma-batched topics apply the same
    filter.
  - `help("blitz"|"manifest")` renders a manifest built from the filtered
    operation lists (cached per exposure fingerprint); dispatch validation
    (`is_declared_action`) keeps the full manifest.
  - A disabled topic or exact operation answers the D7 refusal for that
    capability instead of help: `agent_api.rs` adds
    `pub fn disabled_topic(topic: &str, exposure: &HelpExposure) -> Option<&'static str>`
    (the capability name, also for dotted operations such as
    `commands.start`), and the server-agent-api `help()` checks it first and
    returns `capability_exposure::refusal(...)` for that capability.
  - `status().revision` and every help `revision` become
    `revision_for(&exposure)`: the first 16 hex of
    `sha256(static revision || exposure bits)`.
- **D7 — Refusals.** Only creation verbs are gated: `commands.start`,
  `subagents.define`, `subagents.start`, `subagents.send`, `swarm.add`,
  `workflows.start`. Reads, `commands.stop`, `subagents.stop`/`kill` and the
  remaining `swarm.*`/`workflows.*` verbs keep working on existing records. When
  the policy is off, the verb returns
  `{"schema":1,"state":"error","error":{"code":…,"message":…}}` with fixed text
  (never caller input):

  | Capability off | Provider (run mode) | code | message |
  |---|---|---|---|
  | commands | `codex*` | `native_background_preferred` | `Use your native exec_command tool (poll it with write_stdin) for background shell commands.` |
  | commands | `claude*` | `native_background_preferred` | `Use the native Bash tool with run_in_background: true for background shell commands.` |
  | commands | `antigravity` native | `native_background_preferred` | `Use the native Antigravity run_command tool for background shell commands.` |
  | subagents | `codex*` | `native_subagents_preferred` | `Use Codex's native subagent tools for subagents.` |
  | subagents | `claude*` | `native_subagents_preferred` | `Use the native Agent tool for subagents.` |
  | subagents | `antigravity` native | `native_subagents_preferred` | `Use the native Antigravity invoke_subagent tool for subagents.` |
  | commands / subagents | any other (incl. `antigravity` remote) | `capability_disabled` | `Matrix background commands are disabled for this session.` / `Matrix subagents are disabled for this session.` |
  | swarm / workflows | any | `capability_disabled` | `Swarm is disabled for this session.` / `Workflows are disabled for this session.` |
  | code reads (T2) | any | `capability_disabled` | `Matrix code reads are disabled for this session.` |
  | code extras search/outline/symbols (T2) | any | `native_search_preferred` | `Use your native file search and read tools (rg, grep, Grep, Read) instead.` |
  | code extras checks/check (T2) | any | `capability_disabled` | `Matrix code checks are disabled for this session.` |

  When the policy is on but readiness fails, the existing codes stay. Every
  refusal emits `cowboy.capability.refused {capability, code, provider, run_mode}`.
  `NATIVE_BACKGROUND_PROVIDERS` in `command_actions.rs` is replaced by the
  policy; `provider_supports_commands`' `PermissionBehavior::PortableV1` check and
  `permission_mode_allowed` remain readiness.
- **D8 — Antigravity remote freeze.** New `docs/antigravity-remote-freeze.md`
  (indexed): remote mode (`antigravity:remote`, runtime OVH) keeps commands and
  subagents; bug and security fixes only; no new compensating capability;
  revisit only when Antigravity ships native remote execution comparable to
  Claude Mods or Codex exec-server; once Antigravity native mode ships, it is
  the permanent mode and inherits D3 defaults automatically (D1 requirement);
  Swarm/Workflows stay off. Owner decision 2026-12-05.

### 4.2 `code.*`

- **D9 — Code gates (T2).** `code_reads::read` refuses
  diagnostics/hover/summary when `!policy.code_reads`, search/outline/symbols
  and checks when `!policy.code_extras`; `code_reads::check` (action
  `code.check`) refuses when `!policy.code_extras`. Codes per D7, in the
  existing `"<code>: <message>"` error-string convention.
- **D10 — Post-edit modes (T2).**
  - `Off`: `code.post_edit` returns `{"deliver":false,"files":[],"truncated":false}`
    without target work; `post_edit_inspect` replies
    `PostEditInspectOutcome::Refused{reason:"disabled"}`; `codex_push` neither
    observes nor delivers.
  - `Shadow` (default): compute the same observation (baseline update included),
    record D12 telemetry, and deliver nothing: `code.post_edit` and
    `post_edit_inspect` return the computed value with `deliver:false` and never
    call `deliveries::begin`; `codex_push` never steers.
  - `Inject`: existing behaviour, plus D12 telemetry.
  *Reason:* the owner asked to measure before injecting; Shadow keeps the
  measurement path while costing the model no tokens.
- **D11 — Antigravity inline wait (T7).** `postEditInlineWaitMs: 350` → `0` in
  `components/provider-runtime/packages/antigravity-acp/launch.mjs`; the
  deferred path (`facade.mjs:1129`) already exists. Until the Antigravity
  Plugin release in §7 R1, shadow-mode inspections still hold each edit reply
  for up to 350 ms.
- **D12 — Effectiveness telemetry (T2).** New
  `components/server-agent-api/src/server/agent_api/code_reads/effectiveness.rs`,
  a bounded in-memory tracker (64 sessions × 32 files × 32 fingerprints, LRU;
  evicted entries emit nothing). Fingerprint = first 8 bytes of
  `sha256(path, severity, code, source, message)`, never emitted.
  - `cowboy.code.post_edit_observation {provider, run_mode, mode, files, introduced_errors, introduced_warnings, escalated, compute_ms, delivered}`
    at every observation (Codex push, adapter `code.post_edit`, inspect).
  - `cowboy.code.post_edit_followup {provider, run_mode, mode, resolved, persisted, edits_between, elapsed_ms}`
    at the next observation of the same `(session, path)` after one that
    introduced diagnostics.
- **D13 — `mcp.call` buckets (T2).** `normalize_inner_op` adds `code.search`,
  `code.outline`, `code.symbols`, `code.diagnostics`, `code.hover`,
  `code.summary`, `code.checks`, `code.check`, `code.post_edit`,
  `commands.start`, `commands.read`, `commands.list`, `commands.stop`,
  `subagents.start`, `subagents.read`, `subagents.list`, `sessions.delegate`,
  `calls.wait`, `calls.inspect`; `normalize_help_topic` adds `code`,
  `commands`, `subagents`, `swarm`, `workflows`; `normalize_error_code` adds
  `refusal`, `native_background_preferred`, `native_subagents_preferred`,
  `native_search_preferred`, `capability_disabled` where absent.

### 4.3 Calls, reviews and delegation

- **D14 — Provider safety refusals (T4).** `runner/outcome.rs` gains
  `provider_refusal(final_text) -> Option<&'static str>`: `Some("cyber_flag")`
  when the trimmed final text is at most 2 KiB and starts with
  `This content was flagged for possible cybersecurity risk.`. In
  `runner.rs`, a completed turn with a refusal becomes `State::Failed` with
  `CallError::new("refusal", Some("cyber_flag"))` for every purpose, ahead of
  the truncation, image, schema and incomplete checks. `result.text` keeps the
  raw text. `call_notice` adds: ` The provider's safety filter withheld the
  result after the work ran; the same input on this provider will likely be
  refused again. Use another provider (for example provider:"claude-code") or
  narrow the request.` *Reason:* F1; reuses the existing `refusal` code.
- **D15 — Review contract v2 (T4).** `components/wire/src/managed_calls/review.rs`:
  keep the current text as `input_contract_v1(base)` verbatim; `input_contract(base)`
  returns v2:

  > Review input contract: compare the current immutable snapshot against base
  > commit {base}. First confirm that commit exists in the snapshot repository;
  > if it does not, stop without reviewing and report review_complete=false and
  > verdict=incomplete naming the missing base. Read files from the current
  > snapshot, not the source checkout. All requirements and evidence must come
  > from this request or the captured files; do not consult mutable external
  > paths or branch refs. Return JSON matching the supplied output schema.
  > Report review_complete=false and verdict=incomplete only when the base
  > commit is missing, the snapshot has no change against it and no files were
  > supplied, or you could not read the changed code. Anything else that is
  > absent never makes the review incomplete — earlier review rounds or
  > findings, call ids, documents or tools the request mentions but did not
  > supply, or checks you cannot run: review what is present, set
  > review_complete=true, name each gap in the summary and return every
  > finding. A completed review may still have findings and
  > verdict=needs-attention.

  `prompt()` returns the instruction unchanged when it already ends with the v1
  or the v2 contract. Calls admitted before the upgrade keep v1; replaying an
  uncertain `review.start` across the upgrade yields a different request
  digest (documented in `docs/managed-agent-calls.md`).
- **D16 — One-line resident pointer (T7).** Review Plugin
  `plugins/review/contract.json` `guidance` becomes exactly:

  > Cross-provider asks, reviews and delegation: use Matrix MCP calls (help:'calls'; CLI fallback `cowboy {{peer_command}} --help`). Never run hidden `codex exec`, `codex review` or `claude -p`.

  Codex, Claude and Antigravity sessions all receive the call profile guidance
  through `callGuidance`; the built-in Codex/Claude fallbacks apply only when
  no call profile is installed and are left for their next routine release.
  The review policy moves to on-demand `calls.capabilities().review_selection`
  (D17).
- **D17 — Two verbs (T3).**
  - Model-facing help presents exactly two delegation verbs: **ask** =
    `calls.start` (read-only; `purpose` `analysis`|`review`|`design_review`, or
    `capability` for images) and **delegate** = `control.apply`
    `sessions.delegate`. `review.start`, `sessions.create`+notify, `queue.submit`
    and the CLI keep working; `review.start` is described only as an alias in
    `help("review")`.
  - `calls.start` accepts `focus`, `task`, `base` and `fresh` when `purpose` is
    `review` or `design_review` and builds the request exactly as
    `review.start` with `design = purpose == "design_review"` (same
    `review_instruction`, labels and output schema). `focus` with
    `instruction` → refusal `pass focus (review scope) or instruction, not both`.
    `design` stays `review.start`-only.
  - `selection::GUIDANCE` is replaced by at most 1,024 bytes (test-asserted)
    that keeps: skip classes; review non-trivial plans once (`design_review`);
    routine ≤1 round per task and 2 per owner turn with no fix-confirmation
    loops; `risk:'high'` + concrete reason only for the AGENTS.md high-risk
    classes, ≤3 rounds while critical/high findings remain; omit `preset` for
    automatic routing (Codex routine and high: Sol Max; Claude high: Opus Max);
    never Astra Max unless the user explicitly requests or approves it
    (`astra_max_approval_required`, `origin/main` f3018051d) and never Fable
    unless the user asks; another vendor preferred, own model refused;
    honour user review requests; `notify:true`, end the turn, read
    `calls.result`. `calls.capabilities()` gains
    `round_budgets:{routine_per_task,routine_per_turn,high_per_task,high_per_turn}`
    from the enforcing constants and `fable_requires_user_request:true`.
  - `EXECUTOR_CONTRACT_V1` line 9 becomes `Finish within your turn: wait for
    any background command you started in this turn instead of ending the turn.
    Do not start reviews (review.start / calls.start): the task is complete as
    specified.`
  - `mcp.call` facts for `control.apply` with `name:"sessions.delegate"` use
    `inner_op:"sessions.delegate"`.
- **D18 — Submit-time preflight (T5, dormant until §7 R2).**
  - Wire: `MANAGED_PREFLIGHT_PROTOCOL_VERSION: u16 = 64`;
    `MACHINE_PROTOCOL_VERSION = MANAGED_PREFLIGHT_PROTOCOL_VERSION`;
    `execution::Action::PreflightManagedRound { preflight: Box<ManagedRoundPreflight> }`
    carrying exactly the snapshot inputs `PrepareManagedRound`'s round uses
    (workspace cwd, root, base, files) plus `review: bool`;
    `execution::Response::ManagedRoundPreflight { refused: Option<String> }`.
  - Target (`machine_cli/execution.rs` → `managed_calls::snapshot::preflight`),
    read-only, no clone or worktree: root exists and is the Git top-level
    (`source_unavailable` / `subdirectory_unsupported`); `HEAD` born
    (`unborn_head`); `base` given → `git cat-file -e <base>^{commit}`
    (`base_not_found`); each file inside root, no escaping symlink, regular
    file (`context_unreadable` / `symlink_unsupported` /
    `context_unsupported`); `review && base && files.is_empty()` and
    `git diff --quiet <base> --` succeeds and
    `git ls-files --others --exclude-standard` is empty → `nothing_to_review`.
    Same codes as `PrepareManagedRound` where they exist.
  - Controller (`coordinator.rs` start path): for calls with a worktree
    context, after the existing admission checks and before the `Queued` row is
    written, when the target Machine supports Protocol 64, send the preflight
    with a 3 s deadline. `refused: Some(detail)` → error `invalid_input`
    (`not_submitted`) with `detail` and `input_hint(detail)`; no row is written,
    so no turn budget is consumed. Timeout, transport error or an older Machine
    → proceed exactly as today.
    `PrepareManagedRound` stays the authoritative check. Emit
    `cowboy.call.preflight {outcome: passed|refused|skipped|timeout, detail}`.
  - `notice::input_hint` gains `base_not_found` (`resolve base with git
    rev-parse in this worktree and pass the full SHA`) and `nothing_to_review`
    (`commit or save the change, or pass base as the commit before it`).
- **D19 — Call telemetry and partial findings (T4).** `runner/outcome.rs`
  emits `cowboy.call.finished` for every terminal call of every purpose:
  `call_id, parent_session_id, provider, purpose, preset, model, effort, state,
  error, error_detail, reused, queue_wait_ms (started − created), duration_ms`
  and the token breakdown already read by `matrix.review.finished` (which stays
  unchanged). `call_notice` for a failed `review_incomplete` call whose
  `result.structured.findings` is non-empty adds: ` Its result still holds N
  findings: read them with calls.result before deciding whether to continue
  that child or start a fresh review.`

### 4.4 Codex native background commands

- **D22 — Hibernation guard (T6, worker part dormant until §7 R2).** E3 shows
  a live `exec_command` process loses its handle on hibernation in both modes
  (and dies in native mode). The patched codex-acp tracks live unified-exec
  processes per session and publishes the count as
  `session_info_update._meta.cowboyBackgroundTasks = {"count": N}` whenever it
  changes (0 at session close); the worker (`src/acp.rs`) maps it, for
  `codex`/`codex-*` providers, to `native_background_tasks` and
  `report_background_tasks`, so `supervisor::hibernate_session` (409),
  `session_reclaim::choose`, `memory_reclaim` and
  `account_unit::hibernation_refusal` refuse hibernation exactly as for Claude
  (`docs/claude-autonomous-activity.md`). Tracking source, in order:
  (a) app-server notifications that report background process start and exit,
  including exits of unpolled processes; else (b) an app-server request listing
  a thread's background processes, queried after each turn completes and every
  15 s while the last count is above 0. MCP server processes never count.
  The delta changes the Codex Plugin source, so T6 bumps the Codex Plugin patch
  version and appends one component release (F22). `plugins/codex-deepseek`
  consumes upstream codex-acp from the registry and is unaffected.
  Consequence (same as Claude): a forgotten long-running process (for example a
  dev server) keeps its session from being reclaimed until it exits or the
  agent stops it.

### 4.5 Delegation delivery modes (owner's open question, decided)

Native steering support (verified): Claude `current_turn` and `next_checkpoint`
(`priority:"now"|"next"`, `idleBehavior:"promptRequired"`); Codex
`current_turn` only (`next_checkpoint` → `not_delivered`, `src/acp.rs:4592`);
Antigravity neither (opt-in `wrap_up` steering exists but remote mode is
frozen). `queue.options` reports each target's exact controls.

| Scenario | Decision | Reason |
|---|---|---|
| 1. Initial task | `sessions.delegate` (the brief is the new session's first turn) with notify; add `wait_ms_before_async` (cap 60 s) only when the task should finish within a minute; otherwise end the planner turn. | No running turn exists; ending the planner turn protects its prompt cache; the inline wait catches short tasks without a wake. |
| 2. Answer to an executor question | `queue.submit` `next_turn`, `notify:true`. | The executor's turn has ended; steering would be refused (`promptRequired`). |
| 3. Mid-run correction | `queue.submit` with the delivery `queue.options` recommends: Claude `next_checkpoint`, Codex `current_turn`, Antigravity `next_turn` with `front:true`. `not_delivered` means the turn already ended: resubmit as `next_turn` with `notify:true` under a new operation (the first outcome is definite). Hard stop: `interrupt` with `target`. | Keeps the executor's cache hot and stops wasted work; the retry costs one in-turn tool call, not a wake (F6). |
| 4. Scope addition | `next_turn` (FIFO) with `notify:true`. | Never mix new scope into an active commit/STATUS boundary. |
| 5. Completion/failure notices to the planner | Queued `next_turn` notices; never steered into a busy planner. Reads already withdraw stale call/command/subagent notices (F8). Coalescing deferred until D21 data shows bursts worth a ledger change. | Steering breaks the planner's reasoning; coalescing is high-risk for little measured gain (F7). |

- **D20 — No new delivery mode.** The table ships as documentation
  (`docs/sessions-delegate.md` "Delivery modes") and one sentence in the
  `queue.submit` catalog entry.
- **D21 — Drain metric (T3).** When `hub_queue` dispatches a queue head that
  is an automatic notice (`call-notice:`, `bg-command-notice:`,
  `subagent-notice:`, `swarm-notice:`, `workflow-notice:`, `session-notice:`),
  emit `cowboy.notice.drain {session_id, kind, coalescable_behind}` where
  `coalescable_behind` counts the contiguous automatic-notice rows queued right
  behind it. Computed in a new `src/core/hub_queue/drain_metrics.rs` under the
  existing lock; record only.

---

## 5. Compatibility, Rollback and Mixed Versions

1. **No durable schema change.** No migration, no `Record` field, no
   `SessionTools` change. New state is one settings key per overridden session.
2. **Controller-only surfaces (T1–T4)** work with every deployed Machine and
   worker generation. Existing sessions see silence on their next status, help
   or action call; resident prompt text changes reach a session when its
   worker next launches with the new review Plugin.
3. **Existing records** of a capability that is now off stay readable and
   stoppable (D7). E5: none are live today.
4. **Older proxies and shims** already read absent status keys as false.
5. **Dormant Machine features.** T5's Controller path runs only against
   Machines advertising Protocol 64; T6's codex-acp emission is ignored by older
   workers (verified by T6's test that an unknown `_meta` key in
   `session_info_update` is ignored).
6. **Rollback.**
   - Service config: an operator who wrote `capabilities.*` keys removes them
     (or restores from `config/history/`) and validates with
     `<predecessor>/bin/cowboy config check` before rolling the Controller back
     (`docs/configuration.md#rolling-back-a-binary`). Unwritten defaults need
     nothing.
   - `session_capabilities:*` keys are ignored by a predecessor (and may be
     dropped by it); after rolling forward again the Service defaults apply.
   - Calls admitted with the v2 contract and dispatched by a predecessor get the
     v1 contract appended after it (both readable; v1 is stricter). Review
     requests built by older CLIs (worker generation) keep v1 and are
     recognised by D15. Telemetry events are additive. `refusal` is an existing
     error code.
7. **Ratchets.** New logic lives in new modules (`capability_exposure.rs`,
   `code_reads/effectiveness.rs`, `hub_queue/drain_metrics.rs`). Never raise
   `tools/structure-baseline.json` or add cycle edges to
   `tools/module-edges-baseline.json`; extract first when an offender would
   grow.

---

## 6. Telemetry Inventory (record only; no raw text, paths or prompts)

| Event | Producer | Fields |
|---|---|---|
| `cowboy.capability.refused` | T1 `capability_exposure.rs` | capability, code, provider, run_mode |
| `cowboy.code.post_edit_observation` | T2 `effectiveness.rs` | provider, run_mode, mode, files, introduced_errors, introduced_warnings, escalated, compute_ms, delivered |
| `cowboy.code.post_edit_followup` | T2 `effectiveness.rs` | provider, run_mode, mode, resolved, persisted, edits_between, elapsed_ms |
| `cowboy.mcp.call` buckets | T2 `telemetry_types.rs` | extended closed vocabularies (D13) |
| `cowboy.notice.drain` | T3 `drain_metrics.rs` | session_id, kind, coalescable_behind |
| `cowboy.call.finished` | T4 `runner/outcome.rs` | D19 fields |
| `cowboy.call.preflight` | T5 `coordinator.rs` | outcome, detail |

---

## 7. Release Plan (not done by executors)

- **R1 — standing authorization (routine merge/deploy).**
  1. After T1–T4 are integrated, merged with the latest `origin/main`, and
     `nix develop -c just check-compact` passes on that exact commit: push to
     `origin/main`, build `.#matrix-controller-release` from the clean commit,
     activate it through the machine-owned Matrix component activator, and
     verify the component receipt, `/healthz`, `/version` and Machine presence.
     Then verify from sessions: `matrix_status` omits
     `commands`/`subagents`/`swarm`/`workflows` for a Codex and a Claude
     session and keeps `commands`/`subagents` for an Antigravity remote
     session; `help("index")` no longer lists the disabled operations; a Codex
     `commands.start` returns `native_background_preferred`.
  2. After T7 is integrated (same gate rule): publish and install the `review`
     and `antigravity` Plugin versions T7 prepared, following
     `.agents/skills/release-cowboy-plugin/` and
     `docs/agent-driven-plugin-release.md`; report the Catalog and installation
     receipts.
  3. T5's Controller half may ship in any later Controller release; it stays
     dormant until R2.
- **R2 — owner confirmation required before starting.** The Machine release
  that advances the `cowboy-workers` pin (a worker generation change) on the
  owner's chosen Machines, following
  `docs/machine-worker-pin-advance-runbook.md`; it activates T5's target handler
  and T6's worker mapping. Then the `codex` Plugin release T6 prepared.
- **Shadow window.** After R1, collect `cowboy.code.post_edit_*`,
  `cowboy.call.*`, `cowboy.notice.drain` and `cowboy.capability.refused` for
  7 days; decide post-edit injection (per selector) and coalescing from data.

---

## 8. Tasks

Executors start in their own worktree from `origin/main`; each first merges the
commit its brief names (`sessions.delegate` `base:{commit}`), which always
contains this plan. Executors never review their own work and never sign,
publish, install, release or deploy. Only T6 and T7 change Plugin sources and
versions (F22).

```text
id: T1
goal: One capability policy (Provider × run-mode Service selectors + per-session override + hard invariants) decides the defaults for commands, subagents, swarm, workflows, code reads/extras and post-edit; matrix_status omits what is off; creation verbs are refused with fixed native pointers; the owner can override per session; the Antigravity remote freeze is documented.
owns:
  - src/config.rs (PatternSyntax::CapabilitySelector)
  - src/config/schema.rs, src/config/tests.rs, config/cowboy-service.example.toml (regenerated)
  - components/server-runtime/src/server/capability_exposure.rs (new; may become capability_exposure/ with tests.rs) and its `mod` line in components/server-runtime/src/server.rs
  - components/store/src/model/settings_keys.rs (SESSION_CAPABILITIES_PREFIX)
  - components/server-runtime/src/server/session_context/inheritance.rs (copy the override)
  - components/server-runtime/src/agent_api/control.rs (catalog entries tools.capabilities, tools.capabilities_set)
  - components/server-agent-api/src/server/agent_api/control.rs (op → route mapping, tools_widening case)
  - components/server-agent-api/src/server/agent_api.rs (status() only)
  - components/server-agent-api/src/server/agent_api/command_actions.rs, subagent_actions.rs, swarm_actions.rs, workflow_actions.rs
  - components/server-runtime/src/server/swarms.rs, components/server-runtime/src/server/workflows.rs (creation gates only)
  - components/server-routes/src/lib.rs (session_tool_routes: add `/api/sessions/{id}/capabilities` GET/PUT beside `/api/sessions/{id}/tools`)
  - docs/antigravity-remote-freeze.md (new), docs/configuration.md (new section + "Current settings" rows), docs/INDEX.md
depends_on: []
context:
  - First step: git merge --no-edit <plan commit>.
  - Read docs/design/native-first-capability-exposure-plan.md §0, §1, §3, §4.1 (D1–D8), §5.
  - Read docs/configuration.md "Adding a setting"; src/config.rs Kind/PatternSyntax; src/config/schema.rs; components/server-runtime/src/server/agent_tools.rs (session/configure_session handlers, override_widens); send_delivery.rs set_policy (CAS pattern); components/server-agent-api/src/server/agent_api.rs status(); command_actions.rs (commit 1f2ab4890's native refusal); subagent_actions.rs; swarm_actions.rs; workflow_actions.rs; swarms.rs:400-415; workflows.rs:340-350; components/store/src/model/settings_keys.rs.
decided:
  - D1–D5, D7, D8 and the status bullet of D6 exactly as written (key names, defaults, selector grammar, document shape, CAS, widening rule, refusal codes and messages, creation-verb list).
  - capability_exposure.rs imports none of swarms, workflows, subagents, background_commands, agent_api; callers AND the policy with their existing readiness checks.
  - Regenerate the example with: "$(nix develop -c just test-graph-bin cowboy)" config init --scope service --print > config/cowboy-service.example.toml (after a test-rust-filter build), and add the keys to the typed-key test.
  - HTTP handlers for tools.capabilities(_set) live in capability_exposure.rs, authenticated like agent_tools::session/configure_session (404 for an invisible session).
  - Help/SDK filtering, the help revision and Antigravity proxy behaviour are NOT in this task (T3; proxy unchanged). Do not touch src/agent_mcp.rs, SessionTools, managed-call records or any file under plugins/, components/provider-runtime/ or third_party/.
  - Tests to add or update: selector parsing and matching; defaults for codex native/remote, claude-code remote, antigravity remote/native, grok; hard invariants; override precedence and `null` clearing; CAS conflict; Agent API widening refused for any target; owner HTTP widening allowed; status omission (absent keys, subagents.worktrees kept when on); creation-verb refusals with existing-record read/stop still working; inheritance copy with revision 0; the existing command_actions test updated for the new grok/xai default.
verify:
  - nix develop -c just test-rust-filter capability_exposure
  - nix develop -c just test-rust-filter agent_api
  - nix develop -c just test-rust-filter agent_tools
  - nix develop -c just test-rust-filter command_actions
  - nix develop -c just test-rust-filter config
  - nix develop -c just structure-check
  - nix develop -c just docs-index-check
  - nix develop -c just check-compact
stop_only_if:
  - Avoiding a module cycle would require moving types across crates (not just into a new contract module).
  - An existing test pins an explicit `"enabled": false` status key for a consumer outside this repository.
executor: codex/sol-6-2-max — Service schema, permission widening, settings registry and four action domains across three crates.
```

```text
id: T2
goal: code.* reads and extras obey the policy; post-edit diagnostics run in Off/Shadow/Inject modes with Shadow (observe, never deliver) as the default on every path; effectiveness and mcp.call telemetry are recorded.
owns:
  - components/server-agent-api/src/server/agent_api/code_reads.rs
  - components/server-agent-api/src/server/agent_api/code_reads/codex_push.rs, post_edit.rs, post_edit_inspect.rs, deliveries.rs
  - components/server-agent-api/src/server/agent_api/code_reads/effectiveness.rs (new)
  - components/store/src/store/experiments/telemetry_types.rs, components/store/src/store/experiments/tests.rs
depends_on: [T1]
context:
  - First step: git merge --no-edit <integration commit containing T1>.
  - Read plan §3, §4.2 (D9, D10, D12, D13), §6.
  - Read code_reads.rs read()/check()/post_edit()/post_edit_value(); code_reads/post_edit.rs; post_edit_inspect.rs; codex_push.rs (note(), deliver()); deliveries.rs; telemetry_types.rs:190-290; plugins/claude-code/runtime/mod-bridge.mjs /post-edit handling (read only, to confirm deliver:false yields no note).
decided:
  - D9, D10, D12, D13 exactly as written; capability_exposure::policy(state, meta) is the only source of the post-edit mode and the code switches.
  - Shadow computes the same value (baseline commit included), forces deliver=false, never calls deliveries::begin or send_delivery, and keeps today's reply shape (no new fields).
  - Off: post_edit_inspect replies Refused{reason:"disabled"}; code.post_edit returns {"deliver":false,"files":[],"truncated":false}; codex_push skips observation.
  - effectiveness.rs is called synchronously from each observation site with the computed value and never awaits or blocks.
  - Do not touch plugins/, components/provider-runtime/ or third_party/.
verify:
  - nix develop -c just test-rust-filter code_reads
  - nix develop -c just test-rust-filter post_edit
  - nix develop -c just test-rust-filter codex_push
  - nix develop -c just test-rust-filter telemetry_types
  - nix develop -c just structure-check
  - nix develop -c just check-compact
stop_only_if:
  - A Claude bridge or worker path treats a Projected payload with deliver:false as an error (would need a worker change).
executor: codex/sol-6-2-medium — localized to the code_reads module and one telemetry file, with a complete specification and deterministic tests.
```

```text
id: T3
goal: Every help and SDK surface is filtered by the session's exposure and carries an exposure-aware revision; model-facing help presents exactly two delegation verbs; calls.start accepts review scope; the review policy is compact and on demand; executors are no longer pointed at commands.read; the delivery-mode decision is documented; notice drains are measured.
owns:
  - components/server-runtime/src/agent_api.rs (HelpExposure, filtered help/help_for_profile/index/read/actions/exact cards, SDK_PARTS, CODE_* split, revision_for, two-verb ACTION_SDK/CALLS_SDK/REVIEW_COMPACT_SDK copy)
  - components/server-agent-api/src/server/agent_api.rs (pass exposure into help, status_view revision, call_error invalid_help hint)
  - components/server-agent-api/src/server/agent_api/manifest.rs (filtered Blitz help)
  - components/server-agent-api/src/server/agent_api/actions.rs
  - components/server-agent-api/src/server/agent_api/control/delegate.rs
  - components/server-runtime/src/agent_api/control.rs (queue.submit description sentence)
  - components/server-runtime/src/server/managed_calls/selection.rs (GUIDANCE and its test)
  - components/server-runtime/src/server/managed_calls/coordinator.rs (calls.capabilities JSON only)
  - src/core/hub_queue.rs (one call site), src/core/hub_queue/drain_metrics.rs (new)
  - docs/sessions-delegate.md, docs/review-routing.md, docs/agent-api.md (only where they restate the changed help or verbs; docs/managed-agent-calls.md belongs to T4)
depends_on: [T1]
context:
  - First step: git merge --no-edit <integration commit containing T1>.
  - Read plan §4.1 D6, §4.3 D16–D17, §4.5 (D20, D21).
  - Read components/server-runtime/src/agent_api.rs whole SDK section (help, help_for_profile, exact_operation_help, sdk!, revision, ACTION_SDK, CALLS_SDK, REVIEW_COMPACT_SDK, tests incl. the_resident_surface_stays_small); components/server-agent-api/src/server/agent_api.rs help()/status_view()/call_error() and SessionHost discovery (~840-880); manifest.rs build_manifest/blitz_help; actions.rs call_action_from_input (~306-450); components/wire/src/managed_calls.rs review_instruction; selection.rs GUIDANCE and selection/rounds.rs constants; coordinator.rs:800-820; src/core/hub_queue.rs drain_head_inner (~370-430).
decided:
  - D6 (all bullets except status omission), D17, D20, D21 exactly as written. HelpExposure is computed once per SessionHost from capability_exposure::policy AND readiness (the same booleans status() uses for commands/subagents/swarm/workflows; policy only for code_reads/code_extras).
  - selection::GUIDANCE ≤ 1,024 bytes, asserted by a test; calls.capabilities() gains round_budgets (values read from the enforcing constants) and fable_requires_user_request:true.
  - calls.start with purpose review/design_review plus any of focus/task/base/fresh builds a Request identical to review.start's for the same arguments except request_id (test compares them); calls.start keeps its own operation-id derivation.
  - Two verbs only in help; review.start appears only in help("review") as an alias line; sessions.create/queue.submit/CLI stay documented in control.describe and CLI help.
  - drain_metrics.rs takes the queue slice and returns the count; hub_queue.rs gains only the call and the tracing event.
  - Do not touch plugins/, components/provider-runtime/ or third_party/.
verify:
  - nix develop -c just test-rust-filter agent_api
  - nix develop -c just test-rust-filter manifest
  - nix develop -c just test-rust-filter actions
  - nix develop -c just test-rust-filter selection
  - nix develop -c just test-rust-filter hub_queue
  - nix develop -c just structure-check
  - nix develop -c just check-compact
stop_only_if:
  - Making calls.start build the review.start request would change the canonical digest of an existing review.start request (it must not).
executor: codex/sol-6-2-medium — broad but mechanical once D6/D17 fix every text and rule; the subtle parts (request equivalence, filtered manifest) have explicit tests.
```

```text
id: T4
goal: Managed calls stop misreporting provider safety refusals, base-bound reviews stop discarding completed findings as incomplete, partial findings are surfaced, and every terminal call is recorded with cost and duration.
owns:
  - components/server-runtime/src/server/managed_calls/runner.rs (classification hook only)
  - components/server-runtime/src/server/managed_calls/runner/outcome.rs
  - components/wire/src/managed_calls/review.rs
  - components/store/src/managed_calls/notice.rs (call_notice only)
  - docs/managed-agent-calls.md (refusal and contract v2 sections)
depends_on: []
context:
  - First step: git merge --no-edit <plan commit>.
  - Read plan §0 F1/F2/F11, §1 E1/E2, §4.3 D14, D15, D19.
  - Read runner.rs:1238-1340 (completion classification); runner/outcome.rs; review.rs prompt()/input_contract(); components/wire/src/managed_calls.rs review_instruction; notice.rs call_notice/input_hint; result_window.rs (already keeps structured results for failed calls).
decided:
  - D14, D15, D19 exactly as written. No Record field, no repair turn, no new error code (refusal + detail cyber_flag).
  - The refusal check precedes review_output_truncated, image, structured_output_invalid and review_incomplete classification.
  - runner.rs gains only the call into outcome.rs; logic and tests live in outcome.rs, review.rs and notice.rs.
  - Tests: flagged text → Failed refusal/cyber_flag for analysis, review and design_review; non-flag invalid JSON stays structured_output_invalid; prompt() leaves v1- and v2-suffixed instructions unchanged and appends v2 otherwise; review_instruction appends v2; notice texts; cowboy.call.finished emitted once per terminal call.
  - Do not touch input_hint (T5 extends it).
verify:
  - nix develop -c just test-rust-filter managed_calls
  - nix develop -c just test-rust-filter review
  - nix develop -c just test-rust-filter notice
  - nix develop -c just structure-check
  - nix develop -c just check-compact
stop_only_if:
  - The cyber flag reaches the runner through a field other than the final text (report where it arrives).
executor: codex/sol-6-2-medium — localized classification and text changes with exact strings.
```

```text
id: T5
goal: calls.start refuses missing bases, unusable context files and empty review snapshots before admission when the target Machine supports Protocol 64, without changing behaviour for older Machines.
owns:
  - components/wire/src/machine_protocol/execution.rs, components/wire/src/machine_protocol.rs
  - components/wire/src/machine_command_protocol.rs (only if actions are enumerated there)
  - components/store/src/managed_calls/snapshot.rs (preflight fn + tests)
  - components/machine/src/machine_cli/execution.rs (handler)
  - components/server-runtime/src/server/managed_calls/coordinator.rs (start path) and the coordinator/ submodules it needs
  - components/store/src/managed_calls/notice.rs (input_hint only)
  - protocol fixtures regenerated by tools/generate-protocol-fixtures.ts
depends_on: [T3, T4]
context:
  - First step: git merge --no-edit <integration commit containing T3 and T4>.
  - Read plan §4.3 D18, §5 item 5, §7 R2.
  - Read snapshot.rs (capture and its refusal codes); execution.rs Action/Response; machine_cli/execution.rs:540-600; runner.rs child_round() and PrepareManagedRound handling (~500-570); coordinator.rs start path around turn_budget::admit (~1030) and the Queued insert.
decided:
  - D18 exactly as written: Protocol 64, action/response shapes, check order and codes, 3 s deadline, proceed on timeout/old Machine, no row on refusal, cowboy.call.preflight event.
  - Skip the preflight for context-only asks (sessions context, no worktree) and image calls.
  - The target handler runs the checks on a blocking thread and never writes to the repository.
verify:
  - nix develop -c just protocol-contract-check
  - nix develop -c just test-rust-filter snapshot
  - nix develop -c just test-rust-filter coordinator
  - nix develop -c just test-rust-filter execution
  - nix develop -c just structure-check
  - nix develop -c just check-compact
stop_only_if:
  - Bumping MACHINE_PROTOCOL_VERSION breaks a golden test outside the owned paths that is not a regenerated protocol fixture.
executor: codex/sol-6-2-max — Machine protocol bump plus filesystem and symlink containment across target and Controller.
```

```text
id: T6
goal: A Codex session with a live native background (unified-exec) process reports it as background work, so Matrix refuses to hibernate or reclaim it, in native and remote mode; the Codex Plugin version and component release record the delta.
owns:
  - third_party/codex-acp/patches/ (new delta, exported only through tools/third-party.ts, with its upstream-style test)
  - plugins/codex/ version fields (plugin.json and provider.json) and any file the Codex Plugin version rule requires
  - components/registry.json (append exactly one component release), components/worker-registry-input.json
  - src/acp.rs (Codex session_info_update _meta.cowboyBackgroundTasks → native_background_tasks), src/acp_session_conformance_tests.rs
  - docs/claude-autonomous-activity.md (add a Codex section) and plugins/codex/runtime/README.md if it lists deltas
depends_on: []
context:
  - First step: git merge --no-edit <plan commit>.
  - Read plan §1 E3, §4.4 D22, §0 F22, §5 item 5; docs/third-party.md; docs/claude-autonomous-activity.md; docs/plugin-components.md (component registry rules).
  - Use commit dd22b0197 as the template for a Plugin version bump plus one appended component release (bun tools/check-plugin-components.ts --print-closure prints the candidate closure).
  - Read src/acp.rs handle_native_background_tasks/report_background_tasks (~3840-3870) and how session_info_update _meta is parsed (third_party/codex-acp/patches/0008-cowboy-prompt-suggestions.patch is the model); src/supervisor.rs:1150-1165; components/server-runtime/src/server/session_reclaim.rs choose().
  - Inspect the codex app-server protocol used by codex-acp 2.13.0 / codex 0.172 (nix develop -c bun tools/third-party.ts checkout codex-acp) for background process lifecycle notifications or a list request.
decided:
  - D22 exactly as written: tracking source (a) else (b); count only unified-exec processes, never MCP servers; publish only on change and 0 at close.
  - The worker accepts the field only for providers `codex` and `codex-*`, clamps to u32, and the existing worker-restart reset sets it to 0.
  - A conformance test shows a session_info_update carrying an unknown _meta key is ignored without error.
  - Bump only the Codex Plugin patch version; codex-deepseek is untouched. Do not sign, publish or install.
verify:
  - cd dist/third-party/codex-acp && npm ci && npm test (inside nix develop; record the command and result)
  - nix develop -c bun tools/third-party.ts check
  - nix develop -c just plugin-check
  - nix develop -c just test-rust-filter acp_session_conformance
  - nix develop -c just test-rust-filter session_reclaim
  - nix develop -c just check-compact
stop_only_if:
  - codex app-server offers neither (a) nor (b); report the exact protocol evidence.
executor: codex/sol-6-2-max — third-party delta workflow, external protocol investigation, worker event mapping on the hibernation path and a component release record.
```

```text
id: T7
goal: The review Plugin carries the one-line resident pointer and Antigravity stops waiting inline after edits, with the Plugin versions and component release recorded for publication.
owns:
  - plugins/review/contract.json, plugins/review/plugin.json
  - components/provider-runtime/packages/antigravity-acp/launch.mjs and its package.json, plus the test that covers the default inline wait (add one if none exists)
  - components/provider-runtime/package.json, components/provider-runtime/lock.json
  - plugins/antigravity/ version and integrity fields (plugin.json, provider.json)
  - components/registry.json (append exactly one component release on top of T6's), components/worker-registry-input.json
depends_on: [T6]
context:
  - First step: git merge --no-edit <integration commit containing T6>.
  - Read plan §0 F9/F17/F22, §4.2 D11, §4.3 D16.
  - Use commit dd22b0197 as the template (it bumped cowboy.provider-runtime, cowboy-antigravity-acp and antigravity and appended one component release).
decided:
  - D11 and D16 exactly as written (guidance text byte-for-byte).
  - Patch bumps: review 1.0.22 → 1.0.23 (1.0.22 is already published with f3018051d's guidance; never republish different bytes under it); cowboy-antigravity-acp, cowboy.provider-runtime and antigravity one patch each above their current values (antigravity 0.2.64 is published); every other Plugin keeps its version and closure.
  - Do not sign, publish or install.
verify:
  - nix develop -c node --import ./tools/register-memory-client.mjs --test components/provider-runtime/packages/antigravity-acp/post-edit.test.mjs
  - nix develop -c just plugin-check
  - nix develop -c just check-compact
stop_only_if:
  - The component rules force a version bump of a Plugin other than review and antigravity.
executor: codex/sol-6-2-medium — two exact text changes plus mechanical version and registry bookkeeping with a template commit.
```

---

## 9. Dispatch Order

- **Wave 1 (parallel):** T1, T4, T6 (disjoint ownership).
- **Wave 2 (after T1 is integrated):** T2 and T3 in parallel (disjoint).
- **Wave 3:** T5 after T3 and T4 are integrated; T7 after T6 is integrated
  (T5 and T7 are disjoint and may run in parallel).
- Integration happens on the planner's branch in dependency order; each
  dependent brief names the integration commit to merge first. Before every
  release in §7, the integrated commit is merged with the latest `origin/main`
  and passes `nix develop -c just check-compact`.
- Post-implementation review: one code review of T1 (risk high: permission
  widening and configuration schema) by a model family different from the
  executor, before R1. The other tasks rely on their deterministic gates.
