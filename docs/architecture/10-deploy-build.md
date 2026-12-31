# Build & deploy

> Archived after old Matrix closed. Do not execute this procedure.
> For new Matrix releases follow `next/install/README.md`.


cowboy ships as three independent Nix artifacts: the HTTP/control-plane + worker
package, a narrowly sourced stable Machine package, and the React SPA. This keeps
frontend, broker, and session-runtime update frequency independent.

## The build graph

```mermaid
flowchart TB
    SRC["web/src + bun.lock"] --> DEPS["deps FOD<br/>(installed node_modules)"]
    DEPS --> WEB["cowboy-web<br/>buildBunViteApp → dist"]
    RS["Rust source<br/>(web excluded)"] --> BIN["cowboy + worker<br/>buildRustPackage"]
    MS["Machine source subset"] --> MH["cowboy-machine<br/>no-default-features"]
    WEB --> LINK["atomic /run/cowboy-web symlink"]

    style WEB fill:#eef2ff,stroke:#6366f1
    style BIN fill:#dcfce7,stroke:#16a34a
    style MH fill:#fef9c3,stroke:#ca8a04
```

- **`cowboy-web`** uses Matrix's local `nix/bun-vite-app.nix` builder — a
  deps-only FOD (installed `node_modules`, keyed by `depsHash`) plus a normal
  offline build. UI and state components are publishable source packages under
  `components/`; they and `web` are members of the root Bun workspace and are
  linked as `workspace:*` dependencies. Refresh `depsHash` only when `bun.lock`
  or a workspace `package.json` changes.
- **`cowboy`** is a `buildRustPackage` whose source filter excludes frontend
  files except the TypeScript protocol fixture used by Rust contract tests.
  It pins crates via **`cargoHash` / `fetchCargoVendor`** (not
  `cargoLock`): crates.io now 403s the download endpoint for requests with no
  User-Agent, and the plain-fetchurl `cargoLock` path sends none.
- **`cowboy-machine`** uses a source fileset containing only the Machine host,
  broker, runtime wire contract, installer, and entry point. It builds with
  `--no-default-features --features machine-host`; the control-plane package
  does not compile or install Machine-host entry points, so an
  ordinary Matrix code change does not alter the broker's store path.
- **`cowboy-web`** is switched by atomically replacing `/run/cowboy-web`; the
  backend reads assets at request time and computes ETags/version IDs from their
  bytes.

## Dev workflow

The `justfile` is the task surface (run inside `nix develop`):

| Task | Does |
|---|---|
| `just install` | Verify isolation, then install a checkout-local `web/node_modules` |
| `just dev` | `cargo run --locked -- serve` (foreground daemon) |
| `just dev-web` | Vite dev server with HMR, proxying `/ws` + `/healthz` to the daemon |
| `just build-web` | build the SPA bundle |
| `just build` | `build-web` then `cargo build --release --locked` |
| `just check` | `fmt` + `lint` (clippy `-D warnings` + oxlint) + `typecheck` |

Local Rust builds use Cargo incremental compilation. `just build-cached`
explicitly disables incremental compilation and enables sccache for measured
clean-rebuild experiments at a stable target path. On 2026-07-18, a full
`--all-targets --all-features` cold build took 28.20s with plain Cargo; rebuilding
the cleared same-path target took 16.41s with 282 Rust cache hits. The hermetic
`nix build` uses Nix's own Cargo dependency caching instead.

Bun's install cache is safe to share between same-user worktrees, but every
worktree owns its real `node_modules` directories and its workspace links back
into that worktree's `components/`. `just install` rejects a
checkout-level `node_modules` symlink during checks; the install path removes
only that borrowed link, leaves its target untouched, and creates a local
dependency view. It then verifies every local package link after installation.
The same preflight rejects and the install path removes the obsolete,
gitignored `web/src/_shell` link left by the retired cross-repository UI seam.
Bun is pinned in `nix/bun.nix`; `just toolchain-check` rejects any other
version.

## CLI / daemon flags

`matrix serve` is the daemon. The flags that shape a deployment:

| Flag | Default | Purpose |
|---|---|---|
| `--bind` | `127.0.0.1:3333` | listen address |
| `--workspace-root` | `.` | root the session pickers scope to |
| `--database-url` | — | enable SQLite persistence ([Storage](05-storage.md)); in-memory if absent |
| `--web-root` | `web/dist` | separately deployed SPA directory |

The hidden legacy `--postgres-url` spelling remains accepted for existing
deployments.

Other subcommands: `serve-acp` (the ACP server face for Zed), `login` (complete
browser-approved client authorization ahead of first use), and `try-agent`
(one-shot provider smoke test).

`serve-acp` is a thin stdio bridge to the running daemon, not a second cowboy
instance. Register one Zed External Agent entry per provider:

```text
matrix serve-acp --provider codex
matrix serve-acp --provider claude-code
matrix serve-acp --provider grok
```

No copied API token is required. The first authenticated connection opens the
server's normal Cardea/password login and explicit device-approval page, then
stores a sender-constrained rotating credential locally. Use
`matrix login https://matrix.example` to pre-authorize a computer. A remote
origin must use HTTPS; an explicitly auth-off local Service remains anonymous
local-owner by policy.

Each entry filters `session/list` and `session/load` to that provider, which
keeps imported threads under the correct agent identity. The bridge implements
the standard pending-`session/prompt` lifecycle plus the optional
`_cowboy/session/status` request and `_cowboy/session/status_changed`
notification for clients that need an out-of-band status snapshot.

Use independent custom IDs (`cowboy-codex`, `cowboy-claude`, and
`cowboy-grok`) when the native Registry agents must remain available. Zed
gives those settings its generic sparkle icon because custom agents have no
icon field. Reusing the official provider IDs preserves their icons but replaces
the native agents; distinct Matrix provider icons require published Registry
entries.

The stdio ACP process outlives daemon WebSocket disconnects. It publishes a
`reconnecting` status, retries with bounded exponential backoff, buffers commands,
then bootstraps again and reopens every attached session. A daemon restart
therefore does not become Zed's terminal `Failed to Launch` state.

TODO: expose Codex `subAgentActivity` and `thread/backgroundTerminals/list`
through the upstream Codex ACP adapter, then populate the bridge's currently
unknown `backgroundRunning` field. Until then `turnRunning` is authoritative,
but the bridge intentionally does not claim that detached background work is
idle.

## NixOS service shape

The aggregate machine flake carries only a pinned cold-start recovery release.
Ordinary application changes do not update its lock. From a clean committed
Matrix task worktree, build the narrowest affected project-owned release:

```bash
nix build .#matrix-web-release --out-link result-web
nix build .#matrix-controller-release --out-link result-controller
nix build .#matrix-machine-release --out-link result-machine
```

The target's machine-owned activator moves a stable Nix profile, verifies the
running release, rolls back failure, pins the Matrix commit, and records a
receipt. Web activation changes only the atomic `/run/cowboy-web` link;
controller activation restarts only `cowboy.service`; Machine activation is an
explicit maintenance transaction. A commit may be activated before it is
pushed, but the deploying task still owns publication or a descendant revert.
Machine success additionally requires the controller's Machine inventory to
report the release's active worker generation; process liveness alone is not a
release boundary.
The additional `matrix-machine-bootstrap-release` output is recovery-only: Nix
uses it to initialize an absent profile without silently authorizing a resident
Machine restart, and the component activator refuses it as an ordinary release.

The system `cowboy.service` runs **as the human SSH user** (so
the API and Zed-over-SSH share one identity). A lingered user manager owns
`cowboy-machine.service`, `cowboy-agents.slice`, and the
transient per-session workers. Agent-owned local state remains in the user's
normal tool-managed home.

Do not hot-deploy Matrix with `systemctl edit --runtime` or a store-path
`ExecStart` override. Such a drop-in outranks the newly activated NixOS unit and
can leave an older controller running behind a healthy endpoint. Temporary
integration releases use the same committed component transaction; push
remains optional until that transaction has passed. Change the aggregate
machine configuration only when the service contract, bootstrap recovery pin,
or host integration itself changes.

Rolling the Controller (or a Machine) back to an older binary also needs a
configuration that binary accepts: the configuration framework refuses unknown
keys, so a Service file setting a key a newer release added stops the
predecessor at startup. Before activating a rollback target, run that
target's own `bin/cowboy config check --scope service --file <the Service
file>` and restore a predecessor-compatible file from `config/history/` if it
fails ([configuration](../configuration.md#rolling-back-a-binary)).

See [Zero-interruption rolling updates](12-rolling-updates.md) for ownership,
drain, rollback, monitoring, and failure semantics.

## Safe activation from a cowboy session

A direct `nixos-rebuild switch` runs inside the invoking agent's service cgroup.
When activation stops cowboy, it can kill its own activation process after the
system profile moved but before `/run/current-system` and restarted units
converged. A dropped approval channel therefore proves neither success nor
failure.

After committing the Matrix change, build its immutable release and dispatch it
into an independent root systemd unit through the current machine interface.
Set `TASK_WORKTREE` to the clean task checkout and `COLUMBUS_ROOT` to the
Columbus checkout on the build host:

```bash
cd "$TASK_WORKTREE"
nix build .#matrix-web-release --out-link result-web
nix develop "$COLUMBUS_ROOT/machines" -c \
  just --justfile "$COLUMBUS_ROOT/machines/justfile" \
  cowboy-web-activate "$(readlink -f result-web)"
```

Use `cowboy-controller-activate` for the controller output and
`cowboy-machine-activate` for an explicitly approved Machine maintenance
release. The detached unit is under `system.slice`, so a controller restart
cannot kill it. The target serializes activation, rejects divergent lane
history, rolls back failed health checks, and writes a component receipt. Verify
the receipt and unit journal; never blindly repeat an activation. Web releases
reload installed PWAs through the service worker VERSION, which the Nix web
build sets from the source commit time; never edit it in `web/public/sw.js`.
They restart neither Matrix nor the detached runtime.
