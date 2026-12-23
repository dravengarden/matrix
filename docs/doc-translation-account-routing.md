# Document translation on a named Codex account

Status: implemented (Machine protocol 75, Codex Plugin 3.6.113). Codex
3.6.113 is published, and Workshop and Studio run protocol 75. Attic and
laptop are open. Amends [`req-9d4t6e`](../specs/domains/doc-translation.md#req-9d4t6e-translation-is-opt-in-and-refresh-free).

## Problem

The Codex translation route (`components/server-runtime/src/server/doc_translation/codex_transport.rs`)
spawns `codex app-server` inside the Controller process and reads
`$CODEX_HOME/auth.json` or `$HOME/.codex/auth.json` of the Controller's OS
user. That is the legacy Service `default` Codex home. Codex is a
`retired_default_providers` member: no Matrix component refreshes or
distributes that file any more. Named Codex accounts keep their credential in
the account's Service vault, replicated to every Machine at account scope
([`req-a8k2pb`](../specs/domains/accounts/provider-accounts-and-isolation.md)),
and any Machine's refresh is compare-and-swapped into the vault and delivered
everywhere (`portable/refresh.rs`).

Observed on Workshop (2026-12-11): the Controller user's `~/.codex/auth.json`
was last refreshed 2026-11-28 and its access token expired 2026-12-08, while
the default named Codex account (`OpenAI · Pika`) was `ready`, generation 3,
`distribution_state=current`, updated 2026-12-10. Every translation request
since 2026-12-08 failed closed (`auth_refresh_required`), the persistent
cache is empty, and the owner cannot select which account translation uses.

Secondary defects: a failed block shows only `Translation failed` with no
reason, and the owner reported not seeing the degraded notice.

## Goals

1. Codex translation uses a **named Codex account's vault credential**,
   exactly the credential its sessions use, so one sign-in (on Studio or any
   Machine) serves translation on every Machine.
2. The account is configurable; the default follows the owner's Codex
   default account (`registry.defaults.codex`) at request time.
3. The Controller never reads, copies or spawns with a Provider credential
   file. The legacy `~/.codex` path is removed, not kept as a fallback.
4. Translation remains refresh-free: it never redeems a refresh token. Token
   lifetime is owned by sessions, sign-in and the vault refresh CAS.
5. Every failure names its reason in the reader.

Non-goals: OpenAI-compatible API-key routes (`openai`, `deepseek`,
`gemini`, `openai-compatible`) keep their current behaviour; moving them onto
portable API-key accounts is a separate change. Idle renewal for Codex
(`idle_renewal` declaration) is out of scope; see Risks.

## Design

### D1. Execution on a Machine in the account's replica scope

Translation for the `codex` provider runs on a Machine through the existing
portable-collector path used by `CollectPortableUsage`, with every one of its
rotating-credential safeguards carried over:

- New wire command `MachineCommand::TranslatePortableBlocks { request_id,
  request: Box<PortableTranslationRequest> }`, Machine protocol **75**
  (`PORTABLE_TRANSLATION_PROTOCOL_VERSION`). Answered only by
  `MachineEvent::PluginHostResponse`. It is registered in
  `MachineCommand::credential_account()` so serialized-account latching and
  revocation drain see it, and a new `PluginHostOperation::TranslateBlocks`
  is refused on the generic `InvokePluginHost` path
  (`minimum_protocol = u16::MAX` on the Controller and an explicit Machine
  refusal, as for `RenewCredential`).
- `PortableTranslationRequest` (`deny_unknown_fields`):
  `account_id`, `plugin_id`, `plugin_version`, `generation_digest`,
  `auth_generation`, `model`, `effort`, `target_lang`, `prompt_version`,
  `blocks: Vec<{id, en_markdown}>` (≤ 64 blocks, ≤ 256 KiB total, same bounds
  as the HTTP route), `expires_at_ms`.
- **Credential staging.** Codex declares `refresh: "compare_and_swap"`, so
  the Machine stages a **private copy** of the sealed account credential at
  exactly `auth_generation` (`HostAdmission::with_private_home`, the reset
  path's staging) and removes it on every exit. The collector never runs in
  the account's shared session home, so a live session's rotation cannot
  race it and nothing it writes reaches the vault. A replica not yet at
  `auth_generation` refuses with `portable_usage_replica_pending`.
- **Refresh-free on both sides.** The Machine refuses unless the exact
  release's signed declaration has refresh-free usage (`token_refresh:
  "request"` with a recognised guard) **and** `"translation":
  "ephemeral_turn"`; it injects `"token_refresh": false` into the collector
  input. The collector's `translate` operation spawns the app-server with
  `refreshable: false` unconditionally, regardless of the input.
- **Admission, guard and translation slot.** The Machine reserves the
  account with `HolderKind::Usage` (a no-op lease under Codex's
  `Concurrent` policy, so it is not relied on for exclusion). The per-account
  `native_observation_guard` is held only while staging the private copy
  and while re-checking the replica generation after the run, never across
  the model turn, so refresh deliveries and usage polls are not blocked;
  acquiring it waits at most 2 s, then refuses `account_busy`.
  Exclusion and quiescence come from a dedicated per-(account, Machine)
  **translation slot** (shaped like `native_observations`: a mutex plus a
  cancel channel and the child's process-group handle). It is acquired
  without waiting (occupied → `account_busy`) before staging and held until
  the `codex app-server` process group has exited and the private copy is
  removed. `ApplyProviderAuth(Wipe)`, `AccountSandboxFence` and
  `AccountSandboxRemove` trigger its cancel, kill the process group and
  await the slot (15 s bound, as `cancel_and_drain_native_usage`) before
  removing `WIPED_PROJECTIONS` or returning their receipt; a drain timeout
  fails that operation closed rather than reporting success.
- **Timeouts.** The translate operation uses an operation-scoped command
  timeout of 90 s (usage/reset keep 12 s), an admission deadline bounded by
  `expires_at_ms`, and a Controller reply timeout of 120 s. The
  Controller sets `expires_at_ms` = now + 100 s.
- Only a bounded payload `{"translations": {id: markdown}, "tokens_used": n}`
  (≤ 512 KiB) or a closed reason code leaves the Machine.

### D2. Codex collector `translate` operation (plugin release)

`plugins/codex/collector/index.js` gains `operation: "translate"`:

- Starts `codex app-server --stdio` with the refresh-refused spawn options
  (`CODEX_REFRESH_TOKEN_URL_OVERRIDE` → unreachable) unconditionally,
  `features.memories=false`, `analytics.enabled=false`, no MCP servers, an
  empty temporary cwd, `sandbox: read-only`, `approvalPolicy: never`, an
  **ephemeral** thread with the translation system prompt, and `turn/start`
  with the JSON `outputSchema` — the protocol now in `codex_transport.rs`,
  moved verbatim.
- An expired/unauthorized credential returns the existing closed
  authentication-required code; it never retries with refresh (the
  usage path's "refresh once and retry" branch is not reachable for
  `translate`).
- `collector/portable-account.json` adds `"translation": "ephemeral_turn"`.
  `RefreshFree` gains `translation = usage && field("translation") ==
  "ephemeral_turn"`, enforced by the Controller (candidate filter) and the
  Machine (refusal).

The prompt, schema and result parsing move with it; the Controller keeps the
deterministic validator (`validator.rs`) and verifies every returned block as
today — a Machine-produced translation is untrusted input.

### D3. Account and Machine selection

Preferences (`doc_translation` scope) gain two optional fields:

- `account_id: Option<ProviderAccountId>` — `None` means "follow the Codex
  default account" (`registry.defaults.codex`), resolved per request.
- `machine_id: Option<String>` — `None` means automatic.

Per request the Controller, like portable usage:

1. Resolves the account and enqueues the Machine command **inside the
   account lock** (`controls::observation_guard` +
   `store.with_portable_account(owner, id, Use::Observe, …)`), which checks
   ownership by the caller, the kill switch/suspension (`account_blocked`),
   revocation, admission revision, identity and the current
   `auth_generation`. A disabled, revoking, blocked or not-`ready` account
   degrades (`account_unavailable` / `sign_in_required`); there is never a
   fallback to another account.
2. Builds candidates: connected Machines with protocol ≥ 75, an exact
   active Codex release whose declaration offers translation,
   `MachineControl::check_account_admission` passing, **and**
   `supervisor.vendor_request_allowed("codex", machine)` (host runtime
   policy). Live Machine-local busyness is only discovered from the reply.
3. **Pinned** (`machine_id` set): candidates are exactly `[machine_id]`, no
   failover. Offline → `machine_unavailable`; connected but below protocol
   75 or without the declaration → `machine_update_required`; disallowed by
   host policy → `machine_not_allowed`.
4. **Automatic**: order by the Service config list
   `doc_translation.machine_order` (its default names the preferred runtime Machine), then Machine ID. On
   `machine_unavailable`, `account_busy`, `portable_usage_busy` or
   `portable_usage_replica_pending` the batch moves to the next candidate,
   once. Authentication failures never fail over.

Preference writes: `doc_translation` becomes a person-only scope
(`person_only_scope`), so agents cannot rebind the translation account via
MCP. `server/preferences.rs::update_value` validates only patched keys,
after the idempotent receipt lookup: `account_id` must be a Codex account
owned by the caller; `machine_id` must be an enrolled Machine. A later
removed account or Machine does not block editing other fields; it degrades
at request time. `doc_translation::schema_entry()` and
`src/config/schema.rs` (`doc_translation.machine_order`) are updated.

### D4. Route identity, cache, single flight and budget

- Persistent cache identity (`route_hash`) stays provider/endpoint/model/
  effort: the same model translating the same source is account-independent,
  so verified entries stay valid across account switches.
- Account resolution and budget admission happen **before** single-flight
  lookup. The coordinator's in-flight map is keyed by `(owner_user_id,
  resolved_account_id, pinned machine_id or "auto", cache_key)`, so one
  owner's or account's failure (including its account label) never reaches
  another request.
- The daily budget bucket becomes `codex:account:<account_id>` for the Codex
  route (was provider+endpoint).
- `provider_model_label` is unchanged; the stats endpoint additionally
  reports the resolved account label and the Machine of the last batch.

### D5. Errors and UI

Closed degraded codes returned by `POST /api/doc-translation/blocks`:
`sign_in_required` (account credential expired or signed out — message
names the account label), `account_unavailable`, `machine_update_required`,
`machine_unavailable`, `machine_not_allowed`, `daily_budget_exceeded`;
non-Codex routes: `missing_api_key`, and `invalid_api_key` for an HTTP 401
from an OpenAI-compatible endpoint (replacing its current
`AuthRefreshRequired` mapping). The old `auth_refresh_required` code and its
"resume a Codex session" text are removed.

Web:

- Each failed block shows its closed reason (`Translation failed · <short
  reason>`), with Retry (`R`) unchanged; HTTP-level failures show their
  status.
- The degraded notice is shown on every reader surface that renders
  translated rows (standalone Doc reader, in-session review tab, Mobile
  sheet), covered by a browser conformance case.
- Settings → Document translation adds **Account** (`Default (<label>)` or a
  named Codex account) and **Machine** (`Automatic` or a connected Machine)
  for the Codex provider.

### D6. Removal

Delete `codex_transport.rs`'s Controller-side spawn path, the
`CODEX_HOME`/`HOME` credential lookup, `inspect_codex_auth_expiry` and its
JWT parser. Translation never touches a credential file on the Controller.

## Spec change

Replace `req-9d4t6e` text with: translation is disabled by default; the
default Codex route is `codex/gpt-6-luna:low` on the owner's default named
Codex account, executed on a Machine in that account's vault replica scope at
the vault's current generation; the Controller reads no credential file;
translation never redeems a refresh token and an expired credential degrades
with `sign_in_required` naming the account. Add `req-9d4t6f` (account and
Machine selection) and `req-9d4t6g` (failure reasons visible per block and
degraded notice on every reader surface). Verified-by entries follow the
tests below.

## Tests

- Wire: `PortableTranslationRequest` round-trip and `deny_unknown_fields`;
  protocol gating below 75.
- Machine: refuses wrong release, missing translation/refresh-free
  declaration, wrong/advancing `auth_generation`, expired request, oversized
  payload; stages and removes the private copy; injects `token_refresh:
  false`; refuses `TranslateBlocks` on `InvokePluginHost`; guard busy →
  `account_busy` within 2 s; second translation on the same (account,
  Machine) → `account_busy`; wipe/fence/removal during a turn kills the
  process group and drains the slot before its receipt; 90 s operation
  timeout.
- Collector (node test): `translate` spawns with the refresh-refused env,
  ephemeral thread, read-only sandbox, no MCP; maps 401 to the closed auth
  code without retry.
- Controller: default-account resolution follows `defaults.codex`;
  another owner's account, disabled/revoking/blocked/not-ready accounts
  degrade without fallback; host policy filters candidates; pinned Machine
  never fails over and maps its refusals; automatic single failover on
  busy/replica-pending; in-flight sharing never crosses owner/account; a
  returned translation still goes through the validator; budget bucket per
  account; OpenAI-compatible 401 → `invalid_api_key`; preference writes are
  person-only and validated; no code path reads `auth.json`.
- Web: per-block reason text; degraded notice in the in-session review tab;
  settings fields round-trip.

## Rollout

1. Matrix Machine protocol 75 to all Machines (Workshop, Attic, Studio, MacBook
   Air) through the normal Machine release.
2. Codex plugin release with the `translate` operation and declaration.
3. Controller + web. Until a Machine qualifies, translation degrades with
   `machine_update_required` (it already fails today).
4. Acceptance: translate one real spec in ZH on Workshop with the default
   account; verify the cache fills and no process on the Controller opens
   `~/.codex/auth.json` (strace-free check: the code path no longer exists).

## Risks

- **Idle expiry.** If no Codex session runs for ~10 days, the vault
  credential's access token expires and translation degrades with
  `sign_in_required` until a session or sign-in refreshes it. Codex's
  declaration offers no `idle_renewal`; adding it is a follow-up. The message
  tells the owner which account to use.
- **Machine load.** Each batch starts one short-lived `codex app-server` on
  the chosen Machine (as the Controller does today on Workshop). Concurrency stays
  bounded by `DOC_TRANSLATION_MAX_CONCURRENCY`.
- **Version skew.** Old Machines/releases are excluded by protocol and
  signed declaration; nothing falls back to the Controller.
