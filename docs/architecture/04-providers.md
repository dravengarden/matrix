# Providers

> **Current implementation:** signed, independently built Provider packages are
> the product and Machine installation unit. ACP, adapters, gateways, and agent
> CLIs are package-private dependencies and are not ordinary UI concepts.
> Authentication is Matrix Service-scoped and automatically synchronizes
> encrypted, versioned replicas to Machines. The historical launch-registry
> details retained later in this chapter document only the old-session fallback
> that can be removed after its final generation drains. See
> the Living Specs for [Agent Provider contracts](../../specs/domains/provider-contracts.md),
> [Plugin releases](../../specs/domains/plugin-releases.md) and
> [Provider account isolation](../../specs/domains/accounts/provider-accounts-and-isolation.md).
> [Installable Provider packages](../plugin-packages.md) explains the implementation.

A **Provider** is a signed package containing typed UI/logic contracts,
content-addressed assets, an exact private runtime dependency graph, platform
payload descriptors, authentication projection, and compatibility claims. All
Providers may use the single `src/acp.rs` client backend internally, but the
transport is not part of the user-facing installation model.

## First-party packages

The first-party Catalog compiles the `agent_provider` plugins under `plugins/`.
Each plugin manifest pins the shared Provider components exactly; its signed
Provider payload remains the Machine installation unit.
They remain visible but non-installable as `unbound` until their complete
multi-platform runtime release is externally published and trusted:

| Provider | Exact private dependencies | Internal on-ramp |
|---|---|---|
| `claude-code` | Claude Agent ACP `0.81.0`; Claude Code `2.1.280` | Claude Code ACP adapter |
| `claude-deepseek` | the same two pins; Anthropic gateway `0.1.0` | Claude Code over the private DeepSeek Anthropic Messages gateway |
| `codex` | Codex ACP `1.1.7`; Codex `0.147.0` | adapter over Codex App Server |
| `codex-deepseek` | the same two pins; Responses gateway `0.2.0` | Codex over the private DeepSeek Responses gateway |
| `grok` | Grok Build CLI `0.2.117` | Grok Build's native ACP stdio agent |

Each source compiles to canonical `.cowboy-plugin` bytes; a complete
platform-runtime matrix is bound before the adjacent release envelope can be
signed. Its runtime section contains the exact command, arguments, static
non-secret environment, inherited-environment denylist, dependency versions,
integrity hashes, logical component commands, and host capabilities. The release
binds those logical commands to immutable bytes for every declared platform.
The target Machine revalidates all of them before activation. New Machine-backed
workers construct `LaunchSpec` only from the exact installed package and
generation-local executable; `provider::builtin()` is used only by the legacy
local/drain path.

### Transcript presentation variants

Provider SDK 2.3 moves reasoning-step presentation behind host integration
schema 2. The Provider selects a closed Matrix component-library variant and
bounded tokens; it does not supply React, HTML, CSS, dimensions, or animation
code. The first-party packages choose by agent interaction language:

| Provider | Variant | Density | Current surface |
|---|---|---|---|
| `claude-code` | `timeline` | `comfortable` | `plain` |
| `claude-deepseek` | `timeline` | `compact` | `soft` |
| `codex` | `workcell` | `comfortable` | `soft` |
| `codex-deepseek` | `workcell` | `compact` | `soft` |
| `grok` | `terminal` | `compact` | `plain` |

DeepSeek changes the model/runtime lane, not the agent-family visual grammar,
so its Claude and Codex packages retain their respective base variants while
choosing denser tokens. A session whose exact package predates host schema 2 may
adopt a newer compatible signed presentation for icon, activity, and Transcript
chrome only; its executable and authentication generations remain exact.

### Service authentication presentation

Provider SDK 3.0 adds a closed UI projection over the existing authentication
method graph. An all-`secret_input` Provider renders the `api_key` presentation;
other current method graphs render `account`. The shared Matrix card shell owns
the logo/title region and one footer containing status, version, and only the
currently valid actions. Consequently Claude and Codex retain account sign-in
language, while both DeepSeek Providers render API-key missing/configured and
add/replace/clear actions without any Provider-ID branch in Web. Their common
`deepseek-api-key-v1` authentication scope means the API key is entered once;
each lane receives its own encrypted projection and keeps its own Provider card.
A Provider that joins a scope later, such as DeepSeek Harness installed after
the key was entered, adopts the scope's current credential: after every Catalog
refresh, at Controller start and on the periodic retention pass, the Service
re-seals the newest ready generation for scope members with no durable state,
validates it against their own contract and distributes it. Adoption keeps the
source generation, so refresh and logout remain one lineage; a newer logout
tombstone or any existing member state is never overridden, and named accounts
are excluded.

DeepSeek Harness (`dsh --profile acp`) reaches DeepSeek only through its
session-owned gateway sidecar, for chat and for its server-side web search
(`DEEPSEEK_SEARCH_BASE_URL`). Its ACP bridge reports every tool as the generic
`kind: other` titled with the bare tool name, so the runtime's private launcher
re-labels only tool updates with the standard ACP kind, title, locations and
applied diff, and mirrors `todo_write` as an ACP plan; requests, results and
every other message pass through unchanged. The launcher also selects the
current Flash model through a Matrix-owned dsh profile patch in the isolated
`DSH_HOME`. dsh's local `web_fetch` backend refuses hosts whose DNS answer is
not a public address, which includes proxy fake-IP resolvers, so the same patch
selects DeepSeek's Fetch API behind the gateway (`DEEPSEEK_WEB_BASE_URL`). The
gateway holds the key and reports each successful fetch as a billed
`fetch_requests` usage event under model `deepseek-fetch`. dsh cannot send
custom headers, so the launcher places the opaque session identity in the
gateway URLs (`/cowboy-session/<id>/`) and the gateway restores it locally.

Grok keeps its own native state under `~/.grok`. Matrix enables Grok's
cross-session memory but never reads or writes that store. Current Grok releases
enable native subagent tools by default, so Matrix deliberately does not pass the
removed legacy `--subagents` flag. Machine-created worktrees have already
passed Matrix's configured trusted-workspace check; only those worker
processes receive `GROK_FOLDER_TRUST=0`, allowing Grok to load repository rules
and hooks without adding persistent entries to the user's folder-trust store.
Grok 1.0.3 also skips automatic project-rule discovery for Machine worktrees
below the hidden `~/.local/state` root. The launch contract therefore appends a
minimal rule telling Grok to read the closest `AGENTS.md`; it contains no copied
project policy and should be deleted once `grok inspect --json` reports the
project instruction directly from those worktrees.

Managed Machine releases also set Codex ACP's `CODEX_PATH` to
`cowboy-codex-app-server`. This transparent NDJSON proxy forwards the selected
Codex CLI unchanged and adds `excludeTurns: true` only to App Server
`thread/resume`. It prevents no-history ACP `session/resume` from hydrating and
serializing the complete rollout while leaving `session/load` intact: the
adapter still performs its explicit `thread/read(includeTurns=true)` afterward.
The shim does not patch or take ownership of the npm-managed adapter and is
idempotent with an upstream adapter that starts sending the option itself.

`codex-deepseek` and `claude-deepseek` are runtime variants, not second agent
implementations. Codex and Claude Code still own planning, tools, approvals,
memory, and execution. Their signed Plugin releases additionally contain the
matching DeepSeek gateway as a private `provider_gateway` component.

An exact package worker never connects to a fixed Machine-global gateway. It
allocates a unique loopback port for that session, starts the generation-local
gateway with `--listen`, requires `/healthz`, and only then resolves the signed
`sidecar_url` argument or environment binding. The sidecar process handle is
owned by the worker, so the exact Provider version, runtime-artifact digest, and
Service auth generation stay together for the complete session. Upgraded and
retained generations can run concurrently while older sessions drain.

The Machine passes a verified command map containing every private component in
the selected content-addressed generation and prepends those component
directories to the worker-only `PATH`. Claude Providers additionally bind
`CLAUDE_CODE_EXECUTABLE` to their exact packaged CLI through the typed
`component_command` value. Codex ACP finds its packaged Codex CLI through the
same generation-local path. Neither variant refers to a Nix profile, `/etc`
catalog, managed Node package, host adapter, or ambient CLI to complete an exact
package launch. `codex-deepseek` therefore ships DeepSeek's Codex model
catalog inside its gateway artifact (the `files` of its `git_go_static` recipe,
taken from the same digest-pinned source) and points `model_catalog_json` at it
through a `component_file` binding; every Machine and platform reads the same
catalog bytes.

`antigravity` runs Google's closed-source `agy`, which Matrix may not
redistribute. Its `vendor_archive` runtime-lock recipe pins Google's versioned
release URL, the vendor-published SHA-512 and the SHA-256 every Machine checks;
the signed release binds that vendor URL, so each Machine downloads and
verifies the archive itself and publication never copies it into the Catalog
(`tools/vendor-runtime-artifacts.ts` accepts only an exact lock match). A
Matrix-owned `owned_archive` recipe ships the `agy-launch` shell launcher with
Matrix's `hooks.json`. The launcher disables `agy`'s self-rewriting
auto-update (`AGY_CLI_DISABLE_AUTO_UPDATE=true`), points D-Bus at a socket that
cannot exist so the token stays a 0600 file in the account home, installs the
hooks that deny `schedule`, `swarm`, `run_workflow` and the subagent tools
(only for an `acp` session; version probes never touch the HOME), and execs the sibling
`provider_cli` component of the same generation. Login (`--cowboy-login`) and
logout (`--cowboy-logout`, an ACP `logout` request to `agy`) run through the
same launcher. Antigravity remains named-only (the default account is
refused), but the owner's 2026-12-05 decision makes named credentials vault-backed. A signed
native login or owner-only promotion of a retained Machine login commits
its portable twin at account scope and above all historical native
generations. Refreshes compare-and-swap that vault lineage. The signed
owner-declared identity is the Matrix account ID, and the source native
home is never modified by promotion. Its manifest
signs `provider.native-custody.v1` so older readers refuse it, legacy
package-less `npx`/`PATH` launches and probes skip it, its scheduled drafts
fire like any session's (owner-paced since 2026-11-22), and `accounts.antigravity_admitted` (account IDs, default empty)
admits each account at login start and completion, session creation, every
dispatch and every worker revival. The Controller's account controls
([design](../antigravity-real-accounts-design.md#controller-account-controls-step-5a))
keep a durable state per account, one active turn per account, and the kill
switch that fences the account's daemon units on its Machines.

Since Antigravity 0.2.44 (release 3.164.0), `account_sandbox_v1` and the
`cowboy-account-sandbox` root daemon are retired. Each Antigravity session
runs directly inside its Matrix ACP worker's `systemd-run --user` unit.
Historical native-bound sessions retain the account's persistent
`<state-dir>/provider-auth/accounts/<id>/providers/antigravity/native/home`;
vault-bound sessions run in their account's portable runtime projection, with
`runtime.network: "ipv4_only_v1"` (`RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK`
on Linux). Native login, logout (`credential_cleared`, `history_retained`),
and direct quota collection run under the same
`ipv4_only_v1` confinement. Portable reads do not start `agy`; explicit idle
renewal runs `agy-proxy --cowboy-usage` in the writable portable home. All run
without a root daemon; legacy packages declaring
`account_sandbox_v1` are refused as retired. Account kill-switch fences
persist a monotonic ordered disposition and effective fence state outside
`native/` at `<state-dir>/provider-auth/account-controls/<account>/<provider>.json`
and stop live workers, active logins, and direct usage collectors of that
account via the Machine broker; account revocation deletes the persistent
`native/home` (along with any migration backup/staging projections) while
retaining the control record's revision high-water mark and removal tombstone
so delayed admits remain conflicted, completed removals replay idempotently,
and Plugin maintenance preserves the record.

#### Opt-in serialized account admission

Machine protocol 67 adds a broker-owned, per-`(provider, account_id)`
reservation independent of the installed Provider generation or run mode.
The normal policy remains Concurrent: no production caller creates a
serialized policy. The proposed Serialized policy is discovered from the
Machine-auth store's `account-admissions/policy/<key>.json` (schema 1,
`provider`, `account_id`, `serialized: true`), where `key` is the hex
SHA-256 of the provider, a NUL separator and the account ID. Activate only
against a quiescent, separately accepted account; a policy file is not an
admission or direct-native enablement mechanism.

Workers (including managed and Tier B starts), quota collection/reset,
sign-in and native logout share one durable reservation at
`account-admissions/<key>.json`. A separate durable fence high-water file
preserves monotonic fences after release. The broker commits the reservation
and exact containment/launcher identity before dispatch. Competing operations
receive `account_busy` with the holder kind and operation ID; a busy reset is
an unsent refusal, not a possibly-spent reset. Usage never preempts a holder.
An owner logout or confirmed stop can revoke the exact holder's fence, stop
its process tree and only then allow another operation. An explicit worker
reset or rollout inherits the reservation after predecessor exit, without a
window for a second credential owner.

Serialized collectors use pre-exec cgroup-v2 containment; unavailable
containment is a pre-start `containment_unavailable` refusal. Concurrent
collectors retain their original best-effort runner. An identity read followed
by a reset spend keeps the same reservation across both starts. A surviving
background descendant, missing systemd/containment evidence, or a disconnected
worker does not free the account. The resident broker retries reconciliation
against the exact recorded tree; a different proven kernel boot releases old
ownership. `QueryAccountAdmission` reports the holder and fence.
`StopAccountAdmission` addresses the current operation ID and waits for
confirmed exit, including pinned workers, cancelled logins, collectors and
logout cleanup.

A protocol-67 Machine hello advertises `serialized_accounts`. The Controller
latches those accounts in `serialized_account_requirements` before making the
connection available. It refuses credential-owning work with
`broker_capability_missing` if that Machine later negotiates an older protocol
or omits a required account. Nothing automatically clears that requirement.
Until policy activation is separately accepted, these are internal
Machine/Controller commands; there is intentionally no MCP or UI policy
writer.
This does not alter Antigravity's currently deployed concurrent Studio profile.
For the owner's 2026-12-05 single-account development-Machine trust decision,
serialized admission remains off for the direct-native profile as well.

#### Colocated direct-native Antigravity

When runtime and development Machine are the same, ordinary Antigravity
creation registers `ColocatedPendingV1`, after resolving the project source
on the owning Machine. It uses the existing attested worktree preparation
driver, not the target keeper. Only a finalized matching binding plus the
exact signed alternate launch argument
(`runtime.environment.COWBOY_ANTIGRAVITY_COLOCATED_ARGUMENT`) admits the
descriptorless native launch. The Machine verifies the worktree marker again
on each spawn; the worker selects `--cowboy-execution-mode=direct-native`
instead of the ordinary split argument and launches agy in that cwd, with
the account's projected HOME and the Machine's normal command PATH.

The live hook and mode-generation permission enforcement apply only to the
direct-native mode; native write, edit and run requests require the owner.
The process has the same Machine-user trust as native Codex/Claude, not a
new isolated filesystem role. The worker keeps its unsynchronized
direct-native activity pin through idle until stop/reap; a fully idle Stop or
a prompt result does not prove all native tasks ended. See
[Colocated workspace preparation](../execution-environments.md#colocated-workspace-preparation).
The Studio split-execution and managed-read-only profiles and Claude Code
placement retain their current routes.

A split-execution or managed-read-only Antigravity session's execution binding
uses the worker's loopback endpoint
(`Endpoint::start_with_options`, bearer token, 14 MiB frames, carrying optional
extension summaries and managed-continuation bindings). The endpoint keeps the
trusted process ledger: every `process/start` is recorded under the current
Matrix turn before it is forwarded, and process starts and filesystem mutations
outside an active turn are refused (the readiness Git probe only while the
worker starts its session); a cancellation, turn end or teardown fences the
turn and terminates its processes best-effort. The turn's `TurnEnded` is
emitted after its admitted requests drain, and unresolved target effects are
recorded in `<state-dir>/execution-ledgers/<session>.json`.

For `codex-deepseek`, the Service's `DEEPSEEK_API_KEY` projection is explicitly
forwarded only to the gateway sidecar; it is not added to the ACP adapter's
environment. For `claude-deepseek`, the same portable bundle is materialized as
the gateway's declared `.config/credentials/deepseek-claude-api-key` file under
the exact auth-generation home because that gateway intentionally accepts a
credential file rather than an environment variable. The Provider clears
inherited OpenAI/Codex or Anthropic/Claude/DeepSeek state before applying its
closed model, routing, and isolation environment.

The old in-tree launch path still describes host-managed fixed-port gateways,
generated homes, and shared adapters so pre-package sessions can drain. Those
services are not dependencies of an installable Plugin release and must not
be used as substitutes when an exact package, component binding, sidecar, auth
projection, or readiness check fails. Once no legacy generation is restorable,
that fallback and its fixed 61137/61138 assumptions can be deleted.

### DeepSeek session context budgets

Matrix projects a host-owned context option only for a model whose current
DeepSeek capability is known. The Web UI presents it as `Working context` and
shows both the selected window and the runtime's actual compaction point.
DeepSeek-V4.1-Flash (`deepseek-flash`, which DeepSeek also serves under the
retained `deepseek-v4-flash` alias) and V4 Pro both expose the same 1M provider
context today, so both
`claude-deepseek` and `codex-deepseek` offer the same `128K`, `256K`, `512K`,
`680K`, and `830K` choices. The option is model-gated rather than a global
gateway setting; future models do not inherit this matrix until their
capability is classified.

The two agent runtimes consume a selected budget differently:

| Agent lane | Default | Runtime projection |
|---|---:|---|
| `claude-deepseek` | `830K` | `CLAUDE_CODE_AUTO_COMPACT_WINDOW` equals the selected budget, except `830K` compacts at the safer `819,200` token line; output remains capped at `128K` |
| `codex-deepseek` | `680K` | `model_context_window` equals the selected budget and `model_auto_compact_token_limit` is 95% of it (`646K` at the default); `830K` remains an explicit large-context choice |

The selection belongs to one Matrix session. Changing it while the session is
idle persists the preference, recycles only that worker, and resumes the same
native agent session id with the new process-level configuration. Matrix rejects
the change during a live or dispatching turn. The synthetic option never crosses
ACP, and neither gateway receives invented model aliases or routing parameters.
Older sessions without a stored choice use the lane default above.

### DeepSeek prompt-cache protection

DeepSeek sessions expose a separate `Cache protection` option. It defaults to
`Off` for `claude-deepseek` and `codex-deepseek` sessions and requires explicit
owner opt-in (`Auto (paid keepalive)`), doing no work until a completed
interactive request proves that at least 64,000 input tokens were cache hits at
a hit rate of at least 90%. When enabled alongside an idle context renewal
policy, once the gateway snapshot becomes `inactive` (6-attempt / 26-hour cap,
miss/partial, or never enrolled), the Controller's idle hibernation pass verifies
the inactive gateway state fail-closed and hands the session off to dormant idle
renewal. The controller persists only the policy. The owning gateway
keeps the last eligible upstream request in bounded process memory and never
stores its prompt, response, tools, or reasoning in Matrix telemetry or logs.

An eligible idle session is refreshed by replaying that exact request with
streaming enabled and the smallest supported output allowance. The replay is a
gateway-internal request: it never enters ACP, the transcript, the session
queue, or the agent process. Any interactive request globally preempts an
in-flight refresh, and agent traffic never waits for the cache protector. A
reset, deletion, provider change, gateway restart, model/configuration change,
or missing exact request snapshot revokes protection rather than guessing a
replacement prompt.

The initial refresh interval is 5 hours 30 minutes with deterministic jitter.
A verified hit increases the interval gradually, up to 5 hours 45 minutes. A
miss or partial hit shortens the learned global interval and stops that
session; retryable transport, rate-limit, and provider failures receive one
bounded retry. These times are operating hypotheses rather than a provider TTL
contract. The gateway caps retained sessions, bytes, attempts, and source age
so abandoned or disconnected sessions cannot create an unbounded background
workload.

The Machine can query content-free protection state through a loopback-only
gateway endpoint. The UI shows status only for DeepSeek sessions whose measured
context has reached 64K. Schema-v4 usage events identify
`request_purpose=cache_keepalive`; their attempts, outcomes, source age,
interval, tokens, and price are reported separately. They never contribute to
interactive request counts, blocking-error rates, cache-miss rates, or agent
spend.

### DeepSeek Search and Fetch spend

DeepSeek executes Claude Code's Web Search and Codex's live web search as
server-side tools and bills each successful Search or Fetch request (5 CNY per
1,000 from 2026-11-01 00:00 Asia/Shanghai). Both gateways copy
`usage.server_tool_use.tool_search`/`tool_fetch` (Anthropic's
`web_search_requests`/`web_fetch_requests` are fallbacks) into the usage
event's optional `search_requests`/`fetch_requests`. Machine forwards them, the
Controller stores and sums them for interactive requests, and the
`claude-deepseek` collector adds their valuation to every model cost view. They
are model- and cache-independent. Aggregates carry no time of day, so calls
before the billing start are valued too. Events from older gateways leave the
counts empty rather than zero-valued.

### Retired Providers

The Gemini Provider was sunset on 2026-10-20 and retired from the source tree
in component release 3.72.0. Historical sessions, usage rows and Catalog
entries that name `gemini` still load: they resolve through the generic,
package-less portable behavior, and a Service configuration that still lists
`gemini` in `plugins.disabled` remains valid.

Grok uses the official Grok Build CLI as both private Provider CLI and ACP
agent; there is no second adapter package. Matrix starts one isolated process
per session and disables its process-local updater. `grok login --device-auth`
runs only as a temporary Service-auth executor: Matrix exports the declared
portable bundle, commits one encrypted generation, synchronizes it to Machines,
and removes the executor credential after acceptance.

Grok's current ACP compatibility surface returns model and reasoning choices in
`_meta["x.ai/sessionConfig"]` and changes either through `session/set_model`
with `_meta.reasoningEffort`. Matrix maps those values to ordinary `model` and
`reasoning_effort` config controls, while leaving the selected model dynamic so
a Grok CLI update can replace the default catalog. Matrix also projects Grok's
logical `x.ai/yolo_mode_changed` extension (wire
`_x.ai/yolo_mode_changed`) as a `permission_mode` selector with Default, Auto,
and Always Approve choices. New sessions use the live model, `high` effort,
and Always Approve as their durable default combination. Native session modes
remain a separate `session_mode` control.

Grok does not emit ACP's standard `usage_update`. Matrix reads the current
session's exact context snapshot from the adapter-local `x.ai/session/info`
extension (wire `_x.ai/session/info`) after startup, successful turns, and
model/effort changes, then maps
`context.used` / `context.total` into the ordinary session usage channel. The
request is local session inspection and does not run a model turn. Missing or
older extension support degrades to unavailable usage without a user-facing
runtime error.

Account usage is queried only through Grok Build's namespaced
`_x.ai/billing` ACP request. The returned shared weekly/monthly percentage,
reset time, and subscription tier feed the xAI account card. Older CLI versions
that return JSON-RPC `Method not found` show billing as unavailable; Matrix does
not import browser cookies or call an undocumented web endpoint as a fallback.

## Resume is discovered, not declared

There is **no static resume flag**. A provider gains resume support purely by the
agent advertising `agent_capabilities.load_session` in its `initialize`
response. The supervisor reads that at runtime and decides whether to
`session/load` on revive. This keeps the registry honest: capability follows the
adapter, not a hardcoded table.

## Ephemeral side conversations (BTW)

On each ACP session setup, Matrix reads version 1 of
`agentCapabilities._meta["cowboy/sideQuestion"]` (v2 uses `capabilities`).
Claude Code, Codex and their DeepSeek variants can advertise the same contract.
The live session's optional `btw` object reports `supported`, `streaming`,
`multi_turn`, `cancel` and `promote_native`. An absent capability hides BTW.
Neither `/side` nor `/btw` belongs in the fallback command list.

WebSocket `btw_ask` carries the session, request and conversation IDs, a question
and optional previous question/answer pairs. The worker sends
`_session/side_question` concurrently with any active turn. It correlates
`_session/side_question/update` notifications and the final reply with that
request. `btw_cancel` targets only the side request via
`_session/side_question/cancel`. `btw_discard` forgets the conversation and
calls `_session/side_question/discard`. Runtime protocol 13 carries live
`btw_event` frames outside transcript sequencing and replay. No prompt, queue
entry, hidden session or busy-state change occurs.

Only when the standard capability is absent and initialize reports
`_meta.grokShell: true`, the worker sends `_x.ai/btw` with the previous
ephemeral exchanges prepended to the follow-up question. Grok has no streaming
or cancellation. A method-not-found reply disables the capability.

The Controller withholds the capability from execution-bound Claude Code
sessions, where the launcher refuses the control. [Side questions](../side-questions.md)
describes this, the surfaces and the failure log.

Explicit `POST /api/sessions/{id}/btw/promote` accepts `exchanges` and an
optional `title`. It uses the ordinary native attached fork checks, then saves
the exchange as one unsent draft in the destination. The response identifies
the new session and draft. An unsupported source returns HTTP 422.

## Package-selected behavior profiles

```mermaid
flowchart LR
    CC["claude-code"] --> CFG1["config via<br/>notification"]
    CX["codex"] --> CFG2["config in<br/>session resp"]
    GR["grok"] --> XCFG["x.ai/sessionConfig<br/>→ model + effort chips"]

    style CC fill:#eef2ff,stroke:#6366f1
    style CX fill:#dcfce7,stroke:#16a34a
    style GR fill:#f3e8ff,stroke:#9333ea
```

These mappings are declared by the signed `runtime.behavior` contract. Matrix
implements a closed, versioned profile union and never selects one by Provider
ID. Adding a Provider may reuse an existing profile without a Matrix change;
adding genuinely new host semantics requires a new SDK/host contract version,
and older hosts reject it instead of guessing.

- **claude-code** sends its config options (mode / model) *after* the session is
  created, via a `config_option_update` notification.
- **codex** returns config options in the session-creation response.
- A package selecting `acp_session_mode_yolo_v1` has no config-option concept
  for approvals — it uses ACP session **modes**. cowboy synthesizes a `"mode"` config chip so the UI presents one
  uniform control, and routes a change to `SetSessionModeRequest` instead of the
  `session/set_config_option` ext method.
- **grok** exposes model and reasoning selectors in `x.ai/sessionConfig`; both
  map to the pre-standard `session/setModel` request, with effort carried in
  request metadata. Its ordinary ACP session modes stay independently routed to
  `session/set_mode`.

## Out-of-process Provider runtime

An installed release supplies its own generation-local executable graph and
launch command. Matrix starts that runtime as a subprocess and communicates
through the package-declared protocol. A trusted third-party release that uses
the existing schemas and behavior profiles can therefore enter the Catalog and
install without recompiling Matrix. Its ACP, adapter, gateway, or CLI topology
remains private to the package.

Provider SDK 2.1 adds closed `component_command` and `sidecar_url` runtime
values plus `loopback_http_v1` session sidecars. Links must resolve on every
advertised platform; gateway behavior, capability, component, sidecar, auth
environment forwarding, and readiness must agree or package construction and
Machine installation fail. Prefix/suffix composition is bounded data, not a
shell template.

## Verifying a provider

`cowboy try-agent --provider <id>` remains a local/legacy adapter diagnostic.
Release verification uses `plugin-bind-runtime`, `plugin-sign`,
`plugin-verify`, Catalog ingestion, and the target Machine's staged probes;
the local command is not evidence that the signed release contains the same
runtime bytes.
