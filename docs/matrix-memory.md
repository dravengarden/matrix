# Zion Provider integration

Zion is Matrix's optional long-term memory integration for every Agent and
Machine, including through the [Machine relay](#every-machine-and-every-agent). Installation
and native runtime acceptance are separate release receipts, not implied by
this document.

[Zion](https://github.com/dravengarden/zion) is an independent MIT-licensed memory backend.
For offline native conformance, Matrix pins its public source in the flake lock.
Run `nix develop -c just zion-native-conformance <native-root> <new-receipt>`
with the packaged native artifacts; an explicit source path can precede those
two arguments to test another checkout. The recipe builds that exact source
with `nix build .#zion` before entering the loopback-only namespace, initializes
a disposable instance using the Rust binary, and exercises its HTTP API with
scripted model responses and explicit session descriptors. The optional native
worker fixture accepts `zion_source` in its input JSON and builds it before
isolation too.

For the native-root fixture, extract the Linux x86_64 runtime archives built by
`just agent-plugin-runtime-build codex <base>` and
`just agent-plugin-runtime-build claude-code <base>` into `codex`, `codex-adapter`,
`claude` and `claude-adapter` subdirectories (native CLI and adapter archive,
respectively). Verify the bytes against their `runtime-artifacts.json` bindings.
Place each adapter's separately packaged `node` component at `runtime/node`
under its adapter root, preserving the executable bit and digest. Both probes
and turns then use the packaged entrypoints and Node runtime, not the shell's
build-tool version of Node.

## Reliability contract

Memory is never required. A Zion, relay, Controller, disk or configuration
failure may cost a session its memory; it must never stop, fail or noticeably
stall the session.

- No memory configuration or session fault fails a launch: the session starts
  without memory and the reason goes to the operator log, never to the model.
- A user turn waits for memory at most 5 seconds. After a failed exchange, turns
  skip recall for 30 seconds, so an outage costs one wait rather than one per
  turn. Background delivery probes the service and closes this breaker.
- A turn that recalled nothing carries a short unavailable notice.
- Completed turns stay in a private bounded outbox and are delivered later. A
  full or unwritable outbox loses that evidence, not the turn.
- A failing Zion MCP server is a failed optional tool, never a startup failure.
  The relay keeps Zion's latest MCP discovery answers (protocol metadata only),
  so a session started during an outage still gets its tools once Zion returns.

## Every Machine and every Agent

The `zion` Plugin is the opt-in on the Machine that runs the Provider. A
Machine with a local binding (below) talks to Zion directly. Any other Machine
serves a loopback endpoint with Zion's own routes, named with a per-session
token in the session descriptor. The Machine sends each request over its
authenticated Matrix connection. The Controller checks that the session belongs
to that Machine and has memory on, derives the Provider, workspace and execution
Machine from its own record, and forwards the request to `memory.home_machines`.
The home Machine maps that identity to a Zion binding, using its private
credential for the Provider, and calls Zion on its loopback.

The relay therefore adds no network path: it inherits whatever route the Machine
uses to reach the Controller, including the approved proxy route, and no Machine
but the home Machine holds a Zion credential. An unmapped workspace is
addressed by its own id on any Machine; Zion still checks the project against
the Provider's grant.

| Agent | Delivery | Zion client |
|---|---|---|
| Claude | Plugin adapter | `claude` |
| Codex | Plugin adapter | `codex` |
| Antigravity | Plugin adapter / worker relay | `antigravity` |
| Grok | ACP worker | `grok` |
| DeepSeek Harness | ACP worker | `deepseek-harness` |
| Claude DeepSeek | ACP worker | `claude-deepseek` |
| Codex DeepSeek | ACP worker | `codex-deepseek` |

Antigravity uses Zion through the worker bridge for split execution and its
Machine relay for colocated execution. The ACP worker declares Zion through ACP `mcpServers` (Grok defers these tools
behind `search_tool`, so its recall says how to reach them), prepends recall to the
prompt, and observes the session's own updates. Each client has its own
credential and private provider scope and shares user, project and machine
scopes with the others. Its home binding is
`$XDG_CONFIG_HOME/cowboy/memory/zion/<client>.json` on the home Machine.

The relay requires Machine protocol 41 on the runtime and home Machines. Sessions
started before their Machine's upgrade keep their previous behavior.

## Bindings

Zion is the first-party `zion` memory-backend Plugin with protocol
`zion_http_v1` (see [session extension Plugins](session-extension-plugins.md)).
Installing it on the Machine that runs the Provider and enabling Memory in the
session's Tools settings is the opt-in. The Machine passes a private
session-extension descriptor; the Provider then reads the private binding at
`$XDG_CONFIG_HOME/cowboy/memory/zion/<client>.json` (the default configuration
home is `~/.config`). The Memory tools and Automatic recall switches decide
whether MCP tools are exposed and context is recalled before each turn.
Without a valid descriptor naming Zion, the session has no Zion memory.
Every binding file must be a private regular file owned by the runtime user,
mode 0600. This is memory enrollment, never a Provider authentication projection.
Isolated variants never load another Provider's binding.

```json
{
  "schema": 1,
  "provider": "codex",
  "endpoint": "http://127.0.0.1:7331",
  "token": "PROVISION_A_PRIVATE_ZION_CLIENT_TOKEN",
  "state_dir": "$STUDIO_HOME/.local/state/zion-delivery",
  "projects": [
    {"workspace": "cowboy", "machine": "workshop", "project": "cowboy"},
    {"workspace": "cowboy", "machine": "attic", "project": "cowboy"},
    {"path": "$STUDIO_HOME/cowboy", "machine": "studio", "project": "cowboy"}
  ]
}
```

Replace `$STUDIO_HOME` with the absolute runtime user home on Studio before
writing the JSON (the example placeholders are not shell expansions).
Use actual registered workspace IDs. Remote sessions need exactly one
workspace/executor mapping. Local sessions need an exact enrolled cwd; unknown
worktrees need their own mapping or a session-aware launcher. There is no
directory-name heuristic or wildcard project grant. The service credential
fixes user, Provider and runtime; the descriptor fixes the execution binding.

Codex's private bridge disables native generation/use, adds authenticated HTTP
MCP and recalls bounded memory before each turn. It captures public completed
messages, command results and file changes. Its existing execution bridge still
owns every remote filesystem/process operation.

Claude's remote Mods facade allows only the four exact Zion MCP tools
alongside existing target tools. Its input bridge retrieves fresh context before
each user turn, including after compaction; native cached project instructions
are not used for dynamic recall. Zion calls run on Studio;
project tools continue through the target keeper. Local Claude retains its ACP
execution surface with Zion recall/MCP added. Native auto-memory is disabled.

Observations are redacted and bounded before a durable private queue.
Successful delivery is idempotent. Foreground user evidence supports explicit
writes; a completed turn schedules automatic extraction. The 512-file queue
limit gives a visible delivery failure on overflow. An abrupt process death
can lose the final in-memory segment; Zion's separate transcript hook adapter
can recover it, but Zion does not automatically scan native history.

MCP exposes search/read, evidence-backed create/correct and logical forget.
Forget preserves Git history. Physical erasure requires explicit backup/history
handling. No reasoning is collected. Redirects are refused, remote endpoints
require TLS, and tokens never enter signed artifacts, argv or repository data.

Acceptance includes actual native MCP discovery/calls, cross-Provider recall,
correction/forgetting, resume/compaction, outage delivery, scope isolation and
the existing packaged execution gates. A synthetic extraction or client test
alone does not establish native acceptance or improvement over built-in memory.

The MCP server name is `zion`; the only memory tools are `memory_search`,
`memory_get`, `memory_put` and `memory_forget`. Native tool names are qualified
as `mcp__zion__<tool>`. Requests go to `/mcp` and use `X-Zion-Binding`,
including when the home Machine supplies the authoritative binding. Zion
returns typed short memory IDs (`mem-xxxxxxxx`) and resource URIs under
`zion://`; Matrix treats these as backend-owned identifiers. Follow resource
links with `resources/read`. Zion's own environment uses `ZION_*`, including
`ZION_SESSION_BINDING`; Matrix's private session-extension descriptor remains
`MATRIX_SESSION_EXTENSIONS`.

## Upgrading to Zion-only memory

The former memory Plugin ID `matrix` is retired. Before upgrading the
Controller, Machines and Provider generations:

- Uninstall the old memory Plugin through the signed Plugin lifecycle.
  Retained signed packages remain readable for inventory and retirement,
  including after the upgrade, but cannot be installed or enrolled anew.
  Replace its desired entries in
  `machine-plugins.json` (or the host's equivalent declaration) with the
  released `zion` Plugin. Remove old memory Plugin Catalog entries through
  the normal publication/retirement workflow; no live state files are edited
  by this source change.
- Move each old `$XDG_CONFIG_HOME/cowboy/memory/matrix/*.json` binding to
  `$XDG_CONFIG_HOME/cowboy/memory/zion/`. For a still older standalone
  `~/.config/matrix/<provider>.json` enrollment, move it to the same canonical
  Zion binding directory. Preserve owner, mode 0600, credentials, project
  mappings and the referenced delivery state directory. Resolve any existing
  destination conflicts explicitly rather than replacing an enrollment.
- Remove standalone/native MCP configurations that mounted the old memory
  server and obsolete environment overrides; Matrix no longer uses them.
  Do not remove the separate Matrix control-plane MCP server.
- Deploy the compatible Zion release, including its storage/ID migration,
  alongside the new Matrix sources and signed Provider/Plugin generations.
  Reload sessions to pick up the new generation; an existing process is
  not retrofitted. A retained Zion session mounted on the Machine-private
  `/mcp/direct` URL continues to work across Machine restarts; the relay and
  descriptor readers normalize it to `/mcp`, never a retired Zion route.
  The Controller and Web must upgrade together: Tools
  documents now use only `memory`, and a transactional startup migration
  renames stored switches and rebinds matching calls-per-turn limits without
  changing their values.

The pinned Zion source in Matrix's flake remains the current public commit
until the independent Zion release lands. Historical release receipts and
experiment telemetry describe the versions that produced them, not additional
supported backend surfaces.
