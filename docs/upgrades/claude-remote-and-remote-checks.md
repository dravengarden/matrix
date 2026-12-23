# Claude Remote and remote execution checks (S4)

## Claude Remote upgrade compatibility

Read this for changes to the standard Claude Plugin's CLI, Agent SDK, ACP
adapter, Mods or remote runtime. Remote Claude keeps inference, authentication
and history on the runtime Machine while the bound target owns project files
and processes. Local Claude acceptance does not establish this split.

## Inspect the candidate contract

For every Claude runtime upgrade, query current official
[tool documentation](https://code.claude.com/docs/en/tools-reference),
[Mods events](https://code.claude.com/docs/en/plugins/mods/events),
[types for the candidate build](https://code.claude.com/docs/en/plugins/mods/create#get-type-definitions-for-your-version)
and the release notes for the old-to-new version interval. Record the lookup
date, links and exact versions in the upgrade evidence; memory, registry tags
and a historical audit are not a substitute for this lookup. Batch independent
lookups and focus follow-up reading on differences and consumed behaviors.
Mods is an upstream extension surface; retain it rather than patching native
code or maintaining another model-facing tool schema. The docs do not establish
a blanket compatibility guarantee for every future CLI's tool results or
context lifecycle. In particular, a failed hook can continue into native local
execution unless its error handler denies the call.

Compare the accepted and candidate versions' generated event/result types and
actual tool definitions captured by the scripted loopback model. The generated
`.claude-plugin/types/claude-code-tools/index.d.ts` contains built-in inputs and
results; `claude-code/index.d.ts` describes Mods events and methods. Exact-build
types and observed tools take precedence when current docs describe another
version. Inspect the complete inventory, including native pass-through and
currently refused tools, rather than only the target routing list. Distinguish
removal from conditional availability by comparing the same platform, launch
flags, model/configuration and fixture capabilities; the public docs describe
tools that may not be exposed in a particular session.

Record a compact difference table: tool, old/new availability, schema/behavior
change, disposition and supporting test. Include unchanged consumed contracts
as a summary, rather than copying every schema into the report. Handle each
kind of difference before accepting the candidate:

| Difference | Required disposition |
| --- | --- |
| Added tool | Decide whether the feature belongs in this Remote lane. Implement target routing when needed, allow native handling only when it preserves target/context ownership, or explicitly retain refusal with a reason. Add coverage for that decision; discovering a tool does not require supporting it. |
| Removed, renamed or deprecated tool | Check routing, native pass-through, descriptions, launch allow/disallow lists, model instructions, task handles and tests for dependencies. Use a supported replacement or report the lost capability and block a candidate that breaks required behavior. Do not keep advertising or invoking a missing tool. Preserve compatibility for retained older session generations and their rollback artifacts. |
| Input/result or behavior change | Adapt the affected implementation and assertions. Check defaults, limits, file/read-edit semantics, permissions, cancellation, concurrency, task lifetime and context/resume behavior as relevant. An unchanged name or schema does not prove unchanged behavior. Add a regression scenario for the observed change. |

Do not forward unknown tools to `next` or broaden capabilities just to pass an
upgrade gate. If the docs/types are unavailable or conflict with observations,
retain the accepted version and report the unverified contract; do not mark the
candidate compatible. Review the surfaces Matrix consumes rather than reverse
engineering unrelated upstream internals.

The maintained routing list is `NATIVE_TOOLS` in
`plugins/claude-code/runtime/tools.mjs`; read it rather than freezing a count
here. Today the target tools are Bash, Read, Write, Edit, Glob, Grep,
NotebookEdit and TaskStop. `context-mod.js` permits native TodoWrite and
AskUserQuestion and, only for enrolled sessions, the exact Zion memory tools
listed in that module. Native `Agent` runs background subagents whose own tool
calls carry `agentId` through the same routing; `SendMessage` and `TaskStop`
reach native only for this session's registered agents. Unknown tools are
denied. Custom agents, agent isolation, plan files and attachments that
describe the runtime's files remain unsupported by this lane; adopting any of
them is a separate capability change.

Target project hooks (`.claude/settings.json` and `settings.local.json`, read
from the target at session start) are passed to native with `--settings`.
Native runs lifecycle and native-tool hooks; `CLAUDE_CODE_SHELL_PREFIX` routes
each registered command to `hook-proxy.mjs`, which runs it on the target. The
facade answers target tools before native hooks, so `context-mod.js` runs
PreToolUse, PostToolUse, PostToolUseFailure and PermissionRequest for them and
reproduces native's input, output folding and model-visible messages. Each
candidate CLI must be re-measured against these assumptions: the shell
prefix gets shell-form hooks as one argument with placeholders unsubstituted;
exec-form hooks bypass it; `classic.*` events (including `SubagentStart`)
carry the base hook input; facade calls never reach settings tool hooks;
PermissionRequest hooks race the host prompt; and a non-zero Bash exit is a
tool error. Bash parity is checked against
`tools/claude_shell_native_baseline.json`: re-run the native-local probe for a
candidate CLI (the shared cases are in `tools/claude_shell_cases.py`) and
re-capture native's command line, environment and snapshot generator, since
the facade reproduces them. Process lifetimes are checked against
`tools/claude_lifecycle_native_baseline.json` (cases in
`tools/claude_lifecycle_cases.py`, probe `tools/claude_lifecycle_native_probe.py`):
a command ends with its shell, a stop kills the whole tree, and the stop's
tree kill exists because the snapshot generator leaves `set -o monitor` on;
re-measure all three per CLI. PDF and file-type Reads are checked against
`tools/claude_pdf_native_baseline.json` (probe `tools/claude_pdf_native_probe.py`,
run in the dev shell for poppler): re-measure native's page limits, `pdftoppm`
arguments, binary-extension list and messages per CLI. Target skills and
commands are checked against `tools/claude_skill_native_baseline.json` (cases
in `tools/claude_skill_cases.py`, probe `tools/claude_skill_native_probe.py`).
They rely on measured native behavior to re-verify per CLI: plugin skills are
named `<plugin>:<name>` and listed only with a description; the initialize
`skills` allowlist filters them by full name; a Mods `tool.call` that changes
a Skill result drops the skill's messages, so names are projected in
`session.append` instead; `skill.prompt` sees the expanded text after native
would have run `!` commands (the mirror marks them so native does not); stored
attachments, the skill listing among them, render again on later requests;
and the attachment types `context-mod.js` drops as runtime-located
(`RUNTIME_ATTACHMENTS`) still cover native's producers. Target tools keep
native's descriptions, background deadlines rely on native stopping the waiter
task at its deadline with the measured notification text
(`background_deadline_*`), and an agent's background waiter must be the
agent's own call so native notifies the agent; these, Bash stdin, MCP scopes
and agent notification routing are captured in
`tools/claude_native_behavior_baseline.json` by
`tools/claude_native_behavior_probe.py`, and
`tools/claude-remote-native-baseline.test.mjs` pins the plugin's assumptions
to that receipt. Target MCP servers
(`mcp.mjs`, `mcp-proxy.mjs`) rely on measured native
scope, precedence and expansion rules, on the exec-server's `process/write`
and `process/output` notifications, and on native passing
`CLAUDE_CODE_SESSION_ID`/`CLAUDECODE` to stdio servers; re-measure them per CLI
and executor (the `target_mcp_*` checks). Completion notifications for target commands rely
on a plugin's `$.tool.call` of a native background Bash being notified like
the model's own, on the `<task-notification>` element shape the Mod rewrites,
and on `$.session.receive` staying unavailable (re-measure: if a later CLI
offers a native notification injection, prefer it over the waiter task);
the `*notification*` checks cover these. Session context relies on native's
instruction discovery (no AGENTS.md; CLAUDE.md, rules, imports, nested files),
on `prompt.context` rendering `instructionFiles` and the target `# gitStatus`
block even when the runtime is not a repository, on stripping the runtime's
Git section from `session_context`, and on the `tool.call hook additional
context:` label this module removes; re-measure them per CLI (the
`*instruction*` and `*git*` checks).
`tools/claude_context_native_baseline.json` (probe
`tools/claude_context_native_probe.py`) records these, and
`tools/claude-remote-context-baseline.test.mjs` runs the plugin's discovery
and Git section against it. `tools/claude_tools_native_baseline.json` (probe
`tools/claude_tools_native_probe.py`) is the default tool inventory with
schema and description digests; `tools/claude-remote-tools-baseline.test.mjs`
fails until every new tool is classified (routed, runtime, disallowed or not
offered), which is the added-tool disposition above. The packaged hook checks (`*_hook_*`/`*_hooks_*`,
`nonzero_bash_exit_is_native_tool_error`) cover these. The native hook
baselines are in `tools/claude_hooks_native_baseline.json` (probe
`tools/claude_hooks_native_probe.py`), and
`tools/claude-remote-hooks-baseline.test.mjs` checks the plugin's hook outcomes,
matchers, PermissionRequest race, shell-prefix form and agent hook input
against it. The order of two PermissionRequest decisions arriving together is
a native race; the plugin resolves it to deny.

Target tools are gated by native `$.tool.check` under the session's permission
mode, with asks raised to the SDK host as native `can_use_tool` requests by the
launcher. Re-verify for each CLI that `check` still agrees with native prompts
per mode (dontAsk is converted by the launcher) and that the request/response
shapes are unchanged; the `native_permission_*` and mode checks cover these.
`tools/claude_permissions_native_baseline.json` (probe
`tools/claude_permissions_native_probe.py`) records the check, native prompt
and result for each mode and call; `tools/claude-remote-permissions-baseline.test.mjs`
pins the agreement and the dontAsk and check denial texts to it.

Agent support depends on observed Mods behavior, so re-verify it for every CLI
candidate: the idle and queued (`delivery`/`queued_command`) notification
shapes, `turn.complete` agent outcomes, `next.signal` on abandoned held calls,
and that a pending Mods fetch holds back new turns but not a running turn's
TaskStop (the bridge keeps each observation to about one second). These, the
classic event input, notification doors and the Mod source forms native
silently disables (a handler built by a call, `$.session` in `session.start`,
reading `$.session.receive`) are in `tools/claude_mods_native_baseline.json`
(probe `tools/claude_mods_native_probe.py`), checked by
`tools/claude-remote-mods-baseline.test.mjs`. The packaged runner's `native_agent_*` and
`parent_turns_and_taskstop_progress_during_child_command` checks cover these.

Check shared CLI/SDK/ACP consumers through the parent upgrade workflow. Standard
Claude and Claude DeepSeek have different remote/authentication contracts.
Keep the builder's exact native-version guard until candidate acceptance exists;
in the isolated candidate worktree, change that guard and its emitted native
version together when needed to build the artifact under test. Never publish
that candidate or claim it accepted from a version probe alone.

## Fast feedback, then packaged acceptance

Run the cheap source gate before downloads, cross-platform builds or signing:

```bash
nix develop -c just claude-remote-check
```

It exercises routing for every supported tool, exact native pass-through,
unknown-tool refusal, authenticated bridge observation without resubmission,
error denial, file conflicts, result shapes, task cancellation and context
transforms. It uses disposable fixtures and no real Provider credentials.
It does not emulate Claude's implementation of Mods validation or timeouts.

Once the exact candidate CLI is available, use its official
[Mods validation and test commands](https://code.claude.com/docs/en/plugins/mods/create#test-the-mod)
for early feedback: `claude plugin validate <mod-directory>` and
`claude plugin test` from that directory. Use the immutable candidate executable,
an isolated fixture home and the actual Mod source; do not run whichever
`claude` happens to be on PATH. Native plugin tests need no session, sign-in or
network. Reuse relevant native tests when available; do not create a second
copy of the complete cross-Machine suite. Check the candidate's supported
commands and record absent facilities rather than assuming every version has
them. Validation and native Mod tests supplement, not replace, the source and
packaged execution gates.

For every CLI, SDK, ACP or remote-runtime candidate, build the actual immutable
adapter/native bytes through the parent builder and run:

```bash
nix develop -c just execution-worker-conformance \
  <claude-input.json> <new-receipt.json>
```

Use `provider: "claude-code"`, the exact CLI version/digest, executor
version/digest and packaged `adapter_launcher`. Read the input contract in
`src/worker_execution/tests.rs` and the current scenarios in
`tools/execution_claude_worker_conformance.py`; reuse their temporary Machines,
real worker/keeper and scripted loopback API. Do not substitute direct adapter
unit tests, production credentials or paid inference. Require `accepted: true`
and the current named scenarios, not a hard-coded historical check count:

- All routed tools execute against target bytes/processes; runtime sentinels
  stay unchanged. Cover native result validation, Unicode/CRLF, images,
  notebooks, range reads and stale-read conflicts.
- Concurrent searches, retained background output, cancellation and resume
  preserve task identity; lost receipts and transport outages never replay
  effects.
- Startup readiness makes zero model requests. Tool, title/auxiliary and
  compaction requests retain target context; cold ACP load and native resume
  preserve history and binding.
- Broken modules, bare mode, malformed native results and bridge failure deny
  execution without native local fallback.

When contract inspection finds an uncovered behavior change, add a focused
scenario to this existing runner before accepting it. The source hook tests
are fast fault isolation; only the real pinned CLI establishes that Claude
still loads, intercepts and validates the Mod correctly. See the
[Mods implementation record](../experiments/claude-mods-execution-2026-10-02.md).

## Keep upgrades efficient

Select checks from the actual change with
[remote execution checks by change](#remote-execution-checks-by-change), which covers every
remote suite, the Claude `claude-worker` phases and the native probes. A
version, display or preset bump selects nothing, and a later candidate reuses
the accepted receipt for every unselected suite and phase. Contract inspection
above still applies to a native change; extend a probe when it finds an
unmeasured behavior.

For presets/descriptions only, with unchanged runtime inputs and routing,
reuse accepted immutable runtime artifacts through the owned builder; run the
configuration/package gates rather than rebuilding the native execution suite.
Never use that shortcut for CLI/SDK/ACP, launch environment, context or routing
changes, even when upstream calls the release a patch.

Reuse digest-verified downloads, Nix build outputs and compiled test binaries.
Batch independent source checks; run costly packaged acceptance after those
pass. A conformance receipt is reusable only for the exact tested
CLI/adapter/runtime/executor bytes and test-source revision, with all required
scenarios present. A different candidate needs new acceptance. Record duration
and distinguish source checks, artifact build and native acceptance; do not
claim faster upgrades without timings. Build/publish all declared platforms,
but keep Linux acceptance separate from macOS execution evidence.

Run the parent's remaining deterministic gates and immutable release lifecycle
once the candidate passes. Publication, installation and actual installed
generation remain separate facts. For an authorized installation, use the
existing canary-first convergence and saved operation identities; preserve
retained generations. A failed canary stops further
rollout. Do not restart live sessions to make them use the new version. With
`plugins.auto_update_idle_sessions` on, the installation itself makes the
Controller reload idle sessions one by one, and no session lease prevents it, so
[installing is a decision about running sessions too](../agent-driven-plugin-release.md#converging-instead-of-typing-digests).

The upgrade report should identify the dated official-doc lookup, old/new
dependency pins and artifact digests, the tool difference table and its
dispositions (including removals and behavior-only changes), source/native
gate receipts and timings, remaining unsupported surfaces, platform evidence
and authorized installation result. If nothing changed in the consumed
contract, say so with the candidate test evidence; do not manufacture adapter
changes for every upstream upgrade.

## Remote execution checks by change

Read this before running remote execution acceptance for a Plugin upgrade or a
change to the execution path. Run only the suites the change needs; suites it
does not select keep their accepted receipts.

```bash
nix develop -c python3 tools/remote_impact.py --base <accepted revision>
```

Use the commit of the last accepted release (or the revision whose receipts
are reused) as the base. The output lists:

- `native_changed`: native sets whose pins changed: `claude` and `codex`
  (`runtime.dependencies` in each Plugin's `provider.json`, and their CLI and
  ACP adapter entries in `components/provider-runtime/lock.json`),
  `exec-server` (`components/execution-runtime/lock.json`) and `node` (the
  provider-runtime lock's `node`). Other components of the shared lock do not
  count.
- `suites`: each selected suite with its `kind`, `command` and the reasons it
  was selected. `unit` suites are cheap source gates; `packaged` suites run the
  built release bytes with a real worker and keeper; `native` suites compare
  the pinned native CLI or executor alone.
- `unmapped`: remote files the map does not name. Every suite runs until the
  map covers them; extend `tools/remote_check_map.json` in the same change.

For `claude-worker`, set the conformance input's `"phases"` to the reported
list (`"all"`: omit the field; `[]`: the base startup and turn alone). Run each
listed native probe into a fresh receipt and diff it with its baseline (probe
receipts replace per-run ids and paths, so equal behavior compares equal).
Where it differs, decide whether the plugin must follow, update the baseline
in the same change, run `just claude-remote-check`, and add the phases the map
lists for that probe. Probes measure only the phases in the map's
`native_covered`; a native change also runs every other phase, because the
plugin relies on native behavior there that no probe captures yet. Moving a
phase into `native_covered` requires a probe and baseline for its native
assumptions. The Claude-specific contract review is in
[Claude Remote compatibility](#claude-remote-upgrade-compatibility).

## What selects what

| Change | Suites |
| --- | --- |
| Version, display or preset fields of a Plugin manifest | none |
| Claude native pins | `claude-remote-check`, `claude-worker` (probes, phases outside `native_covered`, then phases of differing probes), `claude-task-stop` |
| Codex native pins | `codex-adapter-check`, `codex-worker`, `codex-turn`, `child-stop`, `codex-hooks` |
| Executor (`exec-server`) or Node lock | every suite built on them; `claude-worker` in full |
| A Claude runtime feature module | `claude-remote-check`, `claude-worker` with that module's phase |
| A Claude runtime core module | `claude-remote-check`, `claude-worker` in full |
| Codex launcher or adapter patch | `codex-adapter-check`, `codex-worker` |
| `codex-acp` launcher | `codex-adapter-check`, `codex-worker`, `handshake-recovery` |
| Non-inert keys of a Plugin manifest | that Plugin's unit gate and worker suite; Codex also `session`, whose fixture is built from it |
| Execution transport, keeper, protocol or wire modules | `execution-rust-tests`, both worker suites, `session`; keeper modules add `keeper` and `claude-task-stop` |
| Worker binary, `worker.rs` or `acp_bridge.rs` | `execution-rust-tests`, both worker suites, `session` |
| Keeper binary (`matrix-execution-host`) | as the keeper modules |
| Machine control modules (`src/machine_*`) or Machine binaries | `execution-rust-tests`, `session` |
| Server execution-session API (`components/server/src/server/execution*`) | `execution-rust-tests`, `session` |
| Shared `components/memory-client` | `claude-remote-check`, both worker suites |
| A harness file under `tools/` | every suite whose entry imports it, transitively |

`just claude-remote-check` and `python3 -m unittest discover -s tools -p
remote_impact_test.py` pin the selection: the tests fail when a remote file is
missing from the map, the map names a missing file or recipe, or the Claude
phases differ from the conformance harness. Release pipeline gates outside
remote execution (`check-compact`, `agent-worker-conformance`,
`catalog-reader-conformance`, signing and publication) still run as the
release workflow requires.
