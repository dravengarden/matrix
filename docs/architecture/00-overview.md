# Matrix architecture overview

> **Canonical contract:** See the [platform topology](../../specs/architecture/platform-topology.md) and [Living Specs](../../specs/README.md).
> This overview is retained for architectural context.

Matrix is a remote Agent IDE for directing coding agents across multiple
machines. Phone and desktop clients connect to one Rust control plane; the
control plane places each session on an enrolled Machine, and that Machine owns
a detached ACP worker for the session. The agent keeps running when every UI is
closed or the controller is restarted.

This document set describes the implementation as it stands. The normative
contracts are the [Living Specs](../../specs/README.md), including
[Agent Provider contracts](../../specs/domains/provider-contracts.md),
[Plugin releases](../../specs/domains/plugin-releases.md) and
[Provider account isolation](../../specs/domains/accounts/provider-accounts-and-isolation.md).
Operational growth and migration guidance is in [Operations](11-operations.md).

## The one idea

Matrix is a **server-authoritative fan-out hub** with Machine-owned execution:

1. The Hub assigns the durable session sequence and broadcasts one shared view
   of progress to every connected UI.
2. A selected `cowboy-machine` prepares an isolated workspace and owns the
   detached worker that speaks ACP to the Provider runtime.
3. Client and controller lifetimes are not agent lifetimes. Closing a tab,
   changing devices, or restarting the controller does not terminate a live
   worker.

ACP remains the agent boundary, not the public product model. Provider-specific
updates can pass through as typed or opaque ACP payloads without reducing the
underlying CLI to a lowest-common-denominator chat API.

## Topology

```mermaid
flowchart TB
    PHONE["Phone IDE"] --> HTTP["HTTPS + WSS"]
    DESKTOP["Desktop IDE"] --> HTTP
    HTTP --> HUB["Matrix Hub<br/>seq · state · fan-out"]
    HUB --> STORE[("PostgreSQL / SQLite")]
    HUB <-->|"local UDS or outbound WSS"| MACHINE["cowboy-machine"]
    MACHINE --> WORKER["detached ACP worker<br/>one per session"]
    WORKER --> PROVIDER["Claude Code / Codex /<br/>Grok / DeepSeek"]

    style HUB fill:#eef2ff,stroke:#6366f1
    style MACHINE fill:#fef9c3,stroke:#ca8a04
    style WORKER fill:#dcfce7,stroke:#16a34a
```

![Desktop and Mobile clients connect to a self-hosted Matrix Hub, which persists authoritative state and routes work to three Machine-owned runtimes](multi-machine.svg)

Remote Machines initiate outbound authenticated WebSocket connections; the
Hawk-local fast path uses a Unix-domain socket. The controller never opens a
public listener on each development host. Machine fencing, command
deduplication, worker snapshots, and event replay preserve ownership across
reconnects and rolling updates.

Remote product access requires HTTPS and device-bound authentication
([security contract](../device-transport-security.md)). The
[security roadmap](../secure-connectivity-design.md) prioritizes reliability of
this Option 1 path; application-local WireGuard remains deferred research and
does not change the current Hub/Machine/worker topology.

## Who owns what

| Boundary | Owns | Does not own |
|---|---|---|
| Desktop / Mobile | Input, navigation, rendering, and reconnect | Worker lifetime or authoritative session state |
| Self-hosted Hub | Sequence, persistence, routing, permissions, snapshots, and fan-out | Worktrees, Provider processes, or Machine secrets |
| Enrolled Machine | Identity, worktrees, detached ACP workers, and installed generations | Global ordering or cross-client presentation |
| Plugin generation | Exact Provider runtime, typed UI, components, and capability contract | Ambient browser or host capabilities |

These rules follow from the boundaries:

- **Machine-bound identity.** The Ed25519 private key stays on its Machine with
  mode 0600.
- **Bounded enrollment.** Codes are single-use, expire after 15 minutes, and are
  stored only by digest.
- **Scoped credentials.** Service credentials reach only compatible, installed
  Machine generations.
- **Fail-closed activation.** A signature, digest, schema, package, or platform
  mismatch cannot replace active bytes.

## Local and remote execution

A user picks a Project, grouped by Machine and directory, and then an installed
agent. Matrix determines Local or Remote from the two locations. In Local mode
the agent runtime and the project share a Machine. In Remote mode the runtime,
model connection, authentication, and private conversation state stay on the
runtime Machine, while files, shell commands, and task processes run on the
project Machine. The project Machine then needs no agent of its own.

Codex and Claude Code each support both modes with one Provider Plugin. Other
Providers need explicit remote-execution support. Code, Review, Git, and uploads
follow the same bound target. If the target is unavailable, the session never
silently moves execution to the runtime Machine. The contracts are in
[native execution environments](../execution-environments.md).

## Component map

| Layer | Modules | Role |
|---|---|---|
| CLI / controller | `src/main.rs`, `src/cli.rs`, `components/server/src/server.rs` | Commands, authenticated REST/WebSocket, and runtime-served SPA |
| Hub | `src/core.rs`, `components/store/src/persistence.rs` | Session state, `seq`, fan-out, queueing, and write-behind intents |
| Runtime routing | `src/supervisor.rs`, `src/remote_runtime.rs`, `src/runtime_router.rs` | Machine selection, fencing, replay, and idempotent commands |
| Machine host | `src/machine_*.rs`, `components/machine/src/*`, `components/machine/src/bin/cowboy-machine.rs` | Enrollment, workspace preparation, component lifecycle, and detached-worker supervision |
| ACP worker | `src/acp.rs`, `src/worker.rs`, `src/bin/cowboy-acp-worker.rs` | Provider handshake, prompts, permissions, streaming updates, and resume |
| Plugins and components | `src/plugin.rs`, `plugins/*`, `components/*` | Versioned integration manifests, shared contracts, and coordinated release validation |
| Agent Providers | `src/provider/*`, `plugins/*/provider.json` | Signed package contracts, launch generations, Service auth, and usage adapters |
| Storage | `components/store/src/store.rs`, `components/store/src/store/sqlite.rs`, `migrations/*` | PostgreSQL/SQLite durability, restore, pagination, and retention |
| Code plane | `src/code_review.rs`, `src/code_adapter.rs`, `src/code_cache.rs` | Worktree tree/diff/file/LSP data behind a stable Matrix API |
| Frontend | `web/src/*` | Desktop, mobile, transcript, composer, Machine, Provider, and code-review surfaces |

The Rust workspace layers these modules into crates. `cowboy-store`
(`components/store`) holds the store, persistence and every base module the
store reaches; `cowboy` (the root package) holds the Hub, runtime routing, ACP,
workers, the CLI and the rest of the base, and re-exports each store-crate module
at its old `cowboy::` path; `cowboy-server` and `cowboy-machine` sit on top. A
change above the store therefore recompiles neither the store crate nor its
tests. Tests that need the Hub and a real store live in the base crate's
`store_hub_tests` and reach the store through its `test-support` surface.

The axum process serves both APIs and the files under `--web-root`. Web releases
can therefore atomically switch `/run/cowboy-web` without rebuilding or
restarting the controller.

## End-to-end request flow

```mermaid
flowchart TB
    A["UI submits prompt"] --> B["Hub assigns state + command id"]
    B --> C["Supervisor routes to selected Machine"]
    C --> D["detached worker sends ACP prompt"]
    D --> E["Provider streams updates"]
    E --> F["worker replay buffer"]
    F --> G["Hub stamps seq + persists + broadcasts"]
    G --> H["all connected UIs render"]
    E --> I["TurnEnd drains queued work"]
    I --> B

    style B fill:#eef2ff,stroke:#6366f1
    style G fill:#dcfce7,stroke:#16a34a
```

## Read next

1. [Transport — ACP](01-acp-transport.md)
2. [Core — the Hub](02-core-hub.md)
3. [Supervisor & lifetime](03-supervisor.md)
4. [Providers](04-providers.md)
5. [Storage](05-storage.md)
6. [Server & wire API](06-server-api.md)
7. [Agent-owned memory boundary](08-memory.md)
8. [Frontend](09-frontend.md)
9. [Build & deploy](10-deploy-build.md)
10. [Operations](11-operations.md)
11. [Zero-interruption rolling updates](12-rolling-updates.md)
12. [Mobile code review](13-code-review.md)
13. [Multi-machine runtime](15-multi-machine.md)
14. [Admin console](14-admin.md)
15. [Product login](16-product-auth.md)
16. [Plugins and shared components](../plugin-components.md)

The stdio ACP bridge and isolated Zed code adapter remain optional compatibility
integrations. They are documented separately in
[Zed ACP integration](../integrations/zed.md) and
[Isolated Zed Code Provider](14-zed-code-provider.md); neither is part of the
primary phone/desktop control-plane topology.
