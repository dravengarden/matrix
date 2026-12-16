# Session extension Plugins: memory backends and call profiles

The memory and call-profile session extensions are data-only Plugins.

## Problem

Two session capabilities are integrations compiled into core and duplicated in
Provider Plugins, contrary to CR-0 and CR-1:

- **Zion memory.** Core stores `memory.tools` and `memory.recall` switches
  but does not own historical memory. The memory client and Machine relay
  reach the independent Zion service using a private binding. Providers expose
  only the four Zion MCP tools declared by the backend contract.
- **Review calls.** The managed-call purposes (`review`, `design_review`,
  `analysis`) are a closed core enum, and the agent-facing guidance that tells
  an agent when and how to ask for a review is a string copied into each
  Provider Plugin (`AGENT_CALLS_PROMPT`).

## Boundary

The managed-call mechanism stays core: grants, Machine protocol, snapshots, the
read-only network-free sandbox, split placement and the per-Provider
`read_only_v1` profile are execution security, which CR-0 reserves to the
generic layer. What moves to Plugins is what is integration-specific:

| Concern | Owner after this change |
|---|---|
| Memory protocol, tool names, recall/observe capability | `memory_backend` Plugin (data-only contract) |
| Memory endpoint, token, project mapping | Machine-private binding file, never signed package data |
| Memory driver code | `cowboy.memory-client` component, one closed driver per protocol |
| Per-agent and per-session memory switches | Controller (generic, no backend name) |
| Call purposes, agent-facing review guidance | `call_profile` Plugin (data-only contract) |
| Call grants, snapshot, sandbox, placement | Core (unchanged) |

## `memory_backend` Plugin kind

Release schema 5, payload schema 1, Plugin SDK 1.12+. Data-only like
`telemetry_backend`: no executable artifacts, URLs or credentials. Catalog
readers before session extensions accept release schemas up to 4, so they skip
these envelopes instead of failing to decode an unknown kind.

```json
{
  "schema_version": 1,
  "id": "zion",
  "version": "1.0.2",
  "display_name": "Zion",
  "description": "Shared, evidence-backed memory across Codex and Claude sessions.",
  "supported_platforms": [{"os": "linux", "architecture": "x86_64"}],
  "protocol": "zion_http_v1",
  "tools": ["memory_search", "memory_get", "memory_put", "memory_forget"],
  "recall": true,
  "observe": true
}
```

`protocol` is a closed enum. New publication, installation and session
enrollment support only `zion_http_v1`, Plugin ID `zion`, and the four
bounded, distinct tool names shown above. They are the MCP allow-list a
Provider may expose. Previously signed `matrix_http_v1` packages remain
decodable and verifiable for Catalog inspection, Machine inventory,
uninstallation and generation retirement; this grants no new use of the
retired memory backend.

The binding stays private to the Machine user that runs the Provider:
`$XDG_CONFIG_HOME/cowboy/memory/zion/<client>.json` (mode 0600, owner
only), containing `endpoint`, `token`, `state_dir` and `projects`.

## `call_profile` Plugin kind

Release schema 5, payload schema 1, Plugin SDK 1.12+, data-only.

```json
{
  "schema_version": 1,
  "id": "review",
  "version": "1.0.0",
  "display_name": "Review",
  "purposes": [
    {"id": "review", "label": "Code review"},
    {"id": "design_review", "label": "Design review"},
    {"id": "analysis", "label": "Analysis"}
  ],
  "guidance": "<agent-facing text, at most 4 KiB>"
}
```

Payload schema 1 may only label the purposes core managed calls accept
(`review`, `design_review`, `analysis`); a profile-defined purpose needs a
later payload schema together with core request validation, so it is refused
today rather than advertised and then rejected. Guidance replaces each
Provider's copy of `AGENT_CALLS_PROMPT`; `{{peer}}` and `{{peer_command}}` are
the only placeholders.

## Delivery to a session

The Controller resolves, per session, the enabled memory backend (an installed
`memory_backend` release on the Provider's runtime Machine, or none) with the
effective tools/recall switches, and the enabled call profiles. It sends the
result with the worker launch. The Machine writes it as a private session
descriptor and exposes its path to the Provider launcher as
`MATRIX_SESSION_EXTENSIONS`:

```json
{
  "schema": 1,
  "memory": {
    "plugin": {"id": "zion", "version": "1.0.0", "digest": "sha256:…"},
    "protocol": "zion_http_v1",
    "tools": ["memory_search", "…"],
    "enable_tools": true,
    "enable_recall": true,
    "observe": true
  },
  "calls": {
    "purposes": ["review", "design_review", "analysis"],
    "guidance": "…"
  }
}
```

On a Machine that runs the memory relay, `memory.relay` adds the session's
loopback `endpoint`, its `token` and its private outbox `state_dir`. A launcher
without a local binding uses it; see
[Zion Provider integration](matrix-memory.md#every-machine-and-every-agent).

Provider launchers read only this descriptor and the private binding it names.
No descriptor means no Zion memory; the release's built-in call guidance
remains available. A Machine that cannot resolve or write the descriptor sets
`MATRIX_SESSION_EXTENSIONS=disabled`, so the session runs without memory
instead of falling back to an enrollment that ignores its switches. A
descriptor that later disappears or is unsafe or malformed is treated the
same way by the Provider. The Machine carries at most eight call profiles and
refuses to publish a descriptor larger than the Providers' 64 KiB read limit. Both
switches off means no memory at all, including observation. A backend that
recalls without observing still answers context. Codex exposes only the
backend's declared tools through `enabled_tools`; Claude allows exactly
their `mcp__zion__<tool>` names.

The Tools documents keep schema 1 and use only the `memory` wire and
storage key. At Controller startup, stored Tools documents from before the
rename are migrated together with their digest-bound call budgets, before
Hub settings load. The HTTP API and Web do not accept or translate the old
key. Deploy the Controller and Web together.

See the [Zion-only upgrade instructions](matrix-memory.md#upgrading-to-zion-only-memory)
for the binding move, Plugin retirement and generation changes.
