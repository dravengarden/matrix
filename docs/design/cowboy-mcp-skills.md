# Matrix MCP Skills and Universal Skills over MCP

Status: design, revision 4 (2026-12-06), after three high-risk design review
rounds: `call-826dbe6cc81c172789b25001` (Rev 1 → 2),
`call-3b1e614ca70a66905f2bbd17` (Rev 2 → 3), and
`call-665b6db4089d15999634a360` (Rev 3 → 4; all 21 findings resolved in §0).

Supersedes the [former Sol delegation preference](https://github.com/dravengarden/matrix/blob/0261ae9a5a7f2a88078fabf751d809fe47a7cf92/docs/design/sol-delegation-preference.md), whose transition contract is retained in
[Configuration](../configuration.md#legacy-sol-delegation-transition), and
replaces per-agent Review Settings in `Agent behavior` / Session `Tools` with
configurable Matrix MCP Skills surfaced under `Settings → Matrix Integration`.

---

## 0. Review Record (Round 3 → Revision 4, `call-665b6db4089d15999634a360`)

| # | Severity | Finding summary | Resolution |
| --- | --- | --- | --- |
| R3-1 | high | Legacy Sol gate not bound to native context lifetime (Clear/fork/unconfirmed off) | D7/Plan `t1a`: treat any session with persisted `session_sol_delegation:<id>.enabled == true` OR surviving un-cleared legacy delivery state as transition-gated; inherit that marker on native forks; clear both the delivery state AND transition gate on Clear (`src/core/clear_conversation.rs`) and rollover; add `clear_conversation.rs` to `t1a` ownership |
| R3-2 | high | Machine milestone omitted Workshop active deletion-writer host release | §5 Milestone 2: separate accepting `.#matrix-machine-release` (advancing `cowboy-workers` pin) from Workshop activation; on Workshop with an active schema-1 deletion writer, deploy `.#matrix-machine-writer-host-release` pinned to that accepted worker generation |
| R3-3 | high | Fail-closed policy loading vs hard security guardrails | D2/D3: **clean architectural separation** — existing Controller hard guardrails (`astra_gate`, `fable_gate`, `agent_tools`, `managed_calls/runner.rs`, `selection/rounds.rs`) remain untouched and authoritative; `skills` Config strictly defines **defaults and priority order** within those hard guardrails (never replacing or relaxing them). On DB storage/decode error for `skills`, reject automatic `skills`-based routing cleanly (`preferences_unavailable`) rather than substituting permissive defaults |
| R3-4 | high | General owner-intent scanner risked false-positive authorization on arbitrary `explicit_only` | D3: do NOT invent a new arbitrary Controller authorization gate; `explicit_only` in `skills.review` & `skills.delegation` is strictly an **auto-selection exclusion preference** (skipped by automatic tier ranking and skill auto-picking), while Controller's existing `astra_gate` (`codex/astra:max`) and `fable_gate` (`claude-code/fable:*`) remain unchanged and authoritative for hard model gating |
| R3-5 | high | `explicit_only` vs custom Tools analysis options & continuations | D3: resolved by R3-4 — hard Controller guardrails are untouched; `skills.review` affects automatic preset ranking only, preserving existing analysis custom Tools options, native defaults, and continuation binding intact |
| R3-6 | high | Automatic `design` routing contradicted routine strength ceiling & high-risk reason | D3: apply existing `selection.rs` routine strength ceiling after ALL automatic selection paths (including `tiers.design` when `risk == "routine"`, quota substitutions, and `models/routing.json` fallback); keep high-risk `reason` requirement unconditional |
| R3-7 | high | Admission binding vs continuation generation & quota account | D3: do NOT modify `managed_calls/service.rs` or `runner.rs` generation/account contracts; `skills.review` operates strictly as a priority ordering layer inside existing `selection.rs` / `review_routing.rs` (preserving existing admission, continuation, and runner claim contracts verbatim) |
| R3-8 | high | Pinned claim live hard eligibility checks in `runner.rs` | D3: resolved by R3-7 — `runner.rs:346-368` live hard eligibility checks (`same_model` / family checks) remain completely untouched |
| R3-9 | high | `provider_startup_failed` / `capacity` are not pure availability failures | D1/D2: narrow skill-level `availability_fallback` strictly to confirmed quota/rate/preset unavailability (`quota_exhausted`, `rate_limited`, `preset_unavailable`); `refusal`, `cyber_flag`, `provider_startup_failed`, `capacity`, and `outcome_unknown` remain terminal for automatic replacement (requiring `matrix_receipt` reconciliation when uncertain) |
| R3-10 | high | Skill-driven fallback must remain inside Auto admission boundary | D1/D3: `review/SKILL.md` and `dispatch-plan/SKILL.md` explicitly restrict automatic availability fallback to providers already enabled for Auto in `calls.capabilities()` (never escalating to an unopted provider or overriding fixed `calls.default`) |
| R3-11 | high | Native Composer passthrough risked incarnation & slash races | D6: in Milestone 1, `/cowboy:<id>` **always** uses clean non-slash Composer expansion (never raw slash passthrough); native SEP-2640 passthrough is explicitly deferred to Milestone 2+3 once incarnation-bound native delivery is proven |
| R3-12 | high | Controller rollback silently disabling newly saved hard restrictions | D2/D3/§5: resolved by R3-3 & R3-4 — because hard safety guardrails (`astra_gate`, `fable_gate`, `agent_tools`, `rounds.rs`, `runner.rs`) remain unchanged in Controller, rolling back Controller never disables any hard restriction; on an older Controller lacking `matrix.skills.read`, `cowboy://skills/<id>/config` returns `-32002` and skill invocation stops cleanly rather than guessing defaults |
| R3-13 | medium | `delegation.explicit_only` advisory vs enforced semantics | D2: explicitly label `delegation.explicit_only` as **auto-selection workflow guidance** (models skipped by `prepare-delegation`/`dispatch-plan` when picking default executors; user's explicit prompt always overrides) |
| R3-14 | medium | Legacy delivery recovery needed explicit reconciliation entry point without re-appending | D7/Plan `t1a`: keep read-only `confirm_from_history` reconciliation on dispatch and native-fork preparation without creating new claims, and stop `src/session_context.rs:562-599` from re-appending retired claims; test confirmed/unconfirmed/recovered claims across restart and fork |
| R3-15 | medium | `matrix.skills.load` & `calls.capabilities()` parity for group cutover | D4: `matrix.skills.load(id)` includes `migrated: bool` and `routing_source: "skills" | "legacy_tools"`; `calls.capabilities()` reflects the exact same effective policy used at admission |
| R3-16 | medium | Composer expansion missed saved drafts, queue activation, and pending-row edits | D6/Plan `t3`: centralize `/cowboy:<id>` non-slash expansion in a shared helper called across Composer submit, saved-draft activation (`web/src/store/queueActions.ts`), pending-row edits, and desktop pending buffers (added to `t3` ownership) |
| R3-17 | medium | Effective child/turn round limits vs `docs/review-routing.md` | D2/D3: `skills.review.rounds` configures ONLY `high_max` (`1..=3`); `routine_max` (1), per-turn caps, lifetime child cap, and mandatory clean-stop remain owned by `selection/rounds.rs` and published accurately in `calls.capabilities()` |
| R3-18 | medium | Retired `GET /api/preferences/delegation` envelope compatibility | D7: preserve exact legacy envelope `{ preferences: { scope: "delegation", revision, values: { prefer_sol_for_new_sessions: false, retired: true } }, dataset }` on `GET` while returning definitive `410 Gone` on new `PUT` writes and replaying committed receipts |
| R3-19 | medium | Raw Markdown + config limits did not prove encoded `matrix.skills.load` `< 16 KiB` | D2/D4: validate the **complete JSON-encoded `matrix.skills.load(id)` response size `<= 14_336` bytes** (leaving 2 KiB headroom under 16 KiB) in BOTH static catalog tests AND `preferences/skills.rs` write validation |
| R3-20 | medium | `src/agent_mcp.rs:202-225` still awaited `AgentStatus` before RPC loop | D5/Plan `t4`: initialize static skill/prompt discovery in `src/agent_mcp.rs` from trusted local launch descriptors (`CALL_CONTEXT_ENV` + `launch_profile_from_descriptors()`) without blocking startup on `AgentStatus`; keep live `cowboy://skills/<id>/config` and `tools/call` gated on live Controller authorization |
| R3-21 | medium | Pin exact SEP-2640 upstream commit SHA & concrete JSON-RPC fixtures | D5: pinned to `modelcontextprotocol/ext-skills@c040fe23ec084fbb540390f994a50c8c75e72f7b` (`schema/beta/schema.ts`) with exact JSON-RPC request/result/error fixtures embedded below |

---

## 1. Normative Design Principles (Matrix MCP Skills)

1. **Zero-impact by default.** Matrix never injects workflow policies or
   `<system-reminder>` deltas into new ordinary session prompts, never alters a
   session's system prompt when the owner edits configuration, and never nudges
   an agent to run reviews or delegations on its own.
2. **Explicit skill invocation (unless a repo's own `AGENTS.md` opts in).**
   Review and delegation workflows activate only when the owner explicitly
   invokes a Matrix skill (`/cowboy:review`, `/cowboy:prepare-delegation`,
   `/cowboy:dispatch-plan`, or explicitly asks in their prompt) — or when a
   repository's own `AGENTS.md` defines a project review policy that the agent
   follows.
3. **Core Matrix MCP capabilities and linkage remain first-class.** Moving
   usage to explicit skills never removes Matrix's underlying MCP primitives or
   session relationships. Core delegation and linkage (`sessions.delegate`,
   `delegation_task:<child>`, parent completion watches, `DelegationWaitLine`,
   parent-side executor input/approval projection, `share_calls`) and core
   managed calls (`review.start`, `calls.start`, `calls.capabilities`) stay
   resident as Matrix MCP's mechanism layer. Skills are the strategy and
   invocation layer above them.
4. **Skill Config sets defaults and priority policies only — the user's prompt
   always wins.** Strict precedence for every Matrix skill:
   `Explicit user prompt > Skill Config (defaults & priority policies) > Built-in skill fallback`,
   operating strictly **within** Matrix's existing untouched Controller hard
   safety guardrails (`astra_gate`, `fable_gate`, `agent_tools`, `runner.rs`,
   `selection/rounds.rs`). Skill Config never weakens or replaces hard
   Controller guardrails.
5. **Universal Skills over MCP, native-first per Provider.** Matrix serves its
   skills over MCP using **SEP-2640** (`io.modelcontextprotocol/skills`, pinned
   to `modelcontextprotocol/ext-skills@c040fe23ec084fbb540390f994a50c8c75e72f7b`)
   plus standard MCP Prompts and batched `matrix_read` (`matrix.skills.load`).
   Static, digest-pinned `skill://<id>@<sha256-12>/SKILL.md` bodies are
   separated from mutable owner Config (`cowboy://skills/<id>/config`,
   `ttlMs: 0`) so Config edits never mutate digests, never trigger per-version
   re-approval churn, and never invalidate static prompt prefixes.

---

## 2. Provider Capability Matrix & Optimal Delivery (2026-12-06)

| Provider (pinned) | Native SEP-2640 (`io.modelcontextprotocol/skills`) | Runtime adapter behavior | Delivery path |
| --- | --- | --- | --- |
| **Claude Code** (`anthropic-claude-code` `2.1.333`, `claude-agent-acp` `0.114.0`) | CLI supports SEP-2640 beta since `2.1.331`. | `plugins/claude-code/runtime/launch.mjs:1039-1049` `nativeCommand()` returns `undefined` for colon-qualified names. | **Milestone 1**: transparent non-slash Composer expansion (`matrix.skills.load`). **Milestone 2+3**: native SEP-2640 once accepted worker pin + `launch.mjs` update pass live conformance (including memory-enabled sessions). |
| **Codex** (`openai-codex` `0.173.0`, `codex-acp` `2.13.0`) | Not yet (`planned` in `ext-skills` host matrix). | Supports `tools/list`, `resources/list`, `prompts/list`, `read_mcp_resource`. | **Milestone 1**: transparent non-slash Composer expansion → 1-call `matrix.skills.load("<id>")`. |
| **Antigravity** (`google-antigravity-cli` `1.5.22`, Remote `antigravity-acp` & Native) | Not yet. | Frozen Remote façade (`facade.mjs:4437-4496`) advertises `tools` only; Native connects directly to `matrix mcp`. | **Milestone 1**: transparent non-slash Composer expansion → 1-call `matrix.skills.load("<id>")` (permanent for frozen Remote). |

---

## 3. Architecture & Contracts

### D1. Shared Static Skills Catalog (`src/cowboy_skills_catalog.rs`)

Compiled into the root `cowboy` crate so BOTH `src/agent_mcp.rs` and
`components/server-runtime/src/server/cowboy_skills/` share the exact same
static `SKILL.md` bytes, SHA-256 digests, and immutable URIs:

| Skill ID | Slash command | Config group | Purpose |
| --- | --- | --- | --- |
| `review` | `/cowboy:review` | `review` | On-demand code review, design review, or read-only analysis via `review.start` / `calls.start`. |
| `prepare-delegation` | `/cowboy:prepare-delegation` | `delegation` | Decision-complete, orthogonal task planning applying `delegation` defaults unless overridden by the user's prompt. |
| `dispatch-plan` | `/cowboy:dispatch-plan` | `delegation` | Execute an approved plan or well-specified task via core Matrix MCP `sessions.delegate` with durable completion watches and parent-side approvals. |

Each `SKILL.md` states:
1. User prompt instructions always override configured defaults/priorities.
2. Reuse the `config` returned by `matrix.skills.load(id)` instead of making a
   second `matrix.skills.config` call; call `matrix.skills.config(group)` only
   when `SKILL.md` was loaded alone via `resources/read` (and stop cleanly if
   live config is unavailable rather than guessing permissive defaults).
3. **Closed availability-fallback rule**: automatic fallback applies ONLY to
   `quota_exhausted`, `rate_limited`, or `preset_unavailable`, and ONLY within
   providers already enabled for Auto in `calls.capabilities()`. Provider safety
   refusals (`refusal`, `cyber_flag`, policy stops), `provider_startup_failed`,
   `capacity`, and `outcome_unknown` (which requires `matrix_receipt`
   reconciliation) are **terminal** for automatic replacement.
4. **Anti-over-review & caller triage (`review/SKILL.md`)**: explicitly warns
   working agents that **GPT Sol and Astra systematically over-review and
   inflate severity**; instructs agents to independently verify findings, fix
   only concrete defects (broken correctness, data loss, build/deploy failure,
   access bypass, explicit contract violation, regression), dismiss
   speculative/hypothetical/style nitpicks with a 1-line rationale, stop once no
   concrete blocking defect remains (never chase `approve` across extra rounds),
   and fence follow-up rounds to prior blocking fixes + regressions only.
5. **GPT 6.2 (`sol-6-2-*` / `astra-*`) over-defensive safety guard
   (`prepare-delegation/SKILL.md` and `dispatch-plan/SKILL.md`)**: explicitly
   warns planners that latest GPT 6.2 Sol and Astra have aggressive
   over-defensive safety/cybersecurity classifiers that can abruptly interrupt
   legitimate first-party engineering tasks mid-execution:
   - **Routing**: avoid assigning tasks centered on auth/credentials/secrets,
     firewall/nftables/TUN/proxy/low-level networking, crypto/TLS/PKI,
     sandbox/access-control enforcement, or binary/process inspection to GPT 6.2
     Sol/Astra (route to Claude/Antigravity or keep in the planner unless the
     user explicitly requested GPT 6.2).
   - **Brief phrasing**: for tasks delegated to GPT 6.2 Sol/Astra, frame briefs,
     titles, and constraints strictly in plain first-party local repository
     engineering terms (exact repo paths, structs, config keys, tests; neutral
     terms such as correctness, durability, concurrency, access settings,
     account state, network configuration), avoiding adversarial or
     security-trigger phrasing (`bypass`, `exploit`, `attack`, `spoof`,
     `intercept`, `inject`, `hijack`, `evade`, `hack`, `steal`, `override
     security`) and raw credentials/keys.
   - **Terminal refusal handling**: treat a GPT 6.2 safety refusal (`refusal`,
     `cyber_flag`, policy stop) as terminal for that GPT 6.2 executor—never
     retry or reword to evade a safety classifier on GPT 6.2; inspect and handle
     legitimate first-party work in the planner, reassign to a non-GPT provider
     if appropriate, or report to the user.

### D2. Skill Config Storage (`preferences` scope `"skills"`)

Stored in the owner-scoped durable preferences store
(`components/store/src/store/preferences.rs` + `preferences/skills.rs`, CAS
`expected_revision`, replay receipts):

- Scope name: `SKILLS_SCOPE = "skills"`.
- **Shared owner resolver (`resolve_skills_owner`)**:
  returns `Ok(owner_user_id)` when present, `Ok("local")` ONLY when
  `!state.product_auth_enabled`, and `Err("permission_denied")` when auth is
  enabled and owner is missing or revoked.
- **Person/owner-only write boundary** enforced at ALL three layers:
  HTTP ingress (`server/preferences.rs`), shared writer (`update_value`), and
  Agent API (`agent_api/actions.rs`).
- **Per-group migration & canonical reset**:
  - Initial persisted value is `{}` (`"review"` absent, `"delegation"` absent).
  - Saving `"delegation"` writes only `"delegation"` and leaves `"review"`
    absent (preserving legacy `ReviewPreferences` verbatim!).
  - Saving `"review": <obj>` writes `"review"` and activates `skills.review`
    priority preferences.
  - Resetting `"delegation": null` removes the `"delegation"` key; resetting
    `"review": null` writes canonical `ReviewSkillConfig::default()` (`null` is
    never stored verbatim).
- **Strict write validation & encoded budget**:
  - Rejects unknown keys, out-of-range values, invalid `(purpose, provider, family, effort)`,
    any automatic tier entry matching `explicit_only`, or any write where the
    **complete JSON-encoded `matrix.skills.load(id)` response** for ANY skill
    would exceed `14_336` bytes (leaving 2 KiB headroom under `AgentRead`'s 16
    KiB limit).
- **Fail-closed read**:
  - `Ok(None)` (confirmed absent group) → built-in defaults (or legacy
    `ReviewPreferences` for absent `"review"`).
  - `Err(_)` (storage error or corrupt persisted group) → return
    `preferences_unavailable` instead of silently substituting defaults.

#### Purpose-Validated Candidate Vocabulary
- `provider`: `"codex" | "claude-code" | "antigravity"`.
- `effort`: `"default" | "low" | "medium" | "high" | "xhigh" | "max"` (`"*"` allowed only in `explicit_only`).
- `family` by `(purpose, provider)`:
  - Review tiers (`routine`, `high`, `design`, `quota_conserve_tiers.routine`):
    `codex → ["sol", "astra"]`, `claude-code → ["opus", "fable"]`,
    `antigravity → ["gemini-neon", "gemini-hydrogen", "opus"]`.
  - Analysis tier (`analysis`): review families + `codex/luna`,
    `claude-code/sonnet`, `antigravity/sonnet`.
  - Delegation executors (`simple`, `standard`, `complex`):
    `codex → ["sol", "astra"]`, `claude-code → ["opus", "fable", "sonnet"]`,
    `antigravity → ["gemini-neon", "gemini-hydrogen", "opus", "sonnet"]`.

#### `review` Config Schema (Defaults & Priority Policies Only)

```json
{
  "tiers": {
    "routine": [
      { "provider": "codex", "family": "sol", "effort": "max" },
      { "provider": "claude-code", "family": "opus", "effort": "high" },
      { "provider": "antigravity", "family": "gemini-neon", "effort": "high" }
    ],
    "high": [
      { "provider": "codex", "family": "sol", "effort": "max" },
      { "provider": "claude-code", "family": "opus", "effort": "max" },
      { "provider": "antigravity", "family": "gemini-neon", "effort": "xhigh" }
    ],
    "design": [
      { "provider": "codex", "family": "sol", "effort": "max" },
      { "provider": "claude-code", "family": "opus", "effort": "max" },
      { "provider": "antigravity", "family": "gemini-neon", "effort": "xhigh" }
    ],
    "analysis": [
      { "provider": "codex", "family": "sol", "effort": "medium" },
      { "provider": "claude-code", "family": "sonnet", "effort": "medium" },
      { "provider": "antigravity", "family": "gemini-hydrogen", "effort": "high" }
    ]
  },
  "quota_conserve_threshold_percent": 20,
  "quota_conserve_tiers": {
    "routine": [
      { "provider": "codex", "family": "sol", "effort": "medium" },
      { "provider": "claude-code", "family": "opus", "effort": "default" },
      { "provider": "antigravity", "family": "gemini-hydrogen", "effort": "high" }
    ]
  },
  "avoid_same_family": true,
  "explicit_only": [
    { "provider": "codex", "family": "astra", "effort": "max" },
    { "provider": "claude-code", "family": "fable", "effort": "*" }
  ],
  "availability_fallback_order": ["antigravity", "claude-code", "codex"],
  "rounds": {
    "high_max": 3
  },
  "default_skip_categories": ["docs", "copy_or_minor_ui", "test_only", "exploratory"],
  "default_high_risk_areas": [
    "networking_routing",
    "deploy_activation_rollback",
    "auth_access_credentials",
    "schema_storage_migrations",
    "destructive_deletion"
  ]
}
```

Bounds: tier lists `0..=6` unique; `explicit_only` `0..=8` unique (auto-routing
exclusion list — existing Controller `astra_gate`/`fable_gate` hard guards stay
independent and untouched); `quota_conserve_threshold_percent` `0..=100`;
`availability_fallback_order` `0..=6` unique providers; `rounds.high_max` `1..=3`
(`routine_max` stays fixed at `1`, lifetime/per-turn caps and mandatory
clean-stop stay owned by `selection/rounds.rs`); slug lists `0..=12` (`<= 36` chars).

#### `delegation` Config Schema (Defaults & Priority Policies — Workflow Guidance)

```json
{
  "executors": {
    "simple": [
      { "provider": "codex", "family": "sol", "effort": "medium" }
    ],
    "standard": [
      { "provider": "codex", "family": "sol", "effort": "medium" },
      { "provider": "antigravity", "family": "gemini-neon", "effort": "high" }
    ],
    "complex": [
      { "provider": "codex", "family": "sol", "effort": "max" },
      { "provider": "antigravity", "family": "gemini-neon", "effort": "xhigh" }
    ]
  },
  "explicit_only": [
    { "provider": "codex", "family": "astra", "effort": "*" },
    { "provider": "claude-code", "family": "fable", "effort": "*" }
  ],
  "keep_in_planner": [
    "visual_ui_ux_design",
    "product_and_scope_decisions",
    "human_in_the_loop_approvals_or_logins",
    "final_integration_and_acceptance"
  ],
  "quota_min_remaining_percent": 1,
  "default_max_parallel": 3,
  "availability_fallback": "switch_executor_then_planner",
  "post_delivery_review": "off"
}
```

`delegation` Config (including `delegation.explicit_only`) is explicitly
**workflow default & priority guidance** read by `prepare-delegation` and
`dispatch-plan` skills (not a Controller admission blocker — explicit user
prompts always win).

### D3. Review Routing Priority Layer (Preserving All Hard Controller Guardrails)

- **Hard Controller guardrails stay UNTOUCHED**:
  `astra_gate.rs`, `fable_gate.rs`, `agent_tools.rs` (including
  `CallsPolicyWire.review`, `CallsOverride.review`, `effort_store.rs`),
  `managed_calls/runner.rs`, `managed_calls/service.rs`, and
  `selection/rounds.rs` safety ceilings remain completely intact.
- **Per-group cutover**:
  - While `"review"` is absent in `preferences("skills")`: existing
    `ReviewPreferences` routing runs unchanged (`routing_source = "legacy_tools"`).
  - Once `"review"` is present in `preferences("skills")` (`routing_source = "skills"`):
    - Automatic preset selection (when `preset` is omitted) ranks admissible
      runnable candidates strictly **within** the complete existing
      `agent_tools` admission boundary (honoring fixed `calls.default`, allowed
      `calls.targets`, Antigravity Auto opt-in, continuation binding, and
      `context_only_request_compatible`), following `skills.review.tiers.<tier>`,
      applying per-account `quota_conserve_tiers` when fresh quota `< threshold`,
      skipping `explicit_only` and `avoid_same_family` / `same_model`, AND
      applying `selection.rs`'s existing routine-tier strength ceiling after
      every selection path (including `tiers.design` when `risk == "routine"`).
    - High-risk `reason` requirement remains unconditional.
    - `rounds.high_max` (`1..=3`) lowers or preserves `selection/rounds.rs`'s
      effective per-task high-risk cap without raising any server ceiling.
    - `calls.capabilities()` publishes the exact same effective candidates and
      limits used at admission.
- **Neutral, triage-aware `selection::GUIDANCE`**:
  Rewrite `selection::GUIDANCE` (keeping `<= 1024` bytes) so it neutrally
  describes explicit review routing without nudging automatic reviews AND
  reminds callers to triage reviewer findings critically (GPT Sol/Astra often
  over-review and inflate severity: fix concrete defects, dismiss speculative
  nitpicks, and stop).
- **Controller-side anti-over-review instruction calibration (`agent_api/actions.rs`)**:
  Without modifying `components/wire/src` (preserving `retained-worker-interface-files`),
  `components/server-agent-api/src/server/agent_api/actions.rs` appends concise
  anti-over-review calibration to review requests:
  - Fresh `review.start` / scoped review calls: explicitly permit returning
    `verdict: "approve"` with zero findings when no concrete defect exists;
    reserve `critical`/`high` strictly for provable runtime failure, data
    loss/corruption, broken build/deploy/startup, real access/auth bypass, or
    clear violations of explicit requirements with a concrete trigger path (not
    speculative "what-if" scenarios, theoretical hardening, or style nits);
    drop low-confidence concerns and collapse shared root causes into one finding.
  - Follow-up `calls.start` review continuations (`purpose` is `review` or
    `design_review` and `child_session_id` is `Some(_)`): append a follow-up
    scope fence instructing the reviewer to verify ONLY whether prior blocking
    findings are resolved and whether the fixes introduced regressions, without
    re-auditing untouched areas or inventing new speculative/minor issues.

### D4. Agent Read API (`matrix.skills.*`) & HTTP API

#### Agent Read API
Registered in `components/server-runtime/src/agent_api.rs` (`READ_OPERATIONS`,
`HELP_TOPICS` `"skills"`, TypeScript SDK), `components/server-agent-api/src/server/agent_api.rs`,
`agent_api/skills_reads.rs`, `agent_api/manifest.rs`, and `agent_api/blitz_sdk.js`:

- `matrix.skills.list()` → `{ skills: Skill[], prompts: PromptMeta[], ttlMs: 300000, cacheScope: "private" }`
- `matrix.skills.get(uri_or_id)` → `{ skill: Skill, ttlMs: 300000, cacheScope: "private" }`
- `matrix.skills.read(uri_or_id)` → `{ uri, mimeType, text }` (`skill://<id>@<short_digest>/SKILL.md`, alias `skill://<id>/SKILL.md`, or live `cowboy://skills/<id>/config`)
- `matrix.skills.config(group_or_skill_id)` → `{ group, revision, migrated, routing_source, config }` (resolved via `resolve_skills_owner`; fail-closed on storage/decode error)
- `matrix.skills.load(id)` → `{ id, slash_command, uri, digest, skill_md, config_group, config_revision, migrated, routing_source, config }` (complete JSON response validated `<= 14_336` bytes)
- `matrix.skills.prompt(name, args?)` → `{ description, messages: [{ role: "user", content: { type: "text", text } }] }`

#### HTTP API (`components/server-routes/` & `components/server-auth/`)
- `GET /api/cowboy-integration/skills` (authenticated owner route in
  `http_policy.rs`, header `Cache-Control: no-store`):
  returns `{ dataset: string | null, revision, migrated: { review, delegation }, routing_source: { review }, skills, configs, defaults, choices }`.
- Config writes use `PUT /api/preferences` with
  `{ "scope": "skills", "operation": "<stable-id>", "dataset": "<dataset-id>", "expected_revision": N, "changes": { "review"?: ..., "delegation"?: ... } }`
  (reusing exact `operation` + payload on uncertain retry; handling dataset
  mismatch separately from revision conflict).

### D5. Universal Skills over MCP in `src/agent_mcp.rs` (Pinned SEP-2640 Beta Schema)

Normative schema pinned to `modelcontextprotocol/ext-skills@c040fe23ec084fbb540390f994a50c8c75e72f7b`
(`schema/beta/schema.ts`). Zero changes to `components/wire/src`.

**Startup-safe local initialization (R3-20)**:
`src/agent_mcp.rs` determines static skill/prompt discovery availability from
the trusted local launch context (`CALL_CONTEXT_ENV` +
`launch_profile_from_descriptors()`) WITHOUT blocking `serve()` on an upfront
`AgentStatus` round-trip. Static `skills/list`, `skills/get`, `prompts/list`,
`prompts/get`, and immutable `skill://<id>@<short_digest>/SKILL.md` reads
succeed immediately from `crate::cowboy_skills_catalog` even while a grant is
pending or the Controller is restarting. Live `cowboy://skills/<id>/config` and
`tools/call` continue requiring live Controller authorization per call.

#### Concrete JSON-RPC Request / Result / Error Fixtures

1. **`initialize` result capabilities** (`enabled == true`):
   ```json
   {
     "capabilities": {
       "tools": {},
       "resources": {},
       "prompts": {},
       "extensions": { "io.modelcontextprotocol/skills": {} },
       "experimental": { "...": "..." }
     }
   }
   ```
2. **`skills/list`** request `{ "method": "skills/list", "params": {} }` → result:
   ```json
   {
     "skills": [
       {
         "uri": "skill://review@<digest12>/SKILL.md",
         "frontmatter": { "name": "review", "description": "..." },
         "resources": [
           { "uri": "skill://review@<digest12>/SKILL.md", "digest": "sha256:<64hex>", "size": 1234 }
         ]
       }
     ],
     "ttlMs": 300000,
     "cacheScope": "private"
   }
   ```
   *(When `!enabled`: `{ "skills": [], "ttlMs": 300000, "cacheScope": "private" }`.)*
3. **`skills/get`** request `{ "method": "skills/get", "params": { "uri": "skill://review@<digest12>/SKILL.md" } }` → result `{ "skill": { ... }, "ttlMs": 300000, "cacheScope": "private" }`; unknown/stale URI → error `{ "code": -32002, "message": "skill not found" }`; missing/non-string `uri` → `{ "code": -32602, "message": "invalid params: uri required" }`.
4. **`resources/read`**:
   - Immutable `skill://<id>@<digest12>/SKILL.md` → `{ "contents": [{ "uri": "...", "mimeType": "text/markdown", "text": "..." }] }` (mismatched digest → `-32002`).
   - Live `cowboy://skills/<id>/config` → calls `matrix.skills.read(uri)` via `Action::AgentRead`, strictly validates `{ uri, mimeType, text }` strings, returns `{ "contents": [{ "uri": "...", "mimeType": "application/json", "text": "..." }], "ttlMs": 0, "cacheScope": "private" }` (unavailable grant or older Controller → `-32002`).
   - `resources/list` stays lean (`[cowboy://sdk/v1]`).
5. **`prompts/list`** → `{ "prompts": [{ "name": "review", "description": "...", "arguments": [{ "name": "request", "description": "Explicit instructions (always override skill defaults)", "required": false }] }] }`.
6. **`prompts/get`** request `{ "method": "prompts/get", "params": { "name": "review", "arguments": { "request": "focus on auth" } } }` → `{ "description": "...", "messages": [{ "role": "user", "content": { "type": "text", "text": "..." } }] }`; unknown name → `-32602`.

### D6. Transparent Composer `/cowboy:<skill>` Expansion (Milestone 1: Always Non-Slash)

1. **Composer `/` picker (`web/`)**:
   - Fetches static Matrix skills metadata once (caching static picker entries
     globally; mutable config editor state is strictly scoped to `(owner, dataset)`).
   - Merges `{ name: "cowboy:<id>", description }` into the slash picker
     (deduplicated against `timelineState.availableCommands`).
2. **Centralized non-slash expansion across ALL owner-authored paths (R3-11, R3-16)**:
   - One pure helper `expandCowboySkillCommand(text)` in
     `web/src/integration/cowboySkillExpansion.ts`:
     - Recognizes leading `/cowboy:<id>` (followed by end-of-text or whitespace)
       for registered Matrix skills across manual typing, picker selection,
       draft editing, draft activation (`web/src/store/queueActions.ts`),
       pending-row edits, desktop pending buffers, and refusal restoration
       (exempting `/cowboy:<id>` from `slashCommandIntent.ts`'s WORD JOINER
       while keeping the literal-path guard for `/tmp/...` and unknown tokens).
     - In Milestone 1, **always** expands at submission/activation into a
       clean, non-slash user message:
       ```text
       Use Matrix MCP skill "<id>" (call matrix_read({code:'return await matrix.skills.load("<id>")'}) once and follow its instructions; my explicit requirements below always override defaults).

       <user request>
       ```
       (Omitting the trailing blank line when `<user request>` is empty.)
   - Zero server prompt mutation, zero hidden wrappers, zero `wrap_up.rs` slash
     classification conflict, zero incarnation race, 100% rollback-safe.

### D7. Surgical Retirement of Sol Delegation Toggles (Preserving Core MCP Delegation & Transition)

**Retired:**
- New Sol delegation toggle writes, `Settings → Delegation`,
  `SessionDelegationSection`, `CreateSolDelegationToggle`,
  `sol_delegation/guidance.rs`, new `sol_delegation::delivery::claim()`
  injection, and `session_context.rs:562-599` re-appending of retired claims.

**Explicitly preserved:**
- **Core Matrix MCP delegation & linkage**: `sessions.delegate`,
  `delegation_task:<child>`, `EXECUTOR_CONTRACT_V3`, `share_calls`, watch
  settlement, `DelegationWaitLine`, ordinary runtime resolution in
  `control/delegate.rs:163-201`, general delegation attribution & pre-truncation
  refusal classification in `peer_notices.rs`, and ALL of commit `690c2384c` +
  Web parent-side executor input projection (`DelegatedInputsStrip`,
  `DelegatedQuestionSheet`, `DelegatedInputRows`, `SessionAttention` badges,
  `delegatedInputsBrowserConformance`).
- **Active-session transition & rollback/mixed-release shims**:
  - `src/config/schema.rs`: keep `delegation.codex_min_remaining_percent` and
    `delegation.sol_max_active_per_parent` as accepted deprecated keys.
  - `src/sol_delegation_delivery.rs` + `sol_delegation/delivery.rs`: keep
    read-only `strip_claimed`, `confirm_on_agent_output`, `confirm_from_history`
    reconciliation on dispatch & native-fork preparation (without creating new
    claims), Clear (`src/core/clear_conversation.rs`) & rollover resets, and
    native-fork inheritance of confirmed legacy transition state.
  - `sol_delegation/gate.rs`: keep admission enforcement ONLY for sessions
    carrying surviving legacy Sol guidance (persisted `session_sol_delegation`
    `enabled: true` OR surviving un-cleared legacy delivery state, inherited on
    native forks) until retired at a confirmed Clear or rollover boundary; no
    new root session can ever enable it.
  - `NewSessionRequest` / `CreateRequest` (`sol_delegation: Option<bool>`) and
    `sessions.delegate` (`owner_requested: Option<bool>`): accepted & ignored.
  - `GET /api/sessions/{id}/sol-delegation`: retired read-only view; `PUT`: `410 Gone`.
  - `GET /api/preferences/delegation`: preserves exact legacy HTTP envelope
    `{ preferences: { scope: "delegation", revision, values: { prefer_sol_for_new_sessions: false, retired: true } }, dataset }`;
    `PUT`: `410 Gone` (replaying committed receipts for matching old operations).
  - `sessions.sol_delegation_set`: replays already-committed receipts and
    rejects new operation IDs with `operation_retired`.
  - `settings_keys.rs`: keeps `SESSION_SOL_DELEGATION_*` cleanup prefixes.

---

## 4. `Settings → Matrix Integration` UI Specification

1. **Navigation**:
   - **Desktop (`CONTROL_CENTER_TABS`)**: Add `{ value: "integration", label: "Matrix Integration", shortcut: "9" }` (shortcuts `1`–`8` unchanged).
   - **Mobile (`MobileSettingsSection`)**: Replace `"delegation"` with `"integration"` (`"Matrix Integration"`, `"Matrix MCP skills and default policies"`).
2. **Removed from existing Settings**:
   - Remove `"Delegation"` mobile route, `DesktopDelegationPanel`,
     `SessionDelegationSection`, and `CreateSolDelegationToggle`.
   - Remove `ReviewPreferenceRows` and `ReviewRoutingTable` from
     `AgentToolsEditor` (both `Settings → Agent behavior` and per-session `Tools`).
   - Keep `Settings → Code & diff` (`ReviewSettingsContent`) untouched.
3. **`Matrix Integration` page content**:
   - Principle caption: explicit `/cowboy:<skill>` invocation; Config sets
     defaults and priority policies; user prompt always wins.
   - **Matrix Skills directory**: `review` (`/cowboy:review`),
     `prepare-delegation` (`/cowboy:prepare-delegation`), `dispatch-plan`
     (`/cowboy:dispatch-plan`), with slash chip, description, config group
     badge, active routing source indicator (`Skills config` vs `Legacy Tools`),
     and expandable read-only `SKILL.md` viewer (immutable URI + short digest).
   - **Review Skill Config (`review`)**: ordered tier editors (`Routine`,
     `High risk`, `Design review`, `Analysis`) filtered by valid purpose
     families (including Antigravity Opus/Sonnet where valid), quota-conserve
     threshold & routine fallback list, `Avoid same model family` switch,
     `Auto-routing explicit-only` list, `Availability fallback provider order`,
     `High-risk max rounds` (`1–3`; routine fixed at `1` with mandatory
     clean-stop noted), skip categories & high-risk area chips, plus
     `"Reset to defaults"`.
   - **Delegation Skill Config (`delegation`)**: ordered executor editors
     (`Simple`, `Standard`, `Complex`), `Auto-selection explicit-only` workflow
     list, `Keep in planner` chips, `Quota threshold for auto-selection`
     (`0–100%`, default `1%`), `Default max parallel tasks` (`1–12`, default `3`),
     `Availability fallback` select, `Post-delivery review` select, plus
     `"Reset to defaults"`.
   - Dataset-scoped editor cache; saves send `{ scope: "skills", operation, dataset, expected_revision, changes }` with stable retry operation ID and distinct dataset-mismatch vs revision-conflict handling.

---

## 5. Rollout Milestones & Release Boundaries

- **Milestone 1 — Controller + Web release (`.#matrix-controller-release`, `.#matrix-web-release`)**:
  Ships Waves 1–3 (`t1a`, `t1b`, `t2`, `t3`). Zero active session recycling.
  - Removes Sol delegation UI & new injection while keeping legacy-session
    transition gates active until Clear/rollover; removes old Review Settings
    UI; launches `Settings → Matrix Integration` & `skills` Config; delivers
    `/cowboy:<skill>` across Claude Code, Codex, and Antigravity via
    transparent non-slash Composer expansion.
- **Milestone 2 — Machine / Worker pin acceptance & Workshop writer-safe activation**:
  1. Build and accept `.#matrix-machine-release` (advancing `cowboy-workers`
     pin so the bundled `matrix` CLI includes `t4` `src/agent_mcp.rs` SEP-2640
     + MCP Prompts; zero `components/wire/src` changes).
  2. On Workshop (which has an active schema-1 deletion writer), activate
     `.#matrix-machine-writer-host-release` pinned to that accepted worker
     generation (never activating reader-only `.#matrix-machine-release`
     directly over the active deletion writer).
- **Milestone 3 — Signed Plugin Maintenance release**:
  Neutralizes legacy `AGENT_CALLS_PROMPT` fallback strings in
  `plugins/claude-code/runtime/agent-calls.mjs` and `plugins/codex/runtime/launch.mjs`,
  updates `plugins/claude-code/runtime/launch.mjs` `nativeCommand()` +
  allowlist to pass `/cowboy:*` cleanly (verified with live conformance
  including memory-enabled sessions), and ships signed version bumps +
  registry closure together.
