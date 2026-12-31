# Plugins and shared components

Matrix organizes independently versioned integrations as plugins and reusable
implementation as components. The machine-readable sources of truth are
`plugins/*/plugin.json`, `components/plugin-contract/schema.json`,
`components/plugin-contract/authentication-provider.schema.json`,
`components/code-intelligence/schema-v2.json`, and `components/registry.json`.

The target [spatiotemporal design, section 2.3](plugin-spatiotemporal-design.md)
places component libraries within one cross-Service/Machine composition model:
pure utilities, core implementations, authoring contracts, private Plugin
implementations and templates. Owned units do not acquire an installation
identity. The schema-3 dependency-closure release gate and state-store's typed,
owned persistence implement the first component slice of sections 9–10.
[Owned component scopes](owned-component-scopes.md) now add process-local
`OwnedResourceScope` and state-sync owner barriers. [Owned IDB connections](owned-idb-connections.md)
add database owners and transaction leases. [Atomic outbox deltas](atomic-idb-outboxes.md)
now preserve updated peers' pending mutations; old/new-client lifetime fencing,
general host migration and durable execution/recovery remain pending. This gate grants no
runtime authority. The later [core Web host slice](core-web-plugin-host.md)
removes the application's dependency on the mixed Plugin runtime and adds typed
slots with owned inventory observations. Published SDK/native ABI retirement and
production security-policy acceptance remain pending.

[Provider UI authoring and ownership](provider-ui-ownership.md) adds the pure
`@cowboy/provider-authoring` contract and a separate core interactive-view owner.
Field/message links are checked at compile time; admission, permissions and
asynchronous lifetime remain core responsibilities, never an installable UI host.

## Plugin boundary

A plugin manifest has an exact ID, SemVer version, kind, entry point, and exact
component dependency list. The initial kinds are:

- `agent_provider`: an installable agent integration whose entry point is the
  existing signed, data-only Provider package contract;
- `authentication_provider`: a signed, data-only product-login integration.
  Payload schema 1 selects OIDC; schema 2 also selects local password and
  WebAuthn. The Controller owns credentials, account mappings, protocol
  execution, and Matrix sessions; the package cannot execute provider code;
- `code_intelligence`: an isolated code-intelligence integration. The first is
  the separately built GPL Zed adapter and its exact private server. Schema 2
  owns both the executable graph and launch/readiness bindings; schema 1 is
  retained for previously published legacy adapters;
- `telemetry_backend`: a data-only exporter contract under the existing
  explicit Controller and Machine telemetry policy;
- `workspace_extension`: repository resource views, exact Plugin dependencies
  and a user-managed connection capability, rendered by the common workbench;
- `memory_backend`: a data-only memory service declaration (protocol, exact
  MCP tools, recall/observe) whose binding is Machine-private;
- `call_profile`: data-only managed-call purposes and agent-facing guidance;
  the call mechanism and sandbox remain core.

The generic Plugin identity is the repository, publication, discovery,
installation, rollback, and uninstall boundary. A Provider package is only the
typed payload of an `agent_provider` Plugin: it has no independent signature,
Catalog, installation slot, or Machine lifecycle. Zed uses the same signed
Plugin generation lifecycle while remaining process-isolated rather than an
in-process Rust dependency.

## Component boundary

Components contain reusable implementation or contracts, never an independently
installed product. Every active component is also a distributable package: Cargo
crates for Rust SDKs and npm source packages with explicit exports for
TypeScript, schemas, and runtime tooling. Matrix consumes TypeScript components
by package name rather than reaching into their source directories. The registry
includes the plugin contract, versioned plugin host API, Web app shell, reactive
store, optimistic sync and IndexedDB adapter, Provider SDK/UI/runtime tooling,
and the Zed code-intelligence contract. Matrix no longer stages or imports
`shared-utils`.

Each component release records:

- an exact component version;
- every source path owned by that component;
- a deterministic SHA-256 digest of those sources.
- its Cargo/npm package name and package manifest.

Plugins pin exact component versions and the exact component release. Ranges,
implicit workspace versions, private packages, missing public exports, and
moving references are invalid.

## Independent Plugin releases

Claude Code 3.20.191 applies the session's context renewal policy to subagents:
a `SendMessage` to one idle past the policy with enough context is declined and
tells the caller to start a new agent; sending again resumes it. See
[context renewal](context-rollover.md#subagents). It stays on component release
3.271.0.

Claude Code 3.20.190 gives subagents the one-hour prompt cache that the main
conversation already has, with `CLAUDE_CODE_SUBAGENT_PROMPT_CACHE_TTL=1h` (an
explicit value wins). Claude Code defaults to five minutes there, so a subagent
that waited longer wrote its whole context again: on OVH, 492 times and 106 of
152 million written tokens in the 24 hours before 2026-12-23 20:00 UTC, for a
subagent cache hit rate of 88% against 97% in main conversations. Read the TTL
that applied from `usage.cache_creation` in the `subagents/*.jsonl` transcripts;
native OTLP reports no split for subagent requests. It stays on component
release 3.271.0.

Claude Code 3.20.189 is an unpublished source-only patch version on component
release 3.271.0: only a startup test changed, not the runtime.

Component release 3.273.0 records Machine browser 1.1.4. Its guarded policy
also blocks local files and internal pages, as the ordinary policy does. Chrome, the
Ubuntu closure, the display server and the launcher behavior are unchanged.
No shared component changes.

Component release 3.272.0 records Machine browser 1.1.3 with Google Chrome
159.0.8154.112 (from 157.0.8103.38) and the current Ubuntu 26.04 runtime
closure. The patched display server, policies and launcher behavior are
unchanged. A profile opened by this runtime needs Reset on an older one.
No shared component changes.

Component release 3.271.0 records provider-runtime 1.3.126 with
claude-agent-acp 0.119.0 (Claude Agent SDK 0.3.353). Claude Code 3.20.188
builds it from source with all 5 deltas rebased without conflict; Claude
DeepSeek 3.1.197 uses the registry package. The adapter now sends the server's
summary of prose between tool calls as reply text instead of thinking, its
option probes skip credential helpers named by a folder's settings, and session
lists report the requested directory. The native CLI stays at 2.1.354. The other
9 Plugins pinning provider-runtime advance one patch version.

Component release 3.270.0 records provider-runtime 1.3.125 with the native
Claude Code CLI 2.1.354 (ACP 0.118.1 unchanged). That CLI makes Claude Opus 5.6
and Sonnet 5.6 the default `opus` and `sonnet` models, so Claude Code 3.20.187
keeps its preset aliases and only names the new generation in preset details;
Claude DeepSeek 3.1.196 follows the shared CLI pin. All 11 native probes ran
offline against the pinned binary: Monitor's description changed, shell
snapshot names lost their timestamp (probe normalization accepts both), and
tool results now carry NUL as a space in Read, Bash and image reads; the
baselines follow. The other 9 Plugins pinning provider-runtime advance one
patch version.

Component release 3.269.0 records Zed 1.39.26. Its private server keeps the
1.15.0 source but builds with its own stable Rust 1.98.1 pin, independent of the
workspace toolchain, and compiles its static C libraries from vendored source.
No shared component changes.

Component release 3.268.0 records provider-runtime 1.3.124 with
its owned Antigravity ACP package 1.0.87. Antigravity (0.2.138) classifies
startup empty-catalog failures (`errorreport.go: [failed to construct
executor: ]plan model not specified; you must specify a valid model`) as
non-recoverable `MODEL_NOT_FOUND` (`provider_model_not_found`) failures and
recycles the broken `agy` worker cleanly instead of silently finishing the turn
with `end_turn`. The other 10 Plugins pinning provider-runtime advance one patch
version.

Component release 3.264.0 records provider-runtime 1.3.121 with upgraded
upstream provider CLIs, ACP adapters, and Node 24.24.0 LTS across all 11 Agent
Provider Plugins:
- `antigravity` `0.2.135`: pins `google-antigravity-cli` `1.6.1` and Node `24.24.0`
  (verified with `agy-evidence-probe`).
- `claude-code` `3.20.181` and `claude-deepseek` `3.1.192`: pin native Claude
  Code `2.1.353`, source-built `claude-agent-acp` `0.118.1` (all 5 deltas
  rebased, 5,547 upstream tests pass), and Node `24.24.0`. Remote Claude facade
  follows 2.1.353 measured behavior (large PDF default 1-10 page rendering,
  updated non-UTF-8/NUL refusal wording, leading-`sleep` timeouts moving to the
  background, `DesignSync` removal).
- `codex` `3.7.23` and `codex-deepseek` `3.1.191`: pin native Codex `0.179.0`,
  source-built `codex-acp` `2.16.1` (10 deltas kept, `server-overloaded-failure`
  dropped after upstream #874, 3,300 upstream tests pass), and Node `24.24.0`.
- `grok` `3.2.133`: pins `xai-grok` `1.0.116` (all 31 billing capture cases
  unchanged).
- `deepseek-harness` `1.0.148`: pins `@deepseek-ai/dsh` `0.3.0-rc.4` and Node
  `24.24.0`.
- `matrix-pi-{anthropic,deepseek,gemini,openai}` advance one patch with Node
  `24.24.0`.

Component release 3.263.0 records provider-runtime 1.3.120 with
its owned Antigravity ACP package 1.0.86. Antigravity (0.2.134) continues a
turn in place after a closed set of network failures reaching the Google
backend (non-TLS reply, EOF, connection reset or refused, timeouts, DNS), with
a 5 s then 20 s backoff, instead of ending every running turn at once. The
other 10 Plugins pinning provider-runtime advance one patch version.

Component release 3.262.0 records provider-runtime 1.3.119 with
its owned Antigravity ACP package 1.0.85. A project `.mcp.json` starts no server
in Claude Code (3.20.179) or Antigravity (0.2.133) until the operator pins that
exact file, and Claude Code and Codex (3.7.21) mount MCP bindings in sessions
without an execution binding. The other eight Plugins pinning provider-runtime
advance one patch version.

Component release 3.261.0 records provider-runtime 1.3.118 with
its owned Antigravity ACP package 1.0.84. The shared execution connection reads
whether the keeper isolates the session, and Claude Code (3.20.178)
adds the reason and the remedy when an isolated session's view refused a path.
The other ten Plugins pinning provider-runtime advance one patch version.

Component release 3.260.0 records provider-runtime 1.3.117 with
Antigravity 0.2.131 (ACP adapter 1.0.83). A turn the model ends
cleanly without any visible text after its last tool call continues once inside
the same turn, then fails with a visible error instead of ending as an empty
success. The other ten Plugins pinning provider-runtime advance one patch
version.

Component release 3.259.0 records provider-runtime 1.3.116 with
its owned Antigravity ACP package 1.0.82. The shared execution connection reads the
project environment the keeper announces, and the Claude Code (3.20.176) and
Antigravity (0.2.130) tool layers source its activation script inside agent
commands; see [execution environments](execution-environments.md). A keeper
that announces none, which is the default, leaves every command as before. The
other nine Plugins pinning provider-runtime advance one patch version.

Component release 3.255.0 records `cowboy.provider-runtime` 1.3.113:
`deepseek-harness` 1.0.140 adds Studio remote / split-execution mode
(`provider.execution-jsonrpc.v1` + `runtime.behavior.execution` pinned to the
accepted `0.159.3` executor digest) backed by Matrix-owned Cordis remote
filesystem and subprocess plugins (`execution-descriptor.mjs`,
`remote-execution.mjs`, `remote-fs.mjs`, `remote-subprocess.mjs`, and shared
`execution-connection.mjs`) that route workspace files, search (`rg`), shell,
and background jobs to the bound project Machine while failing closed on
descriptor or connection errors and preserving colocated mode when
`COWBOY_EXECUTION_DESCRIPTOR` is absent. The ten other Plugins pinning
`provider-runtime` advance one patch version with unchanged runtime pins
(`antigravity` 0.2.127, `claude-code` 3.20.172, `claude-deepseek` 3.1.184,
`codex` 3.7.14, `codex-deepseek` 3.1.183, `grok` 3.2.125,
`matrix-pi-anthropic` 0.1.10, `matrix-pi-deepseek` 0.1.30,
`matrix-pi-gemini` 0.1.14, `matrix-pi-openai` 0.1.26).

Component release 3.254.0 records `cowboy.provider-runtime` 1.3.112:
`@deepseek-ai/dsh` 0.3.0-rc.2 (with `web-deepseek-api` fetch overlay updated
to `fetchApiKeyEnv` / `fetchBaseURL`) for `deepseek-harness` 1.0.139;
`codex-deepseek-gateway` 0.3.2 (Columbus `7fa8ad16`, DeepSeek Codex setup
1.7.0 `codex-models.json` for DeepSeek-V4.1-Flash-1214), native Codex 0.177.4
and Codex ACP 2.15.0 (all ten deltas rebased onto v2.15.0; see the
[Codex runtime notes](../plugins/codex/runtime/README.md)) for `codex-deepseek`
3.1.182 and `codex` 3.7.13. The eight other Plugins pinning `provider-runtime`
advance one patch version with unchanged runtime pins (`antigravity` 0.2.126,
`claude-code` 3.20.171, `claude-deepseek` 3.1.183, `grok` 3.2.124,
`matrix-pi-anthropic` 0.1.9, `matrix-pi-deepseek` 0.1.29, `matrix-pi-gemini`
0.1.13, `matrix-pi-openai` 0.1.25).

Component release 3.248.0 records provider-runtime 1.3.107 and
cowboy-antigravity-acp 1.0.79. Antigravity 0.2.121 automatically continues
up to twice after an INVALID_ARGUMENT interruption on an accepted SSE stream.
Upfront HTTP 400 responses still fail immediately. The ten other providers
pinning provider-runtime advance one patch for the new component pin.

Antigravity 0.2.115 keeps component release 3.240.0 and its unchanged closure.
The Workshop plan-mode canary of 0.2.113 still refused `call_mcp_tool`: `agy-hook`
is the native `cowboy-agy-relay`, whose split, managed and direct-native gates
now resolve lazy MCP calls exactly like `mcp-call.mjs`. The shared
direct-native policy fixture carries the observed `call_mcp_tool` payloads.

Component release 3.239.0 records provider-runtime 1.3.103 with
`cowboy-antigravity-acp` 1.0.78. agy 1.5.29 ignores the session
`forceAllToolsEager` opt-in and still reaches MCP tools through
`call_mcp_tool`, which split execution's `PreToolUse` gate refused (Workshop
canary of Antigravity 0.2.112). The hook, the proxy's permission layer and tool
provenance now resolve `call_mcp_tool` to `mcp_<ServerName>_<ToolName>` and
apply exactly that name's rule in every mode, denying unresolvable calls; the
facade marks its tools `antigravity/alwaysLoad`. Antigravity 0.2.113 pins it;
the other Plugins pinning provider-runtime advance one patch version with
unchanged runtime bytes (claude-code 3.20.158, claude-deepseek 3.1.171, codex 3.7.1, codex-deepseek 3.1.170, deepseek-harness 1.0.127, grok 3.2.112, matrix-pi-deepseek 0.1.17, matrix-pi-openai 0.1.13).

Component release 3.238.0 records provider-runtime 1.3.102: `google-antigravity-cli`
1.5.29 (GitHub release archives for linux-x86_64, linux-aarch64 and
macos-aarch64, SHA-256 matching the published asset digests) and
`cowboy-antigravity-acp` 1.0.77. agy 1.5.26 loads client MCP tools lazily
through `call_mcp_tool`; the proxy now requests
`_meta.antigravity.forceAllToolsEager` on every session it creates so the
facade, Matrix MCP and user MCP tools keep their exact `mcp_<server>_<tool>`
names for the `PreToolUse` gate. agy 1.5.25 makes hook execution errors fail
open; see the owner decision in
[the real-accounts design](antigravity-real-accounts-design.md#hook-execution-errors-fail-open-owner-decision-2026-12-12).
Antigravity 0.2.112 pins it (0.2.111 was recorded in 3.237.0 but never
published); the other Plugins pinning provider-runtime advance one patch
version with unchanged runtime bytes (claude-code 3.20.157, claude-deepseek 3.1.170, codex 3.6.119, codex-deepseek 3.1.169, deepseek-harness 1.0.126, grok 3.2.111, matrix-pi-deepseek 0.1.16, matrix-pi-openai 0.1.12).

Component release 3.237.0 records `cowboy.provider-runtime` 1.3.101, whose
only change is the private Grok CLI pin: 1.0.100 → 1.0.106, the upstream npm
`latest` (stable) channel. The offline billing capture reproduces every
collector case unchanged, so `GROK_CLI_VERSION` and the fixture advance with
it. Grok 3.2.110 ships it; the other 8 Plugins that pin provider-runtime
take source-only patch versions (antigravity 0.2.111, claude-code 3.20.156, claude-deepseek 3.1.169, codex 3.6.118, codex-deepseek 3.1.168, deepseek-harness 1.0.125, matrix-pi-deepseek 0.1.15, matrix-pi-openai 0.1.11)
with unchanged native pins and presets.

Component release 3.235.0 records `cowboy.provider-runtime` 1.3.99, whose
lock pins native Codex 0.177.3 and Codex ACP 2.14.0 (the source-built
delta series is rebased onto v2.14.0; see the
[Codex runtime notes](../plugins/codex/runtime/README.md)) beside 3.234.0's
Claude pins. Codex 3.6.116 and Codex DeepSeek 3.1.166 carry the new private
pins. The other Plugins pinning provider-runtime advance one patch version
with unchanged runtime pins (antigravity 0.2.109, claude-code 3.20.154,
claude-deepseek 3.1.167, deepseek-harness 1.0.123, grok 3.2.108,
matrix-pi-deepseek 0.1.13, matrix-pi-openai 0.1.9).

Component release 3.234.0 records `cowboy.provider-runtime` 1.3.98: native
Claude Code 2.1.346 and Claude Agent ACP 0.117.1 (Agent SDK 0.3.341, ACP SDK
2.14.0) for Claude Code 3.20.153 and Claude DeepSeek 3.1.166. The
`cowboy-v2-hooks` delta is rebased onto upstream's `next` steering default; a
Matrix steer that asks for `now` still interrupts. The other three deltas are
unchanged. The remote Claude facade follows the re-measured native wording of
the NUL-byte and moved-command texts, turns `failglob` off with `extglob`, and
carries the hook input's new `model` and `context_window`. Every other Plugin
that pins the component advances one patch version without behavior changes:
antigravity 0.2.108, codex 3.6.115, codex-deepseek 3.1.165, deepseek-harness
1.0.122, grok 3.2.107, matrix-pi-deepseek 0.1.12 and matrix-pi-openai 0.1.8.

Component release 3.218.0 retires the first-party `matrix` memory-backend
Plugin with an explicit `plugin_removals` entry. The registry and worker
projection advertise only `zion` 1.0.3 for new memory enrollment. Immutable
historical release records and signed package readers are retained for
inspection, uninstallation and retirement.

The changed component packages are `cowboy.plugin-contract` 1.15.0,
`cowboy.plugin-sdk` 1.25.1, `cowboy.memory-client` 0.3.1 and
`cowboy.provider-runtime` 1.3.85 (owned Antigravity ACP 1.0.74). The closed
memory contract, Provider adapters, Machine relay, experiment enrollment and
Tools documents now use only Zion at runtime. Retained private direct MCP
routes normalize to the canonical route, the native Antigravity bridge
supports Zion resource reads, and Claude's source builder keeps upstream
session-index fixtures outside any Git worktree. The remaining eleven
first-party Plugins advance their exact component pins and source versions:
Antigravity 0.2.94, Claude Code 3.20.138, Claude DeepSeek 3.1.152,
Codex 3.6.100, Codex DeepSeek 3.1.151, DeepSeek Harness 1.0.108,
GitHub 0.2.22, Grok 3.2.93, Machine Browser 1.0.19, Review 1.0.28 and
Zed 1.39.19. Zed and Machine Browser carry their corresponding private
launcher/adapter version pins; upstream native releases are unchanged.
This preserves the Background dock changes in main's 3.217.0 release.

This is source integration metadata, not publication or activation. Follow
the [Zion-only upgrade instructions](matrix-memory.md#upgrading-to-zion-only-memory)
before upgrading a Machine that has an old memory Plugin or binding.

Independent Plugin release `codex` 3.6.95 (on component release 3.213.0) allows
local `codex app-server` loopback OTLP request observation under split execution
in `plugins/codex/runtime/otel-observation.mjs` while keeping all fail-closed
configuration and probe checks. No component changes.

Component release 3.208.0 records Codex 3.6.90, adding the profile-owned
`EXECUTOR_COMPACT_PROMPT` to `executor_v1` delegation launches in
`plugins/codex/runtime/launch.mjs`. No component changes.

Component release 3.207.0 records `cowboy.provider-sdk` 3.9.0 (additive
`runtime.delegation_profiles` contract and typed `CodexDelegationConfig`),
`cowboy.plugin-sdk` 1.24.0, `@cowboy/provider-ui` 3.10.0 (`PROVIDER_SDK_VERSION`
`3.9.0`), and `@cowboy/provider-authoring` 1.0.23. Codex 3.6.89 adds the signed
`executor_v1` delegation launch profile, typed delegation config overrides,
delegation memory-recall skipping, and the `sol-6-2-high` / `sol-6-2-xhigh`
presets. The other twelve first-party Plugins pinning `cowboy.plugin-sdk`
advance by one source patch version with unchanged runtime bytes (`antigravity`
0.2.85, `claude-code` 3.20.128, `claude-deepseek` 3.1.143, `codex-deepseek`
3.1.142, `deepseek-harness` 1.0.99, `github` 0.2.20, `grok` 3.2.84,
`machine-browser` 1.0.17, `matrix` 1.0.19, `review` 1.0.26, `zed` 1.39.17,
`zion` 1.0.1).

Component release 3.205.0 records the Matrix Phase B rebrand in
`cowboy.app-shell` 1.1.47, `cowboy.state-store` 2.1.3,
`cowboy.provider-ui` 3.9.1 and `cowboy.provider-runtime` 1.3.76 (owned
Antigravity ACP 1.0.66). Exact peer pins advance state-sync to 1.5.3,
state-sync-idb to 1.8.7 and provider-authoring to 1.0.22. The seven
Provider Plugins that consume the changed runtime/UI closure and the Review
Plugin advance to new source versions. Other Plugin versions, the historical
component registry, the Matrix component and publisher identities, and the
Cardea/Zion signing contracts are unchanged. This is source integration
metadata; no signed release has been published here.

Component release 3.203.0 records Zed 1.39.15, updating the Zed adapter lockfile
to `serde_json` 1.0.157 (RUSTSEC-2026-0649, pulling `foldhash` under the
OSI-approved `Zlib` license). No component changes.

Antigravity 0.2.63 uses component release 3.181.0 and retains the native
launch source and runtime artifacts from 0.2.62. It restores
`gemini-neon-high` (`gemini-4-neon` with `thought_level=high`) as the default
preset and sets matching `default_preferences`. Accounts can create a session
with that default before they have an Orchestrator grant or after an `agy`
upgrade while the grant awaits verification. Session, fork, and folder pickers
offer `orchestrator-neon` to granted accounts. Managed calls exclude it.

Antigravity 0.2.60 changes only its Plugin source on component release
3.179.0: an `orchestrator-neon` preset (model `gemini-pro-orchestrator-neon`,
which advertises no thinking level) is the Create picker's default, and
`default_preferences` follow it as the preset contract requires. Managed calls
route by model family and Swarm members take models from the coordinator's
confirmed catalog, so neither moves to Orchestrator. Child subagents under
Orchestrator still need the account's `accounts.antigravity_orchestrator_grants`
entry for the bundled `agy` build.

Codex 3.6.61 changes only its Plugin source on component release 3.178.0: the
`cowboy-prompt-suggestions` codex-acp delta offers a per-session
`prompt-suggestions` option, so the predicted next prompt and its extra
high-effort sample can be switched off in Run configuration
([Codex runtime notes](../plugins/codex/runtime/README.md)).

Zed 1.39.11 changes only its Plugin source on component release 3.121.0: the
adapter's lock moves `url` to 2.5.9 for RUSTSEC-2026-0592 (unbounded
recursion in `Url::origin()` on nested `blob:` URLs). Native pins and its
component release are unchanged.

Component release 3.191.0 records `cowboy.provider-runtime` 1.3.63, whose
only changes are three test-only `antigravity-acp` fixes for gate flakes.
`facade-forgotten.test.mjs` holds a forgotten helper's reads until the fake
executor reports the process forgotten instead of for a fixed 600 ms
(`test-endpoint.mjs` reports forgotten processes and accepts a promise as a
request delay). `launch.test.mjs` closes a layout's sessions before
removing its directory, so a live fake `agy` can no longer fail the removal
and leak past the skipped cleanup. `post-edit.test.mjs` R15-M1 no longer
expects a successful 64 KiB publish within 250 ms. No shipped
`cowboy-antigravity-acp` file changes; the seven Providers pinning
provider-runtime advance one unpublished patch version (antigravity 0.2.70,
claude-code 3.20.113, claude-deepseek 3.1.129, codex 3.6.72, codex-deepseek
3.1.128, deepseek-harness 1.0.85, grok 3.2.70).

Component release 3.189.0 reconciles the two source histories forked from
3.182.0: main's 3.183.0–3.184.0 records and the phase-2 task branch's
3.186.0–3.188.0 candidate records. All historical entries remain unchanged.
The fork is fingerprinted in the component history checker, which validates
both lineages independently and requires the merged release to advance both
tips. The two historical Codex 3.6.67 snapshots are not a new publication
identity: the merged source uses Codex 3.6.70. Review retains main's 1.0.23
identity and 3.184.0 pin. The merged runtime is
`cowboy.provider-runtime` 1.3.62, with Antigravity ACP 1.0.53 and freshly
versioned dependent Agent Plugins. This is source integration metadata, not a
Plugin publication or Machine activation.

Component release 3.186.0 records the Antigravity 1.5.22 archive pins and
the private Darwin socket root in `cowboy-antigravity-acp` 1.0.50. The
merged release carries forward the source-built Codex and Claude ACP v2
adapters with the upstream Node and Claude CLI upgrades.

Component release 3.182.0 records `cowboy.provider-runtime` 1.3.57.
It merges the private Node 24.23.0 LTS and upstream CLI/ACP runtime pin
upgrades onto `main` alongside `cowboy-antigravity-acp` 1.0.48 (from 3.181.0)
and the Claude Code `opus-max` preset, and versions every Agent Plugin that
pins `cowboy.provider-runtime`.

| Plugin | Version | Private runtime pins |
| --- | --- | --- |
| Claude Code | 3.20.106 | Claude Code 2.1.333 and Claude Agent ACP 0.114.0 (adds `opus-max` preset) |
| Claude DeepSeek | 3.1.123 | Claude Code 2.1.333 and Claude Agent ACP 0.114.0 |
| Codex | 3.6.65 | Codex 0.172.0 and Codex ACP 2.13.0 |
| Codex DeepSeek | 3.1.122 | Codex 0.172.0 and Codex ACP 2.13.0 |
| DeepSeek Harness | 1.0.79 | dsh 0.2.2-rc.5, the upstream npm `latest` RC |
| Grok | 3.2.64 | Grok CLI 1.0.100 from the public stable channel |
| Antigravity | 0.2.64 | agy 1.5.20 and `cowboy-antigravity-acp` 1.0.48 pending dedicated-account acceptance of 1.5.22 |

The Claude Agent SDK 0.3.333 declares native Claude 2.1.333. Codex ACP
2.13.0 declares native Codex `^0.172.0`, which excludes 0.173.0. Grok
Build 2.x uses a different distribution and requires separate authentication
and ACP acceptance. DeepSeek Harness omits dependency source maps to fit the Machine archive entry
limit. The DeepSeek gateways retain their exact Columbus source revisions. Existing model presets and accounting definitions carry forward (with Claude Code adding `opus-max` for high-risk Opus 5.5 review routing).
The updated agy evidence probe measures the current bounded log read in an
isolated HOME, without a model turn or Service credentials.

Component release 3.180.0 records `cowboy.provider-runtime` 1.3.55
(`cowboy-antigravity-acp` 1.0.47), adding Stage 4 `run_workflow` (`RunWorkflow`,
`StopWorkflow`, `Finish` schema tool, workflow child launch-policy enforcement,
chunked `process/read` cursor protocol, and fail-closed git verification on
writable workflow child `Finish`) on Machine protocol 61. All 7 agent provider
plugins pinning `cowboy.provider-runtime` advance by one patch version
(`antigravity` 0.2.61, `claude-code` 3.20.104, `claude-deepseek` 3.1.121,
`codex` 3.6.63, `codex-deepseek` 3.1.120, `deepseek-harness` 1.0.77, `grok`
3.2.62).

Component release 3.179.0 records `cowboy.provider-sdk` 3.8.0,
`cowboy.plugin-sdk` 1.22.0, `cowboy.provider-ui` 3.9.0 (`PROVIDER_SDK_VERSION =
"3.8.0"`), and `cowboy.provider-authoring` 1.0.21, releasing the additive
`runtime.automation_profiles` contract (`AutomationRuntimeProfile`:
`read_only_v1`, `interactive_v1`, `unattended_v1`, `workspace_write_v1`)
introduced by Matrix Automations Step 0 reader floors. All 12 first-party
plugins advance by one patch version with unchanged runtime bytes (`antigravity`
0.2.59, `claude-code` 3.20.103, `claude-deepseek` 3.1.120, `codex` 3.6.62,
`codex-deepseek` 3.1.119, `deepseek-harness` 1.0.76, `github` 0.2.18, `grok`
3.2.61, `machine-browser` 1.0.15, `matrix` 1.0.16, `review` 1.0.20, `zed`
1.39.14).

Component release 3.178.0 records `cowboy.provider-runtime` 1.3.54
(`cowboy-antigravity-acp` 1.0.46), adding strictly fenced in-turn automatic
continuation for transient non-refusal Antigravity backend step failures (HTTP
404 `NOT_FOUND` and terminal 5xx), non-recoverable stale local model-catalog
handling (`MODEL_NOT_FOUND`), and negotiated clean turn-boundary worker
recycling (`matrix.dev/cleanRecycle` v1): (1) `evidence.mjs` detects bisected
lines and multiline `REQUEST_FAILURE` JSON payloads (rewinding cursor and
marking incomplete), treats every anchored `errorreport.go` executor error as
superseding earlier failures, tracks native `CANCELLED`/499 outcomes, and
allowlists strictly transient 404/5xx retries without parking accounts; (2)
`proxy.mjs`, `presentation.mjs`, `subagents.mjs`, and `launch.mjs` add bounded
in-turn `<cowboy_step_recovery>` continuations with per-replay persisted
occurrence counts, contiguous post-backoff and correction gap reads that fold
refusals/catalog misses/progress/cancellations even across Stop, concurrent
root/subagent log-overlap isolation, immediate process-wide catalog fencing,
untruncated terminal warning parsing, positive pre-dispatch zero-usage proofs
with `partial_turn_usage` reporting, and negotiated last-reply worker
recycling across both success and refusal replies; and (3) `acp.rs`,
`acp_prompt_finish.rs`, `acp_wrap_up.rs`, `worker.rs`, `core/hub_queue.rs`, and
`remote_runtime/snapshot.rs` close `cmd_rx` before reverse-FIFO prompt salvage,
defer `TurnStarted` and ledger admission until `prompt_lock` acquisition, bind
`TurnEnded` to explicit turn IDs, preserve cancelled error-data usage, honor
error-reply recycling while keeping failure/account holds, and auto-revive
eligible unpaused queued follow-ups on `provider_worker_recycled` clean exits.
`antigravity` advances to 0.2.58, and the six companion Providers pinning
`cowboy.provider-runtime` advance by one patch version with unchanged runtime
bytes (`claude-code` 3.20.102, `claude-deepseek` 3.1.119, `codex` 3.6.60,
`codex-deepseek` 3.1.118, `deepseek-harness` 1.0.75, `grok` 3.2.60).

Component release 3.177.0 records `cowboy.provider-runtime` 1.3.53
(`cowboy-antigravity-acp` 1.0.45), delivering Stage 3 of Antigravity
orchestration (Matrix-Hosted Swarm): `swarm-durable.mjs`, `facade-tools.mjs`,
`facade.mjs`, `extensions.mjs`, `launch.mjs`, `proxy.mjs`, `presentation.mjs`,
and `plan-gate.mjs` add the compact `Swarm` and `SwarmBoard` facade tools over
Matrix MCP (`matrix_read`/`matrix_execute` with deterministic operation IDs),
strict fail-closed `descriptor.swarm_policy` parsing, depth-scoped worker tool
gating (depth-1 workers expose `Swarm` + `SwarmBoard`; depth-2 helpers expose
`SwarmBoard` only; read-only and MCP restrictions fail closed), and live
`cowboySwarm` capability sync while preserving the 52 KiB Priority-1 tool
budget. `antigravity` advances to 0.2.57, and the six companion Providers
pinning `cowboy.provider-runtime` advance by one patch version with unchanged
runtime bytes (`claude-code` 3.20.101, `claude-deepseek` 3.1.118, `codex`
3.6.59, `codex-deepseek` 3.1.117, `deepseek-harness` 1.0.74, `grok` 3.2.59).

Component release 3.176.0 records `cowboy.provider-runtime` 1.3.52
(`cowboy-antigravity-acp` 1.0.44), fixing two live production issues discovered
during Antigravity M3 acceptance: (1) `extensions.mjs`, `facade.mjs`, and
`proxy.mjs` now synchronize live Controller capabilities (`commands`,
`orchestrator_accepted`, `subagents.enabled`/`worktrees`) from `matrix_status`
when the first turn opens (and on-demand before Tier B / background calls) and
emit `notifications/tools/list_changed` (`capabilities.tools.listChanged: true`),
preventing new or reloaded sessions whose startup `matrix mcp initialize` raced
ahead of call-gateway reconciliation from freezing capabilities at `false`; and
(2) `facade-tools.mjs` (`applyAgyToolBudget`) and `facade.mjs` enforce a
priority-preserving 52 KiB / 90-tool budget across root and subagent MCP tool
lists so Priority 1 tools (`ReadFile`, `Subagent`, `memory_put`, core facade,
Matrix, and Matrix tools) are never evicted when many user MCP tools exceed
`agy`'s ~64 KiB eager declaration limit. `antigravity` advances to 0.2.56, and
the six companion Providers pinning `cowboy.provider-runtime` advance by one
patch version with unchanged runtime bytes (`claude-code` 3.20.100,
`claude-deepseek` 3.1.117, `codex` 3.6.58, `codex-deepseek` 3.1.116,
`deepseek-harness` 1.0.73, `grok` 3.2.58).

Component release 3.175.0 records `cowboy.provider-runtime` 1.3.51
(`cowboy-antigravity-acp` 1.0.43), delivering Stage 2 of Antigravity M3
(complete subagents): the facade exposes the unified 5-tool subagent surface
(`Subagent`, `SendSubagentMessage`, `ManageSubagents`, `DefineSubagent`,
`StopSubagent`) backed by built-in `self`/`research` and custom types
(`subagent-definitions.mjs`), multi-turn Tier A idle retention (`MAX_IDLE_CHILDREN = 16`
LRU) with `reopen()` and plan-mode read-only `research` support, strict
per-channel `readOnly`/`allowMcp`/depth-1 extension filtering (`channelKind: "subagent"`),
strict fail-closed `descriptor.subagent_policy` validation in `launch.mjs`, and
the capability-gated durable Tier B bridge (`subagent-durable.mjs`) for
cross-turn `background: true` and isolated `share`/`branch` worktree subagents
on Machine protocol 58. `antigravity` advances to 0.2.55, and the six companion
Providers pinning `cowboy.provider-runtime` advance by one patch version with
unchanged runtime bytes (`claude-code` 3.20.99, `claude-deepseek` 3.1.116,
`codex` 3.6.57, `codex-deepseek` 3.1.115, `deepseek-harness` 1.0.72, `grok`
3.2.57).

Component release 3.174.0 records `cowboy.provider-runtime` 1.3.50
(`cowboy-antigravity-acp` 1.0.42), delivering Stage 1 of Antigravity M1 (D3
cross-turn Target Machine background commands) and M2 (`agy` Orchestrator
support): `extensions.mjs` and `facade.mjs` advertise capability-gated
`RunCommand({ background: true })` / `commands.*` routing (preserving
`shellCwd`, propagating `outcome_unknown` as `UncertainEffect`, and blocking
child subagents) and propagate Controller's `(account_id, agy_build)`
Orchestrator acceptance capability; `subagents.mjs` maps Orchestrator models
to an undefined quota group and fails closed on child subagent replay unless
explicitly accepted via `accounts.antigravity_orchestrator_grants` on Provider
releases `>= 0.2.54`. `antigravity` advances to 0.2.54, and the six companion
Providers pinning `cowboy.provider-runtime` advance by one patch version with
unchanged runtime bytes (`claude-code` 3.20.98, `claude-deepseek` 3.1.115,
`codex` 3.6.56, `codex-deepseek` 3.1.114, `deepseek-harness` 1.0.71, `grok`
3.2.56).

Component release 3.173.0 records `cowboy.provider-runtime` 1.3.49
(`cowboy-antigravity-acp` 1.0.41), fixing Antigravity `agy` 1.5.20 (`ccpahttp`)
backend evidence classification and silent turn-truncation recovery:
`evidence.mjs` parses `transport error (<RpcStatus>, HTTP <Code>)` step-failure
and retry lines alongside the legacy `STATUS (code NNN)` format so 429/403
refusals are never missed and records unrecovered terminal step failures
(such as `NOT_FOUND` 404 or `INVALID_ARGUMENT` 400); `proxy.mjs` and
`subagents.mjs` fail such aborted `end_turn` replies with structured
`antigravity_step_failed:<slug>` (`errorKind: "provider_step_failed"`) without
parking the account or triggering spurious schema-correction prompts; and
`plugins/antigravity/provider.json` classifies `antigravity_step_failed:` with
`keep_worker_alive: true` and `retry_once_without_visible_update: false`.
`antigravity` advances to 0.2.53, and the six companion Providers pinning
`cowboy.provider-runtime` advance by one patch version with unchanged runtime
bytes (`claude-code` 3.20.97, `claude-deepseek` 3.1.114, `codex` 3.6.55,
`codex-deepseek` 3.1.113, `deepseek-harness` 1.0.70, `grok` 3.2.55).

Component release 3.172.0 records `cowboy.plugin-sdk` 1.21.0 and `cowboy.provider-runtime` 1.3.48 (`cowboy-antigravity-acp` 1.0.40), delivering the remaining Antigravity <-> Claude convergence phases: `plugin-sdk` adds the first-class `named-native` usage collector contract (`UsageCollectorKind::NamedNative`, `named_native_command`, `named_native_args`) adopted by `plugins/antigravity/host.json`, while `matrix-plugin-pack` retires `account_sandbox_v1` for new packages; `provider-runtime` shares `diagnostics-client.mjs` and `post-edit-notes.mjs` across `antigravity` (async non-blocking post-edit delivery + conservative `suspension` classifier in `evidence.mjs`) and `claude-code` (shared `/diagnostics` WS post-edit bridge with diagnostics-only attempt nonce stripped before vendor). All 12 first-party plugins advance by one patch version (`antigravity` 0.2.52, `claude-code` 3.20.96, `claude-deepseek` 3.1.113, `codex` 3.6.54, `codex-deepseek` 3.1.112, `deepseek-harness` 1.0.69, `github` 0.2.17, `grok` 3.2.54, `machine-browser` 1.0.14, `matrix` 1.0.15, `review` 1.0.18, `zed` 1.39.13).

Component release 3.171.0 records provider-runtime 1.3.47, delivering Phase 2A and Phase 2B
Antigravity <-> Claude convergence upgrades in `cowboy-antigravity-acp` 1.0.39 and
`claude-code` 3.20.95: Antigravity eliminates duplicate initialize/session-open readiness
probes and parallelizes `fs/canonicalize` + `fs/getMetadata` during projection/skill
discovery, adds mutually exclusive 1-based line-range reads and bounded target-side PDF
rendering (`ReadFile`) with guaranteed temp cleanup, adds a `file_buffers`-aware keyed read
cache for `EditFile`/`WriteFile` preserving strict first-write absence validation, adds
foreground-only persistent `cwd` and continuous-stream read throttling to `RunCommand`, and
adds same-quota-group `Subagent` `model` overrides; Claude Code adds canonical-path
deduplication (preventing `CLAUDE.md -> AGENTS.md` double injection) alongside opt-in
`AGENTS.md` and `.agents/skills` discovery. `antigravity` advances to 0.2.51, `claude-code`
to 3.20.95, and companion agent providers pinning `cowboy.provider-runtime` advance by one
patch (`claude-deepseek` 3.1.112, `codex` 3.6.53, `codex-deepseek` 3.1.111,
`deepseek-harness` 1.0.68, `grok` 3.2.53).

Component release 3.170.0 records provider-runtime 1.3.46, slimming Antigravity's
runtime in `cowboy-antigravity-acp` 1.0.38: switch Antigravity to the shared
`acp_runtime` Node.js component (`bundle_node: false`), wrap `agy-proxy` with
V8 `--optimize-for-size` and host-scoped `jemalloc` (stripped before spawning
`agy` in both `launch.mjs` and `usage.mjs`), ship the standalone static musl
`cowboy-agy-relay` binary (`plugins/antigravity/relay/`) for both the MCP
facade relay and `agy-hook` `PreToolUse` gate, and add per-instance `owner.sock`
liveness markers with safe `ECONNREFUSED`-verified orphan `/tmp/cowboy-agy-*`
and 7-day dead-PID log cleanup. Antigravity 0.2.50 pins it; the other six
Providers pinning provider-runtime advance one patch version with unchanged
runtime bytes (claude-code 3.20.94, claude-deepseek 3.1.111, codex 3.6.52,
codex-deepseek 3.1.110, deepseek-harness 1.0.67, grok 3.2.52).

Component release 3.169.0 records provider-runtime 1.3.45, advancing
`google-antigravity-cli` to `1.5.20` (`1.5.20-6722198040346624`, linux-x64
tarball verified against Google's `manifests/linux_amd64.json`). Antigravity
0.2.49 pins it with recomputed vendor integrity; the other six Providers pinning
provider-runtime advance one patch version with unchanged runtime bytes
(claude-code 3.20.93, claude-deepseek 3.1.110, codex 3.6.51, codex-deepseek
3.1.109, deepseek-harness 1.0.66, grok 3.2.51).

Component release 3.168.0 records provider-runtime 1.3.44, extending
Antigravity direct split-execution hardening in `cowboy-antigravity-acp`
1.0.37: add `download_url(*)` to `settings.json` and inject `read_url(*)` into
the direct-mode `settings.json` installed by `checkPolicy` as Layer 2 SSRF
defense (with idempotent 0600 atomic installation), isolate `agy`'s process
`cwd` in a dedicated empty `0700` `workspace` directory separate from the
facade socket directory, substitute that private empty directory for `agy`'s
session `cwd` in direct mode whenever the target path collides with a
non-empty, symlinked, or runtime-home directory on the runtime host (while
preserving the real target workspace path in `<cowboy_environment>`), and
harden `runProxy` spawn-error handling and `try/finally` temp-directory
cleanup. Antigravity 0.2.48 pins it; the other six Providers pinning
provider-runtime advance one patch version with unchanged runtime bytes
(claude-code 3.20.92, claude-deepseek 3.1.109, codex 3.6.50, codex-deepseek
3.1.108, deepseek-harness 1.0.65, grok 3.2.50).

Component release 3.167.0 records provider-runtime 1.3.43, hardening
Antigravity direct split-execution safety in `cowboy-antigravity-launch` 1.1.4
and `cowboy-antigravity-acp` 1.0.36: refuse unbound direct `acp` launches
without `COWBOY_EXECUTION_DESCRIPTOR` (never overwriting shared
`$HOME/.gemini/config/hooks.json` or falling through to bare `agy`), use a
private per-invocation `0700` temp directory for `--cowboy-usage` logs instead
of shared `/tmp/agy-usage.log`, fail-close `read_url_content` and
`view_content_chunk` when kernel `IPAddressDeny=` confinement is absent
(keeping `search_web` available), require positive non-truncated `agy` log
observation for `localRejection` (`not_dispatched`), skip live PIDs and
symlinks during old log sweeps, and add `error_fetch` to
`plugins/antigravity/host.json`. Antigravity 0.2.47 pins it; the other six
Providers pinning provider-runtime advance one patch version with unchanged
runtime bytes (claude-code 3.20.91, claude-deepseek 3.1.108, codex 3.6.49,
codex-deepseek 3.1.107, deepseek-harness 1.0.64, grok 3.2.49).

Component release 3.166.0 records provider-runtime 1.3.42, whose
`cowboy-antigravity-acp` 1.0.35 allows `WriteFile` and `EditFile` on explicit
absolute paths outside the session workspace root (such as external task
worktrees) while keeping relative write paths confined inside the workspace
root alongside `ReadFile` CAS verification and dangling-symlink refusal.
Antigravity 0.2.46 pins it; the other six Providers pinning provider-runtime
advance one patch version with unchanged runtime bytes (claude-code 3.20.90,
claude-deepseek 3.1.107, codex 3.6.48, codex-deepseek 3.1.106,
deepseek-harness 1.0.63, grok 3.2.48).

Component release 3.165.0 records provider-runtime 1.3.41, which pins `agy`
(`google-antigravity-cli`) 1.5.19 from its versioned release directory
`1.5.19-4821414830800896` (linux-x86_64 archive SHA-256 `971a4aa7…`, SHA-512
equal to Google's `manifests/linux_amd64.json`; executable SHA-512
`10f05a1b…6495e37`). `cowboy-antigravity-launch` 1.1.3 and
`cowboy-antigravity-acp` 1.0.34 are unchanged. Antigravity 0.2.45 pins it; the
other six Providers pinning provider-runtime advance one patch version with
unchanged runtime bytes (claude-code 3.20.89, claude-deepseek 3.1.106, codex
3.6.47, codex-deepseek 3.1.105, deepseek-harness 1.0.62, grok 3.2.47).

Component release 3.164.0 retires `account_sandbox_v1` from `antigravity` 0.2.44
(retaining `ipv4_only_v1` via the Machine's direct IPv4-only `systemd-run --user`
unit wrapper and persistent per-account home) and updates `cowboy-antigravity-launch`
1.1.3 and `cowboy-antigravity-acp` 1.0.34 for direct split execution, stdin
file-helper apply, simplified evidence/plan-gate, and direct `--cowboy-usage`
collection; it also advances `cowboy.provider-sdk` 3.7.1, `cowboy.plugin-sdk`
1.20.1, `cowboy.provider-ui` 3.8.1, `cowboy.provider-authoring` 1.0.20,
`cowboy.provider-runtime` 1.3.40, and every Plugin one patch version.

Component release 3.163.0 records provider-runtime 1.3.39, whose
`cowboy-antigravity-acp` 1.0.33 removes the artificial proxy-hosted subagent
concurrency (`2`) and per-turn (`8`) caps (retaining active-turn settled
reports until turn end so large bursts remain retrievable), and adds signed
`--cowboy-managed-continue=v1` support so a resumed managed child proxy reopens
only the exact `managed_session_id` bound in its trusted execution descriptor
while refusing `session/new` and foreign sessions. Antigravity 0.2.43 pins it;
the other six Providers pinning provider-runtime advance one patch version.

Component release 3.162.0 advances `claude-deepseek` to `3.1.103` and
`codex-deepseek` to `3.1.102`: sets `deepseek_cache_protection` default
preference to `false` (opt-in paid keepalive, strictly independent from
idle context renewal) and updates cache-protection option copy accordingly.
All pinned components and other Providers are unchanged from 3.161.0.

Component release 3.161.0 records provider-runtime 1.3.38, whose
`cowboy-antigravity-acp` 1.0.32 advertises form-only ACP elicitation
(`clientCapabilities.elicitation = { form: {} }`) in ordinary sessions when
the worker declares form elicitation and relays `elicitation/create`
(`mode: "form"` only) under a proxy worker ID so `agy` 1.5.14 presents
`ask_question` as a live in-turn form instead of falling back to chat mode
(which left a pending question after `EndTurn` and rejected follow-up prompts
carrying images). Non-form modes (including `url`), managed calls, inactive
turns, and malformed payloads cancel cleanly (`{ action: "cancel" }`).
Antigravity 0.2.42 pins it; the other six Providers pinning provider-runtime
advance one patch version.

Component release 3.160.0 records `app-shell` 1.1.46: unifies all Mobile
floating control islands (`FloatingActionIsland`, `SheetContextSummary`) onto
a calm Matrix frosted-matte surface (`floatingIslandSurfaceSx`, removing the
radial glare orb and stacked pseudo-element blur), extends `readerBottomEdge`
to accept sheet surface colors, and restores a centered drag grabber pill on
non-fullscreen `DetentSheet` surfaces. It is a Web-only component; no Plugin
pins it, so every Plugin and the closure are unchanged.

Component release 3.159.0 records `state-sync-idb` 1.8.6: adds atomic
`retireOutboxIf` conditional outbox deletion for Trash purge recovery so a
stale cleanup can never discard newer cross-tab pending mutations. It is a
Web-only component; no Plugin pins it, so every Plugin and the closure are
unchanged.

Component release 3.157.0 records app-shell 1.1.45: the Desktop and Mobile
background-task changes (`detent-sheet.tsx` in the R1–R3 review fixes)
changed its source after 3.156.0. It is a Web-only component; no Plugin pins
it, so every Plugin and the closure are unchanged.

Component release 3.156.0 records provider-runtime 1.3.36, whose
`cowboy-antigravity-acp` 1.0.30 adds owner-authored `~/.claude.json` stdio user
MCP servers for Antigravity ([design](antigravity-user-mcp-r2-design.md)):
`execution-connection.mjs` adds a dedicated `MAX_ACK = 8` acknowledgement lane,
top-level-only `cowboyAck` frame extraction, and immediate ack slot release on
local timeout (`retired` absorbs late replies), while `extensions.mjs`,
`facade-tools.mjs`, and `facade.mjs` advertise `ackProtocol: 1`, acknowledge
both results and refused errors within 12 s, and forward correlated
`UncertainEffect("tools/call", callId)` reports when ack delivery fails.
Antigravity 0.2.40 pins it; the other six Providers pinning provider-runtime
advance one patch version.

Component release 3.155.0 records provider-runtime 1.3.35, whose
`cowboy-antigravity-acp` 1.0.29 adds Antigravity post-edit diagnostics
([design](antigravity-post-edit-r4-design.md)): descriptor-gated `/diagnostics`
WebSocket pulls (`diagnostics-client.mjs`), BOM-excluded LF-SHA256 hashing and
16 KiB bounded untrusted-data note formatting with tokenized dedupe
(`post-edit-notes.mjs`), synchronous `beforeSend` pre-effect authorization in
`execution-connection.mjs`, serialized per-file edits, unified single-owner
`serveMcp` reply fencing, `PlanGate` eviction/collision suppression, and
canary-only `--canary-trace-file` stdout delivery proof. Antigravity 0.2.39
pins it; the other six Providers pinning provider-runtime advance one patch
version.

Component release 3.151.0 records provider-runtime 1.3.34, whose
`cowboy-antigravity-acp` 1.0.28 enforces plan mode directly at facade dispatch
([design](antigravity-parity-round-2.md#r3-plan-mode-enforced-at-dispatch)):
only confirmed `default`, `accept-edits`, and `auto` allow unrestricted
dispatch; in `plan`, `switching`, unknown, or unrecognized modes, `WriteFile`,
`EditFile`, and `Subagent` are refused at both permission and dispatch, reads
and `UpdatePlan`/`StopCommand`/`StopSubagent` run without prompting, and
`RunCommand` and extension tools request single-use owner approval directly
from `Facade.answerOnce` with the full untruncated payload bound 1-to-1 to
that invocation under incarnation-scoped worker permission IDs. Antigravity
0.2.38 pins it; the other six Providers pinning provider-runtime advance
one patch version.

Component release 3.149.0 records provider-runtime 1.3.32, whose
`cowboy-antigravity-acp` 1.0.27 delivers both:

- the Antigravity R1 wrap-up steering proxy half
  ([design](antigravity-steering-r1-design.md)): dual `initialize._meta`
  sanitization and `matrix.dev/wrapUpSteering` advertisement for unmanaged
  sessions, synchronous `cowboy/wrapUpHint` handling and `attemptNonce`
  stripping across `reservedTurns` and active turns, relay-scoped
  `ambiguousRelays` protection cleared only on verified socket close,
  non-mutating once-per-turn `WRAP_UP_NOTE` attachment after UI presentation,
  full 60 s root Stop confirmation with `UNCERTAIN_REPORT`, and unified
  `COWBOY_WS` `/compact` detection; and
- local pre-dispatch prompt rejection handling so `agy` refusing a prompt
  before dispatching it (so far `agy` 1.5.14 refusing images as the answer to a
  pending `ask_question`, when the turn's log window holds its barrier and no
  dispatch or backend record) ends as `antigravity_prompt_rejected:<code>`
  with the reason shown to the owner and leaves the account unchanged
  ([evidence contract](../components/provider-runtime/packages/antigravity-acp/README.md#backend-evidence)).

Antigravity 0.2.36 is published as the independent Plugin release carrying the
combined `cowboy-antigravity-acp` 1.0.27 runtime (since `0.2.35` was already
published from pre-merge `be2df6a3a`) and adds the matching error rule. The
other six Providers pinning provider-runtime advance one patch version.

Component release 3.148.0 records provider-runtime 1.3.31, whose
`cowboy-antigravity-acp` 1.0.26 carries the uncertain-effect L1c proxy half
([design](uncertain-effect-recovery.md)): before the proxy exits on a graceful
shutdown it quiesces the facade, waits within one 10 s deadline for admitted
turn work and the shared `execution-connection.mjs` pending requests to drain,
and sends only `cowboy/uncertainEffect` and a final `cowboy/drained` while
draining. The worker half and the L2a ledger hardening ship with the next
worker pin. Antigravity 0.2.33 pins it. The other six Providers pinning
provider-runtime advance one patch version.

Component release 3.147.0 records provider-runtime 1.3.30, whose
`cowboy-antigravity-acp` 1.0.25 drops a `usage_update` agy sends during a
`/compact` turn (it measures the history being summarized), so the Controller
shows the context as unknown until the next turn's reading. Antigravity 0.2.32
pins it. The other six Providers pinning provider-runtime advance one patch
version.

Component release 3.146.0 records provider-runtime 1.3.29, whose
`cowboy-antigravity-acp` 1.0.24 carries the uncertain-effect L1 facade
([design](uncertain-effect-recovery.md)): a process the executor reports as
`unknown process id` after its start was answered has ended, so a forgotten
write helper is settled by the requested bytes on the target (otherwise it
stays `outcome unknown` and the file must be read again), a forgotten command
reports an unknown exit code and a forgotten search asks to run it again
instead of fencing the turn; a stopped helper is observed for up to 60 s
before its outcome counts as unknown, and an ended turn
confirms its commands' stops for up to 60 s through one shared stop (L1b). `HomeReads` takes an injectable clock
(the wall clock by default), and the subagent request deadline, home-read
budget and publish-helper turn-end tests no longer depend on wall-clock
timing. Antigravity 0.2.31 pins it; the other six Providers pinning
provider-runtime advance one patch version.

Component release 3.145.0 records provider-runtime 1.3.28, whose test-only
`antigravity-acp/test-endpoint.mjs` drops lost-reply requests before running
their handler so `facade.test.mjs` does not race against `matrix-execution-host`
startup. No shipped `cowboy-antigravity-acp` artifact or digest changes; the
seven Providers pinning provider-runtime advance one patch version.

Component release 3.143.0 records provider-runtime 1.3.27, whose
`cowboy-antigravity-acp` 1.0.23 labels a subagent only with the model agy
confirmed for it (the new session's configuration, then the full configuration
the last replayed parent setting answered with; agy's own configuration updates for
a session the proxy opened are withheld unless the child started with nothing
replayed onto it), names the skills Matrix cannot run in every session's routing
(a managed call's included) and offers the `Subagent` substitute only to the
owner's session, and tells a subagent it does the work itself. Antigravity
0.2.29 pins it. The other six Providers pinning provider-runtime advance one
patch version.

Component release 3.142.0 records provider-runtime 1.3.26, whose
`cowboy-antigravity-acp` 1.0.22 lets `SearchFiles` find files by name with only
a glob and a directory path (Claude's Glob), and measures the home discovery
budget as wall time with a home request in flight, so a skill-rich repository
still lists the user's home skills. Antigravity 0.2.27 pins it. The other six
Providers pinning provider-runtime advance one patch version.

Component release 3.141.0 records provider-runtime 1.3.25, whose
`cowboy-antigravity-acp` 1.0.21 counts only time spent waiting on home
requests against the 10 s home discovery budget, so a repository with many
skills no longer leaves the user's home skills unlisted. Antigravity 0.2.26
pins it. The other six Providers pinning provider-runtime advance one patch
version (claude-code 3.20.71, claude-deepseek 3.1.88, codex 3.6.31,
codex-deepseek 3.1.88, deepseek-harness 1.0.46, grok 3.2.29).

Component release 3.140.0 records provider-runtime 1.3.24, whose
`cowboy-antigravity-acp` 1.0.20 closes Claude/Codex parity gaps found in live
acceptance: `RunCommand` runs in the user's login shell (the user's PATH) after
a builtin-only return to the workspace directory, whole AGENTS.md files and
the user's home guidance (`~/AGENTS.md`, `~/.gemini/GEMINI.md`) are projected,
read tools reach any path the user can read while writes stay in the working
directory and must prove absence before creating, the user's home skills are
listed beside the repository's, and `ReadFile` returns images as image blocks.
Home content is never taken from inside the repository, and home reads are
bounded so a stalled home cannot hold startup or end the shared execution
connection (`Connection.request` now takes an optional per-request
`timeoutMs`). Antigravity 0.2.25 pins it. The other six Providers pinning
provider-runtime advance one patch version (claude-code 3.20.70,
claude-deepseek 3.1.87, codex 3.6.30, codex-deepseek 3.1.87, deepseek-harness
1.0.45, grok 3.2.28).

Component release 3.139.0 records provider-runtime 1.3.23, which pins `agy`
1.5.14 again with cowboy-antigravity-acp 1.0.19: a turn's backend evidence now
settles on a barrier request the proxy sends `agy` once the turn has replied
(`_cowboy/evidence_barrier/<nonce>`, which `agy` logs as it reads it), not on
the conversation stream's end, which from `agy` 1.5.10 outlives the turn
([evidence contract](../components/provider-runtime/packages/antigravity-acp/README.md#backend-evidence),
[release record](releases/agent-runtimes-2026-11-22.md)). Antigravity 0.2.24
pins it. The other six Providers pinning provider-runtime advance one patch
version with unchanged runtime bytes (claude-code 3.20.69, claude-deepseek
3.1.86, codex 3.6.29, codex-deepseek 3.1.86, deepseek-harness 1.0.44, grok
3.2.27).

Codex 3.6.28 changes only its Plugin source on component release 3.138.0: the
`cowboy-prompt-suggestions` codex-acp delta and `COWBOY_CODEX_PROMPT_SUGGESTIONS=1`
let the composer offer Codex's predicted next prompt
([Codex runtime notes](../plugins/codex/runtime/README.md)).

Component release 3.138.0 records provider-runtime 1.3.22, which pins `agy`
1.5.9 again: 1.5.14 ends its turns without the stream barrier Antigravity's
backend evidence needs, so its first real turn settled `unknown_refusal`
([release record](releases/agent-runtimes-2026-11-22.md)). Antigravity 0.2.23
pins it. The other six Providers pinning provider-runtime advance one patch
version with unchanged runtime bytes (claude-code 3.20.68, claude-deepseek
3.1.85, codex 3.6.27, codex-deepseek 3.1.85, deepseek-harness 1.0.43, grok
3.2.26).

Component release 3.137.0 records provider-runtime 1.3.21: Claude Code 2.1.330
with Claude Agent ACP 0.109.1, native Codex 0.171.0 with Codex ACP 2.9.0 (whose
declared range now covers it, so the `native-codex-version` delta is gone),
Grok 1.0.92 and agy 1.5.14 (withdrawn in 3.138.0)
([release record](releases/agent-runtimes-2026-11-22.md)). Every Plugin that
pins it advances one patch version: antigravity 0.2.22, claude-code 3.20.67,
claude-deepseek 3.1.84, codex 3.6.26, codex-deepseek 3.1.84, deepseek-harness
1.0.42 and grok 3.2.25. Recommended presets and new-session defaults are
unchanged.

Component release 3.136.0 records provider-runtime 1.3.20, whose
`cowboy-antigravity-acp` 1.0.18 follows the owner-paced rule (2026-11-22):
its routing projection and denial reasons tell Antigravity to pass
`notify:true` and end the turn, because Matrix now starts its next turn with
the notice, and `RunCommand` names how long one continuation may wait.
Antigravity 0.2.21 pins it. The other six Providers pinning provider-runtime
advance one patch version (claude-code 3.20.66, claude-deepseek 3.1.83,
codex 3.6.25, codex-deepseek 3.1.83, deepseek-harness 1.0.41, grok 3.2.24).

Component release 3.135.0 records provider-runtime 1.3.19, whose
`cowboy-antigravity-acp` 1.0.17 cuts the round trips of Antigravity's tool
facade across the Machine link: a command quiet for three one-second reads
waits for the executor's notification naming it instead of polling (reads of
one process run one at a time, so a stop's drain keeps the final output, and a
quiet wait leaves one second for a last read before the deadline), `ReadFile`
reuses the metadata it read, and a projection reads guidance and skills a few
at a time, reading nothing once its guidance budget is spent. Antigravity
0.2.20 pins it. The other six Providers pinning provider-runtime advance one
patch version (claude-code 3.20.65, claude-deepseek 3.1.82, codex 3.6.24,
codex-deepseek 3.1.82, deepseek-harness 1.0.40, grok 3.2.23).

Antigravity 0.2.19 changes only its host data: it declares the `percent`
desktop widget shape, so the Desktop top bar shows its per-group quotas (one
column per group, each at its binding window) without a component release.

Component release 3.134.0 records provider-runtime 1.3.18, whose
`cowboy-antigravity-acp` 1.0.16 hosts subagents in the proxy: the facade's
`Subagent` and `StopSubagent` tools start another native `agy` session inside
the calling session's turn and report it as an ACP subagent, so Antigravity
sessions get the same rows, stops and observed transcripts as Claude and Codex
([Subagents](antigravity-real-accounts-design.md#subagents)). Antigravity 0.2.18
pins it. The other six Providers pinning provider-runtime advance one patch
version (claude-code 3.20.64, claude-deepseek 3.1.81, codex 3.6.23,
codex-deepseek 3.1.81, deepseek-harness 1.0.39, grok 3.2.22).

Component release 3.133.0 records provider-runtime 1.3.17, whose
`cowboy-antigravity-acp` 1.0.15 asks Cloud Code's quota summary with `agy`'s
own client identity (`antigravity/cli/<version>`), which answers the Gemini
weekly and 5-hour groups and Pro's separate Argon quota
([Client identity decides the summary](antigravity-real-accounts-design.md)).
Antigravity 0.2.17 pins it. The other six Providers pinning provider-runtime
advance one patch version (claude-code 3.20.62, claude-deepseek 3.1.80,
codex 3.6.21, codex-deepseek 3.1.80, deepseek-harness 1.0.38, grok 3.2.20).

Component release 3.132.0 records provider-runtime 1.3.16, whose
`cowboy-antigravity-acp` 1.0.14 adds a "Gemini models" group to an
Antigravity account's quota report from Cloud Code's model catalogue
(`fetchAvailableModels`), because the quota summary covers only the Claude
and GPT models ([Gemini quota](antigravity-real-accounts-design.md)).
Antigravity 0.2.16 pins it. The other six Providers pinning provider-runtime
advance one patch version (claude-code 3.20.61, claude-deepseek 3.1.79,
codex 3.6.20, codex-deepseek 3.1.79, deepseek-harness 1.0.37, grok 3.2.19).

Component release 3.131.0 records provider-runtime 1.3.15, whose
`cowboy-antigravity-acp` 1.0.13 answers Matrix's review schema through a
stated contract, an exact check and at most two nonce-bound corrections,
sending only a validated reply ([managed calls](managed-agent-calls.md)).
Antigravity 0.2.15 pins it and declares `--cowboy-output-contract=v1`; the
Controller admits explicit fresh Antigravity reviews and design reviews (with
that schema) and text analyses besides context asks. The other six Providers
pinning provider-runtime advance one patch version (claude-code 3.20.60,
claude-deepseek 3.1.78, codex 3.6.19, codex-deepseek 3.1.78,
deepseek-harness 1.0.36, grok 3.2.18).

Component release 3.129.0 records provider-runtime 1.3.14 with
`cowboy-antigravity-acp` 1.0.12 and `cowboy-antigravity-launch` 1.1.2: the
read-only managed profile for context asks. Antigravity 0.2.14 pins them and
declares `provider.managed-profiles.v1` with one `read_only_v1` profile (no
`image_v1`). Before it starts `agy` the proxy validates its execution
descriptor, the binding's managed record (exact profile and parent session)
and its agreement with the launch flag; it learns managed mode from that
binding and the target keeper's announcement. A managed child gets only the
facade's read tools and `RunCommand`, no Matrix MCP, folder MCP, memory,
repository skills or slash commands, text-only prompts carrying their managed
round (no output schema) and exactly one native session, to which every
request, cancel, permission and update is bound. The `PreToolUse` hook
applies the ordinary policy only for the proxy's exact `ordinary` marker,
and nothing `agy` asks for is allowed before the runtime settles; the
launcher refuses every managed profile (see
[Managed read-only context asks](antigravity-provider-plan.md#managed-read-only-context-asks)).
The other six Providers pinning provider-runtime advance one patch version
(claude-code 3.20.59, claude-deepseek 3.1.77, codex 3.6.18, codex-deepseek
3.1.77, deepseek-harness 1.0.35, grok 3.2.17).

Component release 3.128.0 records provider-runtime 1.3.13, whose
`cowboy-antigravity-acp` 1.0.11 lists a repository's skills
(`.agents/skills`, `.claude/skills`) in an Antigravity session's projection
and offers each as a slash command, as Claude and Codex discover them
natively ([Repository skills](antigravity-real-accounts-design.md#slash-commands-available_commands_update)).
Antigravity 0.2.13 pins it and adds the Claude Opus 5.5 High and Claude
Sonnet 5.5 High cards that `agy` serves on the Google account. The other six
Providers pinning provider-runtime advance one patch version (claude-code
3.20.58, claude-deepseek 3.1.76, codex 3.6.17, codex-deepseek 3.1.76,
deepseek-harness 1.0.34, grok 3.2.15).

Component release 3.122.0 records provider-runtime 1.3.8, whose
`cowboy-antigravity-acp` 1.0.6 makes `agy`'s native `/compact` (the Web's
compact action) visible: the proxy reports it as ACP's typed
`compaction_update` and restates the session's Matrix context (routing,
environment, repository and extension guidance) on the first owner prompt
after a completed compaction. Antigravity 0.2.7 pins it and tightens its mark
view box to `19.67 20 140 140`, matching the optical size of the Claude and
Codex marks. The other six Providers advance one unpublished patch version
(claude-code 3.20.53, claude-deepseek 3.1.71, codex 3.6.11, codex-deepseek
3.1.71, deepseek-harness 1.0.29, grok 3.2.10).

Component release 3.121.0 records Provider SDK 3.7.0 (plugin-sdk 1.20.0,
provider-ui 3.8.0, provider-authoring 1.0.19), which adds the levitating
activity indicator (`mark_levitate`, normalized to `asset_levitate`); a
package using it requires SDK 3.7.0, so older Controllers, Webs and Machines
skip it. Antigravity 0.2.6 uses it (a 2.6 s period), takes the official arch
mark, and gains the session extensions of a Claude or Codex session (Matrix
MCP, MCP bindings, Zion memory; design "Session extensions"): it declares
`provider.mcp-bindings.v1`, and provider-runtime 1.3.7 ships
`cowboy-antigravity-acp` 1.0.5 with `@cowboy/memory-client` 0.2.2 (an
injectable transport) as a component module of its archive. Every Plugin pins the
SDKs and advances one patch version: claude-code 3.20.52, claude-deepseek
3.1.70, codex 3.6.10, codex-deepseek 3.1.70, deepseek-harness 1.0.28, github
0.2.15, grok 3.2.9, machine-browser 1.0.12, matrix 1.0.13, review 1.0.16 and
zed 1.39.10.

Component release 3.120.0 records provider-runtime 1.3.6, whose
`cowboy-antigravity-acp` 1.0.4 shows the facade's tool calls as native ones
(Read, List, Search, Write, Edit, Run and Stop with their ACP kind, title,
target path and an edit's diff) and approves a facade tool's permission
request itself unless the session is in `agy`'s `plan` mode, so Antigravity
sessions do not prompt by default. Antigravity 0.2.5 pins it, takes a
gradient arch mark, a rising-particle activity glyph with its own phrases,
and new Recommended cards: Gemini 4 Neon · High (strongest), Gemini 4
Hydrogen · Extra and Gemini 4 Hydrogen · High (default). Neon gains one index
point from Extra over High (61 vs 60 on the Artificial Analysis Intelligence
Index) while Hydrogen gains three (54 vs 51) at half Neon's price, so Neon is
offered at High and Hydrogen at both.
The other six Providers again advance one unpublished patch version
(claude-code 3.20.51, claude-deepseek 3.1.69, codex 3.6.9, codex-deepseek
3.1.69, deepseek-harness 1.0.27, grok 3.2.8).

Component release 3.119.0 records provider-runtime 1.3.5, whose
`cowboy-antigravity-acp` 1.0.3 opens `agy`'s session in the target's
workspace: the worker names its runtime directory on the runtime Machine, as
for every Provider with an execution binding, and the proxy rewrites exactly
that path (`binding.runtime.cwd`) to the binding's canonical workspace root;
1.0.2 refused it as outside the workspace. Antigravity 0.2.4 pins it; the other
six Providers again advance one unpublished patch version (claude-code
3.20.50, claude-deepseek 3.1.68, codex 3.6.8, codex-deepseek 3.1.68,
deepseek-harness 1.0.26, grok 3.2.7).

Component release 3.118.0 records provider-runtime 1.3.4, whose
`cowboy-antigravity-acp` 1.0.2 accepts the execution descriptor with
systemd's `LoadCredential` mode (root 0440 plus an ACL for the unit's user):
1.0.1 refused any group bit, so the first Studio runtime stopped before
`initialize`. Group write and any access for others are still refused.
Antigravity 0.2.3 pins it. Every other Provider that pins provider-runtime
advances one patch version without behavior changes and stays unpublished
until a later release needs it: claude-code 3.20.49, claude-deepseek 3.1.67,
codex 3.6.7, codex-deepseek 3.1.67, deepseek-harness 1.0.25 and grok 3.2.6.

Component release 3.117.0 changes only Antigravity: 0.2.2 declares split
execution (`provider.execution-jsonrpc.v1`, the shared `jsonrpc_v1` executor
digest), so an Antigravity session runs `agy` on Studio with its workspace tools on
the development Machine, following the owner decision in
[Antigravity real accounts](antigravity-real-accounts-design.md#split-execution-declaration-owner-decision-2026-11-20).
Every other Plugin keeps its 3.116.0 version and closure.

Component release 3.116.0 (unpublished) records provider-runtime 1.3.3, whose
lock moves the Matrix-owned `cowboy-antigravity-acp` to 1.0.1: `agy-proxy`
reads the plan `agy` reports in `_meta.antigravity.tier` of a session result
and carries it as `_meta.cowboy.account_plan` (`{id, name}`, never the tier's
`upgradeUri`) on every `usage_update`, which the Controller shows on the
account card; the Controller accepts it only beside the proxy's
`_meta.cowboy.sanitizer: 1` marker and from a session pinned to Antigravity
0.2.1 or later. A session result is forwarded before any reading behind it,
which already carries the plan; a prompt result still waits for its turn's
evidence, with the turn observed until then. The raw tier is
removed from every `_meta` of every forwarded message without altering any
other field. Antigravity 0.2.1 also adds Recommended cards for Gemini 3.8
Flash Medium and Low; Gemini 3.8 Flash High stays the default. Every other Provider
that pins provider-runtime advances one patch version without behavior
changes: claude-code 3.20.48, claude-deepseek 3.1.66, codex 3.6.6,
codex-deepseek 3.1.66, deepseek-harness 1.0.24 and grok 3.2.5. Native pins are
unchanged.

Component release 3.115.0 records provider-sdk 3.6.0, plugin-sdk 1.19.0,
provider-ui 3.7.0, provider-authoring 1.0.18 and provider-runtime 1.3.2.
Runtime contracts gain an optional `isolation` policy (SDK 3.6.0+):
`account_sandbox_v1` runs every process of a named account (runtime, login,
logout and probe) as that account's own system identity through the host's
`cowboy-account-sandbox` daemon, and requires `provider.native-custody.v1`
and the `ipv4_only_v1` network policy. Older hosts reject the unknown field;
a Machine without a reachable daemon reports the Provider unavailable.
Antigravity 0.2.0 declares it; its launcher 1.1.0 adds the `settings.json`
built-in tool denial list and runs from the daemon's runtime archive. The
shared `execution-connection.mjs` of provider-runtime 1.3.2 also connects to
`unix:` execution endpoints (the socket a sandboxed unit reaches its worker
through); `ws://` endpoints are unchanged, so the Claude and Codex runtimes
that bundle it keep their behavior. Its lock adds the Matrix-owned `node_npm`
package `cowboy-antigravity-acp` 1.0.0 (a `cowboy:` source whose integrity
binds its own files and the shared modules it bundles; no primary registry
package): Antigravity's `agy-proxy` ACP proxy, tool facade and `PreToolUse`
hook, its second `provider_adapter` (`antigravity-proxy`), which the Machine
places below `proxy/` in the account-sandbox runtime archive. The launcher
drops its `settings.json` (the policy now ships with the proxy), and
Antigravity's `error_rules` classify `antigravity_backend_refusal:<class>`
turn errors.
The proxy also ends a turn in which a built-in tool ran with
`antigravity_policy_violation:<tool>` (detection behind the gate), which a
further error rule classifies. Every
other Plugin pins the SDKs and advances one patch version without behavior
changes: claude-code 3.20.47, claude-deepseek 3.1.65, codex 3.6.5,
codex-deepseek 3.1.65, deepseek-harness 1.0.23, github 0.2.14, grok 3.2.4,
machine-browser 1.0.11, matrix 1.0.12, review 1.0.15 and zed 1.39.9.

Component release 3.114.0 records provider-runtime 1.3.1, whose lock moves
native Codex (`openai-codex`) to 0.169.1 for both `codex` and
`codex-deepseek`. Every Provider that pins provider-runtime advances one patch
version: antigravity 0.1.1, claude-code 3.20.46, claude-deepseek 3.1.64,
codex 3.6.4, codex-deepseek 3.1.64, deepseek-harness 1.0.22 and grok 3.2.3.
Only the two Codex Providers change behavior; see
[the release record](releases/codex-0169-2026-11-18.md).

Component release 3.113.0 records provider-sdk 3.5.0, plugin-sdk 1.18.0,
provider-ui 3.6.0, provider-authoring 1.0.17 and provider-runtime 1.3.0, and
adds the `antigravity` Provider 0.1.0 (Linux x86_64 only). Runtime contracts
gain the `provider.native-custody.v1` capability (SDK 3.5.0+): every account is
a named, Machine-local native login and no credential enters the Controller
candidate, vault or replica pipeline. Readers that predate the fence reject the
unknown capability instead of treating the logins as portable. The runtime
lock gains two
recipe kinds: `vendor_archive`, a vendor-hosted native archive the Machine
downloads from the vendor's pinned URL and that publication never copies into
the Catalog, and `owned_archive`, a deterministic archive of a Matrix-owned
launcher and data files. Every Provider that pins provider-runtime advances one
patch version without behavior changes: claude-code 3.20.45, claude-deepseek
3.1.63, codex 3.6.2, codex-deepseek 3.1.63, deepseek-harness 1.0.21, grok
3.2.2, github 0.2.13, machine-browser 1.0.9, matrix 1.0.11, review 1.0.14 and
zed 1.39.8.

Component release 3.112.0 records Zed 1.39.7, whose adapter dependency policy
records the chrono "unmaintained" notice RUSTSEC-2026-0543 (no vulnerability;
the pinned Zed crates require chrono). No component changes.

Component release 3.111.0 records provider-sdk 3.4.0, plugin-sdk 1.17.0,
provider-ui 3.5.0 and provider-authoring 1.0.16. Native identity gains the
`owner_declared_v1` recipe: the owner names the subscription when adding the
account, the Machine reads no login file, and the identity subject is the named
Matrix account ID, which the Controller requires to match the account that
authorized the login. It cannot serve the default account. Runtime contracts
gain an optional `network` policy; `ipv4_only_v1` makes the Machine launch the
worker unit with `RestrictAddressFamilies=AF_INET AF_UNIX AF_NETLINK` and refuse
to launch it outside the systemd user spawn mode. Native login and logout
processes are not yet restricted. Both require Provider SDK 3.4.0, and older
hosts reject the unknown runtime field. Every Plugin pins the SDKs and advances
one patch version without behavior changes: claude-code 3.20.43,
claude-deepseek 3.1.62, codex 3.6.1, codex-deepseek 3.1.62, deepseek-harness
1.0.20, github 0.2.12, grok 3.2.1, machine-browser 1.0.8, matrix 1.0.10, review
1.0.13 and zed 1.39.6.

Component release 3.110.0 records provider-sdk 3.3.0, plugin-sdk 1.16.0,
provider-ui 3.4.0 and provider-authoring 1.0.15. Named subscription support is
derived from the signed manifest: a Provider supports named native accounts
exactly when an authentication method carries a native identity recipe.
Recipes gain an optional `subject_claim` (the subject is a claim of a compact
JWT the CLI wrote into the fresh login home) and the `*` path component (the
sole member of an object). Both require Provider SDK 3.3.0. Codex 3.6.0 adds the
native `chatgpt-subscription` method and Grok 3.2.0 adds `xai-subscription`;
their legacy portable credential fingerprints are unchanged. Every other Plugin
pins the SDKs and advances one patch version: claude-code 3.20.42,
claude-deepseek 3.1.61, codex-deepseek 3.1.61, deepseek-harness 1.0.19, github
0.2.11, machine-browser 1.0.6, matrix 1.0.9, review 1.0.12 and zed 1.39.5,
without behavior changes.

Component release 3.109.0 records provider-runtime 1.2.2: Claude Code 2.1.326
with Claude Agent ACP 0.107.3, Codex ACP 2.7.0 with native Codex 0.166.0, Grok
1.0.77 and dsh 0.2.2-rc.1. Every Plugin that pins provider-runtime advances one
patch version: claude-code 3.20.41, claude-deepseek 3.1.60, codex 3.5.30,
codex-deepseek 3.1.60, grok 3.1.60 and deepseek-harness 1.0.18.

Component release 3.108.0 records plugin-sdk 1.15.0: the `mcp_server`
contract gains an optional MCP Apps declaration (signed inline views and
per-tool visibility, [`widget-apps-mcp.md`](widget-apps-mcp.md) §3), and
Machine preparation refuses a binding that grants an app-only tool to the
agent. Contracts without the declaration are unchanged. Every Plugin pins the
SDK and advances one patch version: claude-code 3.20.37, claude-deepseek
3.1.59, codex 3.5.29, codex-deepseek 3.1.59, deepseek-harness 1.0.17, github
0.2.10, grok 3.1.59, machine-browser 1.0.4, matrix 1.0.8, review 1.0.11 and
zed 1.39.3. No Plugin changes behavior.

Component release 3.107.0 records provider-runtime 1.2.1: Claude Code 2.1.321
(Claude Fable 5.2) with Claude Agent ACP 0.102.0 (Agent SDK 0.3.321). Every
Plugin that pins provider-runtime advances one patch version; only Claude Code
3.20.36 and Claude DeepSeek 3.1.58 change behavior.

Component release 3.106.0 records Claude Code 3.20.35 and Claude DeepSeek
3.1.57, which keep the worker after the adapter's `incomplete_tool_call` turn
failure. No component changes.

Component release 3.105.0 records Codex 3.5.27, which declares
`provider.mcp-bindings.v1` and ships the MCP binding launch and execution CLI
probe runtime. No component changes.

Component release 3.104.0 lets Providers declare `provider.mcp-bindings.v1`:
provider-ui 3.3.1 accepts it in the Provider manifest validator, and
provider-authoring 1.0.14 follows. Claude Code 3.20.34 declares it, so its
sessions can receive an owner-granted signed MCP binding; the other Providers
advance one patch for the changed component. Native pins are unchanged.

Component release 3.102.0 adds the `machine_browser` Plugin kind (Plugin SDK
1.14.0, plugin-contract 1.13.0 with `machine-browser.schema.json`, release
schema 7, component kind `machine_browser_runtime`): a signed Linux browser
runtime whose contract names artifact-relative executables, the browser policy
binding and host requirements, while admission, isolation, streaming and the
viewer stay core (`machine-browser.md`). provider-ui 3.3.0 recognises the kind
and its release schema; provider-authoring 1.0.13 follows its exact peer pin.
First-party `machine-browser` 1.0.0 is declared through `plugin_additions`;
every existing Plugin advances one patch version for the new SDK pin, and the
Zed adapter moves with its Plugin. It follows scoped release 3.101.0, which
already recorded app-shell 1.1.41. Native pins are unchanged.

Component release 3.100.0 records the signed MCP server Plugin kind: plugin-contract
1.12.0 (`mcp_server`), plugin-sdk 1.13.0 (MCP contract, discovery and granted
source names), provider-sdk 3.2.0 (`provider.mcp-bindings.v1`), provider-ui 3.2.0
and provider-runtime 1.2.0 (execution CLI probe and MCP binding preparation);
provider-authoring 1.0.12 follows provider-ui. Every Plugin advances one patch
version for the changed contract and SDK; the Zed adapter moves with its Plugin.
Native pins are unchanged.

Scoped release 3.82.0 replaces the packaged plugin-api, app-shell and state-store
tests' external assertion imports with Node built-ins. It versions those packages,
state-store's dependent packages and the plugin-api consumers without changing
native pins. It removes the temporary root `@std/assert` dependency; package
closure validation remains strict and historical release records stay unchanged.

Scoped release 3.154.0 records app-shell 1.1.44 for retiring SideStore
release channels and switching native update discovery to standard TestFlight
and App Store channels. No Plugin closure or native pin changes.

Scoped release 3.144.0 records app-shell 1.1.43 for the already-committed
`ScrollEdges` change in `ede6ce8c5`, which 3.143.0 did not cover. No Plugin
closure or native pin changes; the worker registry input stays at 3.143.0.

Scoped release 3.130.0 records app-shell 1.1.42 for the already-committed
reader top-edge change in `ab64737d0`, which 3.129.0 did not cover. No Plugin
closure or native pin changes; the worker registry input stays at 3.129.0.

Scoped release 3.101.0 records app-shell 1.1.41 for the already-committed
tool detail control change in `278c013ba`, which 3.100.0 did not cover. No
Plugin closure or native pin changes.

Release 3.98.0 records Zed Plugin 1.39.0 (agent-owned mirror reload) and
app-shell 1.1.40 for the already-committed floating-island changes in
`270f49cd9`, which 3.97.0 did not cover. The worker registry input follows the
new release; native pins are unchanged.

Scoped release 3.85.0 records app-shell 1.1.39 for the already-committed
floating dock, footer edge and test-assertion changes after 3.84.0
(`bd212af9`..`ca711c65`); no Plugin depends on that component, so the worker
registry input is unchanged. Native pins are unchanged.

Scoped release 3.81.0 records app-shell 1.1.36 for the already-committed
reader edge and dock changes (`b1234031`..`c9c226a3`); no Plugin depends on that
component, so the worker registry input stays at 3.79.0. The plugin-api and
state-store tests keep their recorded bytes (`@std/assert`), so neither package
nor its consumers change. Claude Code 3.20.28, Claude DeepSeek 3.1.52, Codex
3.5.22 and Grok 3.1.53 version the Biome reformatting of their sources
(`9bb295d9`) without a component release. Native pins are unchanged.

Scoped release 3.80.0 records app-shell 1.1.35 for the already-committed
sheet change `3f6fd69f` (no grab pills); no Plugin depends on that component,
so the worker registry input stays at 3.79.0. Native pins are unchanged.

Scoped release 3.78.0 records DeepSeek Harness 1.0.10, whose Recommended preset
uses dsh's advertised model option value. Native pins and its component release
3.77.0 are unchanged.

Component release 3.77.0 records provider-runtime 1.1.28 for
claude-deepseek-gateway 0.1.6. dsh cannot send custom headers, so its launcher
places the opaque session identity in the loopback gateway URLs and the gateway
restores it, attributing chat and fetch usage to the session. DeepSeek Harness
also gains a Recommended preset. Native pins are unchanged.

Component release 3.79.0 records matrix 1.0.5, which declares macOS: a data-only
memory backend runs wherever its Machine does.

Component release 3.76.0 records memory-client 0.2.1, which uses the session's
Machine relay and never fails a launch or holds a turn beyond its budget. Claude
Code and Codex advance one patch version. Native pins are unchanged.

Component release 3.75.0 records provider-runtime 1.1.27 for
claude-deepseek-gateway 0.1.5. The 0.1.4 gateway reported fetches under an
operation the Controller's usage table refuses, which stalled that producer's
usage queue; 0.1.5 uses the admitted dimensions. Every Plugin that pins
provider-runtime advances one patch version. Native pins are unchanged.

Component release 3.74.0 records provider-runtime 1.1.26. DeepSeek Harness now
selects DeepSeek's Fetch API for `web_fetch`, because dsh's local backend refuses
fake-IP DNS answers, and reaches it through claude-deepseek-gateway 0.1.4, which
keeps the key and reports each successful fetch. Every Plugin that pins
provider-runtime advances one patch version; only deepseek-harness and
claude-deepseek change behavior. Native pins are unchanged.

Scoped release 3.73.0 records app-shell 1.1.34 for the already-committed
loading-spinner changes `b2053d73` and `f7bd4bbd`; no Plugin depends on that
component. It also records Claude Code 3.20.22, whose usage collector badges
the former Max 20x plan as Ultra from the credential's rate-limit tier. Native
pins and its component release 3.72.0 are unchanged.

Component release 3.72.0 retires the Gemini Agent Provider, sunset on
2026-10-20. Its explicit `plugin_removals: ["gemini"]` migration drops
`gemini` from the active Plugin set and closure; every earlier release that
records it stays unchanged. Removing the Gemini CLI pin and package from the
shared runtime records provider-runtime 1.1.25, and replacing the Gemini
fixtures in the SDK's own tests records provider-sdk 3.1.17 with its exact
Cargo consumer plugin-sdk 1.12.4. provider-ui 3.1.23 accepts that SDK version
for package validation, and provider-authoring 1.0.11 follows its exact peer
pin. Every remaining Plugin pins plugin-sdk, so
all ten advance one patch version without changing their upstream executable
pins; the Zed adapter package follows its Plugin identity. Because a package
requires a Machine whose Plugin and Provider SDK are at least its pins, a
Machine needs a host built from this release before it accepts these Plugin
versions. Historical sessions, usage and Catalog entries naming `gemini`
resolve through generic package-less behavior.

Candidate release 3.60.0 records provider-sdk 3.1.15 for optional signed native
identity recipes, provider-ui 3.1.21 for exact authentication Machine discovery,
and their transitive package consumers plugin-sdk 1.12.2 and provider-authoring
1.0.9. All ten consuming Plugins advance independently by one patch version;
their upstream executable pins remain unchanged. The Zed adapter package follows
its Plugin identity. Historical records are unchanged. This source registration
does not publish artifacts, activate Machines or open named-account admission.

Scoped release 3.54.0 records app-shell 1.1.28 for UI sources already present on
main but missing from the 3.53.0 digest. It changes no UI behavior. Review 1.0.1
shortens its optional review guidance; Codex 3.4.8 and Claude Code 3.19.37 update
the tests of that delivered guidance while retaining their runtime pins and
production adapter code. All historical releases and unrelated Plugin versions
remain unchanged. Source validation does not establish publication or activation.

Component release 3.49.0 records provider-runtime 1.1.14: Claude Code 2.1.296,
Claude Agent ACP 0.89.1, Codex CLI 0.160.1, Codex ACP 2.2.2, Gemini CLI 0.63.0
and Grok 1.0.50. Node and both DeepSeek gateways keep their exact pins. All six
Agent Plugins pin that shared runtime component and advance one patch version
each. Codex ACP 2.2 declares native Codex `^0.160.1`, so Codex 0.161 and 0.162
are not adopted. Claude Code 3.19.20 also follows what native 2.1.296 changed
for the target tools it answers.
Zed and GitHub are unaffected.

Component release 3.46.0 changes no component. It records Claude Code 3.19.18,
Codex 3.4.2, Claude DeepSeek 3.1.33 and Grok 3.1.34, whose signed collectors
now call the bundled Bun runtime directly instead of a host-provided
compatibility global. A Machine host from this release on no longer preloads
that global, so these are the oldest collector releases it can run; converge a
Machine's Plugins before replacing its host.

Component release 3.45.0 moves the last build scripts and tests inside
component and Plugin sources to Bun. It records plugin-api 1.1.2,
app-shell 1.1.22, state-store 2.1.1, provider-ui 3.1.18 and provider-runtime
1.1.13 for those sources, and state-sync 1.5.1, state-sync-idb 1.8.1 and
provider-authoring 1.0.6 for their exact peer pins. The six Agent Plugins pin
the new plugin-api, provider-ui and provider-runtime and advance one patch
version each; Zed advances to 1.20.6 for its own runtime build script and keeps
its component pins. GitHub is unaffected. No component export, Plugin payload
contract or collector changed: these are build-time and test-time sources, and
the release exists because every source file is part of a recorded digest.

Scoped release 3.38.0 records app-shell 1.1.19 for the already-committed native
installed-bundle version comparison (`eebf0a5c`). No component or Plugin depends
on app-shell, so all other versions, Plugin pins and historical release records
remain unchanged. This registry repair allows the complete gate to validate
fresh main; it is not a Web, native-device or Plugin activation receipt.
The derived worker-registry input retains 3.37.0 for this app-shell-only tail;
the subsequent real Claude release 3.39.0 advances it normally.
Both the root gate and immutable worker build verify that derivation. After a
registry edit, regenerate it from the repository root in the pinned shell with
`nix develop -c bun tools/worker-registry-input.ts --write`.
SDK, Plugin and consumed component changes remain release-causing worker inputs;
the derived file is not an administrator-selected generation pin.

The component registry records the minimum Plugin version tested when a shared
component release is cut. A Plugin may subsequently increase its own version
without creating another component release or changing any sibling Plugin. When
a component release changes, schema 3 versions the affected dependency closure.
An unaffected Plugin keeps its exact source, version and historical
component-release pin; the active matrix is not a new identity for that Plugin.

Claude Code 3.19.38 independently fixes target Git context when the runtime
directory is not a repository. The target snapshot is supplied once through
native `prompt.context`; any runtime Git section is removed from
`session_context`. Native CLI 2.1.296, ACP 0.89.1 and all shared component pins
remain unchanged. This is a runtime change requiring packaged acceptance,
unlike the preceding 3.19.37 source-test update.

Claude Code 3.20.2 independently lengthens an idle stdio MCP server's
notification wait from 25 s to 300 s; a write still re-reads after 25 s
without a notification. Native pins and component release 3.60.0 are
unchanged. It is a runtime change requiring packaged acceptance.

Claude Code 3.20.3 runs every launcher Node process (ACP adapter, private
CLI, MCP relays, hook proxy, task waiter) with `--optimize-for-size`, which
about halves their resident V8 heap. Native pins and component release
3.60.0 are unchanged. It is a runtime change requiring packaged acceptance.

Claude Code 3.20.4 relays each target stdio MCP server through
`bin/cowboy-mcp-relay` (`plugins/claude-code/relay/`), a static Linux
executable speaking the Node relay's bridge protocol, instead of one Node
process per server. A target without it (macOS) keeps `mcp-proxy.mjs`. Native
pins and component release 3.60.0 are unchanged. It is a runtime change
requiring packaged acceptance.

Claude Code 3.20.5 also runs the waiter behind a native background task that
stands for a target command (`cowboy-mcp-relay task-wait <job>`) natively,
keeping `task-wait.mjs` where the binary is absent. Unlike the Node waiter, it
counts a refused bridge reply as a failure instead of asking again at once.
Native pins and component release 3.60.0 are unchanged. It is a runtime change
requiring packaged acceptance.

Claude Code 3.20.7 preloads the host's jemalloc into the ACP adapter and the
private CLI, the two Node processes every session keeps resident, where the
host ships it (`libjemalloc.so.2` under `/usr/lib/<arch>-linux-gnu`, as on
Ubuntu) and neither `LD_PRELOAD` nor `MALLOC_CONF` is already set. One arena
and a one-second dirty decay return freed native memory instead of keeping
glibc's fragmented peak: with the real adapter modules under a transcript-like
stream on Studio, 45 MiB became 34 MiB of anonymous memory for 6% more CPU. The
launcher removes the preload before it starts anything, so native Claude,
hooks and MCP servers keep their usual environment; hosts without the library
run as before. Native pins and component release 3.61.0 are unchanged. It is a
runtime change requiring packaged acceptance.

Claude Code 3.20.8 starts native Claude with `BUN_GC_TIMER_INTERVAL=100` unless
the environment already sets it. Bun then checks whether to collect every
100 ms: against a scripted API on Studio, 40 turns peaked at 147 instead of
182 MiB of anonymous memory and settled at 109 instead of 122 MiB, with no
measurable CPU cost while busy or idle. Native pins and component release
3.61.0 are unchanged. It is a runtime change requiring packaged acceptance.
Version 3.20.8 was never published: the change first shipped in 3.20.9 with
claude-agent-acp 0.98.0 (see the 2026-10-28 runtime release record).

Claude Code 3.20.10 clamps a Bash `timeout` above the maximum (10 minutes in
the foreground, 2 hours in the background) as native does, instead of refusing
the call with `Invalid tool limit`. Native pins and its component release
3.62.0 are unchanged. It is a runtime change requiring packaged acceptance.
Scoped release 3.63.0 records app-shell 1.1.33 for the already-committed
`9daa4cdb`; no Plugin depends on that component.

`matrix-plugin-pack build` reads the Plugin manifest's `component_release`; it
does not read Matrix's component registry or assume a Matrix checkout as its
working directory. `just plugin-isolation-check <id>` copies the Plugin source
into an unrelated temporary directory and builds there. `provider-check`
exercises every first-party Plugin. This is the acceptance proof for moving
a Plugin to its own repository and release pipeline.

External publishers can use `nix build .#matrix-plugin-pack` to obtain a
closure-pinned SDK CLI, including its signature tool. The `version` command
reports the exact SDK version; no Matrix working directory is needed to build an
external package. Cardea's repository owns its own release recipes using this
tool, rather than copying the SDK or relying on an ambient compiler.

Candidate component release 3.217.0 records provider-runtime 1.3.84 and
Antigravity ACP 1.0.73 for the Background dock admission fix. Foreground
command observation still fences recycling, but only confirmed asynchronous
command membership reaches the task projection. The seven Plugins consuming
provider-runtime follow its exact source closure. Other native executable pins
and historical records are unchanged. This is source registration only; it is
not a publication, worker-pool acceptance, or activation receipt.

## Dependency-closure release rule

Release 3.152.0 records state-sync-idb 1.8.4: a value record gains a strict
`update(merge)` that reads and writes in one readwrite transaction, and an
opt-in `strictReads`, so the Web's shared pending-edit attachment record is
merged into across tabs instead of rewritten from a stale or failed read. No
component or Plugin depends on this package, so every Plugin keeps its pin.
Like the app shell, it is Web-only: `tools/worker-registry-input.ts` leaves a
release that changes only it out of the worker input while nothing in the
registry consumes it, so the worker generation does not change.

Release 3.60.2 records state-sync-idb 1.8.2 for the already-committed source
whose digest differed from the 1.8.1 record. No Plugin depends on that package;
this metadata correction changes no Plugin pins or runtime behavior.

The registry is one ordered history stored in two files. `components/registry.json`
keeps the active release and every release an in-tree `plugin.json` or the
worker pin (`components/worker-registry-input.json`) still references; every
other release moves unchanged, in the same schema, to
`components/registry-archive.json`. `src/plugin.rs`,
`tools/check-plugin-components.ts`, `tools/worker-registry-input.ts` and the
closure tests read both through `tools/component-registry.ts` (Rust:
`merged_component_registry`), which sorts by release version and refuses a
duplicate or a schema mismatch, so ordered validation, identity history and
installed Plugins pinned to an archived release behave as before. The merged
two-space encoding is byte-identical to the unsplit file, so the worker
registry digest and the worker generation do not change when a release is
archived; the archive is excluded from the per-file worker hash. Archive a
release only after no in-tree Plugin or worker pin references it.

`components/registry.json` remains append-only. Schema-2 entries (through 2.9.0)
still enforce strictly increasing versions for every Plugin between adjacent
releases. Schema 3 appends a separate, unchanged 3.0.0 migration baseline before
the first dependency-scoped change in 3.1.0. It never reinterprets old entries.

After that baseline, adding component identities requires an explicit nonempty
`component_additions` list on the new schema-3 release. It must equal exactly the
new IDs: undeclared additions, removals, duplicate/reused identities, missing
nodes and cycles fail. New dependency edges still version every affected
existing component and Plugin. Release 3.4.0 uses this additive migration for
`cowboy.provider-authoring` only; historical records and all seven Plugin pins
remain unchanged. This build-metadata migration is not runtime authority.

Each new release records all internal component-package edges and each Plugin's
exact source digest, component pins and component-release label. Plugin source
digests use the Git source list (including new non-ignored source before
commit), excluding local Cargo/Node build caches. Isolated builds use that same
list and compare package/host bytes with the in-tree SDK build, so an ignored
input cannot silently affect a published package. npm dependency, peer, optional
and development pins are checked separately; Cargo edges come from offline,
locked `cargo metadata`. Every declared internal edge is currently
conservatively release-causing, including contract/build inputs. Fine-grained
contract compatibility exemptions are not implemented. The matrix itself is
tested compatibility metadata, not an implicit dependency on every component.

A changed component requires a higher version, as do its transitive package
consumers. Missing nodes, cycles, ranges, stale pins, incomplete package source
coverage and symlinked release sources fail the gate. A Plugin may retain an old
component-release label only if its whole declared transitive closure has
identical component versions, digests, source ownership and package identities
in that release and the active matrix. A changed Plugin source snapshot or
binding requires a higher Plugin version. Adding/removing component or Plugin
identities still requires an explicit migration, not an inferred exemption.

Scoped release 3.36.0 records app-shell 1.1.18 for the already-committed update
countdown and uniform thin download indicator (`c601ecdb`, `6303fa48`). Those
changes had not updated the component source record. No Plugin depends on this
component, so all Plugin pins and minimum tested versions remain unchanged.
Claude 3.3.0 is an independent Plugin release against its unchanged 3.35.0 pin.

Scoped release 3.33.0 records provider-runtime 1.1.9: Claude Code 2.1.286,
Codex CLI 0.159.3, Codex ACP 2.1.0 and Grok 1.0.46. All six Agent Plugins
advance independently because they pin that shared runtime component; Gemini
CLI, Claude ACP, Node and both DeepSeek gateways retain their exact pins.
Codex recommends Sol 6.1 Medium/Max and defaults new sessions to Medium;
Claude's Sonnet card describes 5.5. Existing sessions retain their selections.
This matrix also records app-shell 1.1.17 for the already-committed keyboard
footer fix in `532119dd`, whose component version/digest had not been recorded.
No additional app-shell behavior changes in this release.

Scoped release 3.31.0 records provider-runtime 1.1.8 and Node 24.21.0 LTS.
The six Agent Plugins take independent patch versions for Claude Code 2.1.285,
Claude Agent ACP 0.84.0, Codex 0.159.2, Codex ACP 2.0.1, Gemini CLI 0.62.0,
and Grok 1.0.44. The exact DeepSeek gateway revisions and authentication
contracts remain unchanged. The Codex source patch retains bounded strict
UTF-8 framing, configured executable arguments and pending-request cleanup
while accepting the upstream valid unterminated final frame. GitHub keeps its
source, version and 3.30.0 component-release pin. Zed advances independently to
1.20.2 for the Rust lint-compatible fixed-size chunk iterator, retaining its
3.30.0 component pin and private upstream revision. Publication and Machine
upgrade acceptance are recorded separately from this source matrix.

Scoped release 3.29.0 records provider-runtime 1.1.7. Both DeepSeek gateways
advance to Columbus `27352e34`: `codex-deepseek` 0.3.0 serves `deepseek-flash`
(DeepSeek-V4.1-Flash, with image input), its retained `deepseek-v4-flash` alias
and `deepseek-v4-pro` through DeepSeek's native Responses API and deletes the
temporary Pro Chat adapter; `claude-deepseek` 0.1.1 only changes content-free
telemetry. Both DeepSeek Plugins move their presets, defaults and runtime model
names to DeepSeek's recommended `deepseek-flash`. Every other pin is unchanged,
but the shared lock is part of every Agent Plugin's closure, so all six take the
new closure and independent patch versions; Zed again retains its unchanged
source, version, and historical component-release pin.

Scoped release 3.28.0 records provider-runtime 1.1.6. Codex advances from 0.154.0
to 0.156.1 and Codex ACP from 1.11.0 to 1.13.1, including the adapter's exact ACP
SDK 1.5.0 lock; Grok advances from 1.0.30 to 1.0.41. The Codex CLI release adds
GPT-6 Sol and Luna to its model catalog, and every pinned preset model
(`gpt-5.6-sol`, `gpt-5.6-luna`, `gpt-6-astra`) still resolves, so the presets
stay as published. The one Codex runtime lock entry per component id is shared, so
`codex-deepseek` takes the same pins as `codex`; all six Agent Plugins take the
new closure and independent patch versions, and Zed again retains its unchanged
source, version, and historical component-release pin.

Scoped release 3.27.0 records provider-runtime 1.1.5. Claude Code advances from
2.1.278 to 2.1.280 and Claude Agent ACP from 0.79.0 to 0.81.0, including the
adapter's exact Agent SDK 0.3.280 lock. The CLI release adds Claude Opus 5.5
(`claude-opus-5-5`), so the Agent model list gains it without a Matrix contract
change. Both Anthropic Providers share the one runtime lock entry per component
id, so `claude-deepseek` moves with `claude-code`; all six Agent Plugins take the
new closure and independent patch versions, and Zed again retains its unchanged
source, version, and historical component-release pin.

Scoped release 3.26.0 records provider-runtime 1.1.4. Claude Code advances from
2.1.272 to 2.1.278 and Claude Agent ACP from 0.77.0 to 0.79.0, including the
adapter's exact Agent SDK 0.3.274 lock. All six Agent Plugins move to the new
runtime component closure and receive independent patch versions; Zed retains
its unchanged source, version, and historical component-release pin.

The first scoped release changes only `state-store` (2.0.0), `state-sync`
(1.3.0) and `state-sync-idb` (1.3.0). All seven Plugin sources and their exact
2.9.0 pins are unchanged. Their signed packages, private runtimes, Catalog
formats and Machine installations are untouched. The Controller understands both
registry schemas and projects each Plugin's own release label; the registry is
embedded build metadata, so an old Controller/rollback binary still reads its
own matrix and the same signed Catalog. No new Catalog envelope or reader bridge
is needed.

Scoped release 3.3.0 adds state-sync-idb 1.5.0's explicit database owner, bounded
open results, transaction-terminal leases and exact state-store 2.1.0 peer.
The seven Plugin releases and their 2.9.0 pins remain unchanged.

Scoped release 3.5.0 adds state-sync 1.5.0's exact load-result handoff and
state-sync-idb 1.6.0's atomic outbox deltas. Database schema/record bytes and
all seven Plugin sources/pins remain unchanged; old blind writers still require
an upgrade. This core-only slice needs a Web release, not a Catalog transaction.

Scoped release 3.6.0 adds state-sync-idb 1.7.0's exact schema floor, optional
transaction-lifetime handles and strict bounded inspection. The core
[product dataset integration](product-sync-datasets.md) binds immutable
Service/user identity to Web persistence and authenticated socket negotiation;
its Controller/Web migration and recovery acceptance are independent of the
unchanged seven Plugin sources, pins and signed Catalog.

Scoped release 3.2.0 adds state-store 2.1.0's owned resource scope, state-sync
1.4.0's lifetime/barrier fixes, and the state-sync-idb 1.4.0 transitive peer
update. The same seven Plugin releases and exact 2.9.0 pins remain unchanged;
the [local lifecycle slice](owned-component-scopes.md) requires only a Web
activation, not a Catalog write or Machine installation.

Scoped release 3.10.0 records app-shell 1.1.2's Android system-haptic bridge
after integrating the native-shell change. No component or Plugin depends on
app-shell, so the release changes only that component; existing Plugin source,
versions and component-release pins remain unchanged. The matrix snapshots the
current independently versioned Plugins without rewriting historical entries.
This metadata repair does not publish a Catalog or activate a native shell.

Scoped release 3.12.0 records app-shell 1.1.3's already-integrated connection
banner change. App-shell has no component or Plugin consumers in the closure,
so only its package version/digest changes. The current Plugin sources are
snapshotted, including the independently versioned Zed 1.18.0 candidate; their
historical component pins and existing signed releases remain unchanged.

Scoped release 3.25.0 records app-shell 1.1.16: the update bar shows its press
as a control. A full-width tinted bar at the top of a screen already means
"notice", so the imperative sentence inside it did not read as a button; the
verb now leaves the sentence and is drawn as an outlined `UpdateActionPill`
naming what the next press does. The pill is decoration — `pointer-events:
none` and `aria-hidden` — so the target stays screen-wide and a screen reader
still hears one control. Only app-shell's version/digest changes; it still has
no component or Plugin consumers, and no Plugin manifest, signed bytes or
component pin changes. No Catalog publication or Machine upgrade is needed.

Scoped release 3.24.0 records app-shell 1.1.15: a download nobody asked for is
a translucent hairline at the top edge rather than a bar of text the user can
only watch, and the bar arrives with the thing it announces
(`updateShowsHairline`, `updateHairlineSx`). `UpdatePhase` gains `rejected`
and `abandoned` for a build this device watched fail to start: the worker
serves the previous generation again, stops promoting that deploy in a
version-scoped state cache, and the bar carries a warning-toned notice whose
press lifts the rejection. `useAutoUpdate` gains `beforeReload` so the app can
record the swap its next boot has to sign for. Only app-shell's version/digest
changes; it still has no component or Plugin consumers, and no Plugin manifest,
signed bytes or component pin changes. No Catalog publication or Machine
upgrade is needed.

Scoped release 3.23.0 records app-shell 1.1.14: the shell-refresh progress
added in 3.22.0 is opt-in. That reply port's other caller is the previous
build's client, which resolves on the first message it receives and reads one
without `ok` as a failed download, so an unasked progress message stranded
every open older page on "could not be downloaded yet · retrying" against a
download that had in fact succeeded. The worker now streams batches only to a
client that sends `progress: true`, and an unflagged request keeps its exact
single-reply shape. Only app-shell's version/digest changes; it still has no
component or Plugin consumers, and no Plugin manifest, signed bytes or
component pin changes. No Catalog publication or Machine upgrade is needed.

Scoped release 3.22.0 records app-shell 1.1.13: the update banner is now the
update control. The deployed build is downloaded as soon as a deploy is
detected and the service worker streams its boot-asset count back, so the bar
fills with a real download and a press swaps builds from cache alone
(`downloadUpdate`/`reloadIntoUpdate` replace `applyUpdate`; `useAutoUpdate`
gains `phase`, `progress` and `requestUpdate`, and `update-presentation.ts`
owns the fill). The automatic countdown is unchanged and still arrives for a
user who never presses. Only app-shell's version/digest changes; it still has no
component or Plugin consumers, and no Plugin manifest, signed bytes or
component pin changes. No Catalog publication or Machine upgrade is needed.

Scoped release 3.21.0 records app-shell 1.1.12: a zoomed preview figure moves
like a scroll view instead of a dragged box. A released pan now coasts its
smoothed speed out on one compositor transition whose curve leaves at exactly
the speed the finger did, an axis the figure already fits is rigid rather than
elastic — a wide Mermaid diagram no longer drifts vertically while it is panned
sideways — a settle keeps its pan layer promoted instead of demoting it on the
frame the animation starts, and a finger landing mid-settle freezes the figure
where it is painted rather than jumping to the target. The same freeze fixes a
second zoom step taken mid-animation, which used to measure a stale rect and
bake a size the figure never had. Only app-shell's version/digest changes; it
still has no component or Plugin consumers, and no Plugin manifest, signed bytes
or component pin changes. No Catalog publication or Machine upgrade is needed.

Scoped release 3.20.0 records app-shell 1.1.11: a deployed build is applied by
the client itself on every surface. `useAutoUpdate` and the pure
`update-policy` rules move the countdown out of the desktop banner so the phone
runs the same policy, add the foreground dwell a resumed PWA needs, and re-arm
the one-second check that a held countdown previously dropped — a busy page
could stay on the old build until it was reloaded by hand. Only app-shell's
version/digest changes; it still has no component or Plugin consumers, and no
Plugin manifest, signed bytes or component pin changes. No Catalog publication
or Machine upgrade is needed.

Scoped release 3.19.0 records app-shell 1.1.10: a fullscreen preview also takes
the document background and colour scheme to its backdrop while it is open. The
iOS standalone status bar sits above the web view and a light iPhone PWA fills
that strip from the document, not from `theme-color`, so the bar stayed white
over a near-black preview; all three writes are snapshotted and restored on
close. Only app-shell's version/digest changes; it still has no component or
Plugin consumers, and no Plugin manifest, signed bytes or component pin
changes. No Catalog publication or Machine upgrade is needed.

Scoped release 3.18.0 records app-shell 1.1.9: the lightbox commits the neutral
paint when it swaps the pan layer's layout size. A CSS transition starts from
the previous style recalculation, so baking (or unbaking) the layout and
starting an animated transform in the same task interpolated the old transform
against the new layout — a 3x figure flashed to 9x and eased back over the
settle, the twitch at the end of a pinch. Only app-shell's version/digest
changes; it still has no component or Plugin consumers, and no Plugin manifest,
signed bytes or component pin changes. No Catalog publication or Machine
upgrade is needed.

Scoped release 3.17.0 records app-shell 1.1.8: the lightbox's baked pan layer
scales the plate's padding with it, so settling a pinch no longer widens the
content box and twitches the artwork, and a fullscreen preview takes the iOS
standalone status bar to its backdrop colour (through the sheets' own
`setStatusBarColor`, now shared) and restores the app's colour on close. Only
app-shell's version/digest changes; it still has no component or Plugin
consumers, and no Plugin manifest, signed bytes or component pin changes. No
Catalog publication or Machine upgrade is needed.

Scoped release 3.16.0 records app-shell 1.1.7: the lightbox writes its plate
onto an inline-SVG figure's own element. A host renderer paints a background on
the SVG root, and that inline style beat the component's class rule, so a light
figure lost its white plate and its dark strokes disappeared into the near-black
backdrop. Only app-shell's version/digest changes; it still has no component or
Plugin consumers, and no Plugin manifest, signed bytes or component pin changes.
No Catalog publication or Machine upgrade is needed.

Scoped release 3.15.0 records app-shell 1.1.6: a zoomed lightbox figure keeps
`flexShrink: 0`, so the baked pan layer is no longer shrunk back to the viewport
by the centring flex row — an inline SVG diagram stayed pinned at fit size
because its automatic flex minimum is zero. Only app-shell's version/digest
changes; it still has no component or Plugin consumers, and no Plugin manifest,
signed bytes or component pin changes. No Catalog publication or Machine
upgrade is needed.

Scoped release 3.14.0 records app-shell 1.1.5: the connection banner's update
action now downloads the deployed shell through the service worker before it
reloads and reports whether that finished (`applyUpdate(): Promise<boolean>`),
so a weak connection keeps the running build. Only app-shell's version/digest
changes; it still has no component or Plugin consumers, and no Plugin manifest,
signed bytes or component pin changes. No Catalog publication or Machine
upgrade is needed.

Scoped release 3.13.0 records app-shell 1.1.4's already-integrated gallery image
contract. Only app-shell's version/digest changes; it still has no component or
Plugin consumers. Current independently released Claude Code 3.1.28 and Zed
1.20.0 sources are snapshotted without changing their manifests, signed bytes
or 3.11.0 component pins. No Catalog publication or Machine upgrade is needed.

Run:

```sh
just plugin-check
just plugin-build <plugin-id>
```

`plugin-check` validates publishable package manifests and exports, source
digests, exact dependency pins, plugin and entry-point identity, Provider
payload versions, the Zed adapter version, legacy coordinated history, and new
dependency-closure transitions. `provider-check` additionally proves the Plugins
can build from isolated source copies. The repository-wide `just check` includes
both gates.

For release preparation, `--print-digests` and `--print-closure` print candidate
metadata only; they are not validation or publication commands. Normal
`bun tools/check-plugin-components.ts` validates
the complete tree in the pinned shell (Cargo metadata inherits that shell).

An explicit `plugin_additions` list permits new first-party Plugin identities in
a post-baseline closure release. It must exactly account for the additional
nodes; identity reuse, duplicates and undeclared additions are refused.
An explicit `plugin_removals` list likewise retires existing identities: each
must be present in the previous release and absent from the new one, and a
retired identity can never be added back. Undeclared removals are refused.
Existing release snapshots and component-change version rules remain immutable.

## Owned preference state

`@cowboy/state-store/core` has no React dependency. v2 requires explicit typed
serialize/deserialize functions and prevents a decoder from widening the store's
inferred type. Existing Web codecs preserve preference keys and encodings.
Listeners belong to subscriptions, with release on last unsubscribe; owned
instances additionally expose idempotent `dispose()`. Delayed callbacks are
fenced across listener/instance lifetimes. Failed storage access cannot leave a
committed value invisible to its subscribers. See the
[component contract](../components/state-store/README.md) for fallback
semantics. View cleanup neither deletes preferences nor cancels Machine work.

`just example-auth-build-all` discovers every login host under
`examples/authentication/` and requires its own manifest and SDK-only package
build. The examples include release-ready Password and Passkey source packages;
they are not additional Machine installations or an alternative release format.
They join `provider-check` so a shared SDK change exercises the local-login
migration prerequisites as well as all Machine Plugins.

## Layout

```text
components/
  registry.json
  plugin-contract/
  plugin-sdk/
  plugin-api/
  app-shell/
  state-store/
  state-sync/
  state-sync-idb/
  provider-sdk/
  provider-ui/
  provider-runtime/
  code-intelligence/
plugins/
  <agent-provider>/plugin.json + provider.json
  zed/plugin.json + adapter/
  github/plugin.json + contract.json
examples/authentication/
  <authentication-provider>/plugin.json + authentication.json
```

Machine Plugin state lives under `plugins/`. Startup atomically adopts the old
`providers/` root only when the new root does not yet exist. Provider-named auth
replica paths remain capability-specific state, not an extension lifecycle.

### `3.158.0`

- `cowboy.provider-runtime` `1.3.37` (`cowboy-antigravity-acp` `1.0.31`): add content-free per-step backend timing and usage-update diagnostics in `evidence.mjs` and `proxy.mjs` for worker `wait_cache` projection.
- `codex` `3.6.43`: opt into `COWBOY_PRIVATE_CODEX_REQUEST_OBSERVATION=codex-otlp-http-v1`, fail-closed effective OTel policy inspection across layers, and dynamic `otel.headers_helper`.
- Companion agent providers pinning `cowboy.provider-runtime` advanced by one patch version.


Release 3.192.0 records p2's attested colocated Antigravity native-session
support: `cowboy.provider-runtime` 1.3.64, `cowboy-antigravity-acp` 1.0.54,
`cowboy-antigravity-launch` 1.1.6 and Antigravity 0.2.71. Its immutable
release entry is retained unchanged.

Release 3.193.0 records the integrated `cowboy.provider-runtime` 1.3.65 and
`cowboy-antigravity-acp` 1.0.55: in addition to the colocated launch support,
the signed Antigravity auth probe and refresh-free portable quota read run in
the account's projected home, without starting the vendor CLI or renewing
credentials. Explicit idle renewal uses the existing native usage command.
Antigravity 0.2.72 opts into this exact signed host contract; other Agent
Plugins advance their shared component pin only.

Release 3.209.0 records the signed Antigravity executor delegation profile and
stable resume prefixes in `cowboy.provider-runtime` 1.3.77,
`cowboy-antigravity-acp` 1.0.67 and `cowboy-antigravity-launch` 1.1.7.
Antigravity 0.2.86 declares the split-execution executor arguments while
retaining the colocated direct-native selection. All seven Agent Provider
Plugins advance by one patch and pin the new runtime component.

Release 3.266.0 records `cowboy.provider-runtime` 1.3.122 and `matrix-pi` 0.6.6
(from `dravengarden/matrix-pi` `d4280c4`), replacing the default Gemini 4
Hydrogen presets and routing rows on Antigravity (`0.2.136`) and Matrix Pi ·
Gemini (`0.1.24`) with Gemini Helium (`gemini-helium`). All eleven Agent
Provider Plugins advance by one patch and pin the new runtime component.

Release 3.267.0 records `cowboy.provider-runtime` 1.3.123 and `matrix-pi` 0.6.7
(from `dravengarden/matrix-pi` `ddbf5dc`), projecting Pi `usage.reasoning` to ACP
`thoughtTokens` and `model_usage[].token_count.reasoningTokens` with `<= output`
guardrails, and adding process-local Google Interactions (`previous_interaction_id`)
session continuation with bounded telemetry and forced full-history recovery. All eleven Agent Provider Plugins advance by one patch and pin the
new runtime component.
