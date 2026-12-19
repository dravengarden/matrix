<p align="right">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/">
    <img src="site/assets/matrix-readme-mark.svg" width="132" height="120" alt="Matrix — matte graphite mini-console displaying three emerald digital rain columns">
  </a>
</p>

<h1 align="center">Matrix</h1>

<p align="center">
  <strong>Run coding agents on your machines. Control them from anywhere.</strong><br>
  A self-hosted remote Agent IDE for durable work across desktop, mobile, and every Machine you control.
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/">
    <img src="https://img.shields.io/badge/website-live-0E8F64?style=flat-square" alt="Matrix website">
  </a>
  <a href="https://github.com/dravengarden/matrix/actions/workflows/website.yml">
    <img src="https://github.com/dravengarden/matrix/actions/workflows/website.yml/badge.svg" alt="Website build">
  </a>
  <a href="LICENSE">
    <img src="https://img.shields.io/badge/license-MIT-0A7B55?style=flat-square" alt="MIT license">
  </a>
  <a href="https://agentclientprotocol.com/">
    <img src="https://img.shields.io/badge/protocol-ACP_native-0E8F64?style=flat-square" alt="ACP native">
  </a>
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/"><strong>Website</strong></a>
  · <a href="#quick-start">Quick start</a>
  · <a href="#supported-agents">Agents</a>
  · <a href="#architecture">Architecture</a>
  · <a href="#plugin-ecosystem">Plugins</a>
  · <a href="docs/INDEX.md">Documentation</a>
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="site/assets/matrix-remote-topology-dark-v4.webp">
      <img src="site/assets/matrix-remote-topology-light-v3.webp" alt="Matrix Desktop and Mobile connect through one self-hosted Hub to three generic macOS and Linux Machines running multiple coding agents" width="1100">
    </picture>
  </a>
</p>

<p align="center"><sub>Clients control. The Hub remembers. Your Machines execute.</sub></p>

Matrix keeps long-running coding agents close to the work. Self-host one Hub,
enroll Linux and macOS Machines, and direct Codex, Claude Code, Antigravity,
Grok, DeepSeek, or your own Plugin from a keyboard-first desktop or touch-first
mobile workspace. Reconnect later without moving the worktree, credentials, or agent
process away from the Machine where it started.

> [!IMPORTANT]
> Matrix is active, pre-1.0, and source-first. There is no stable binary release
> yet; build from source and expect interfaces to evolve.

## Why Matrix

- **One Hub, many Machines.** Place sessions on any enrolled host and switch
  between them without changing IDEs or juggling SSH tabs.
- **Workers outlive clients.** Closing a browser or restarting a Controller does
  not stop the detached, Machine-owned ACP worker.
- **Agent work stays legible.** Plans, tool calls, permissions, code, diffs,
  queues, and runtime state remain visible instead of collapsing into chat.
- **Each surface fits its input model.** Desktop is dense and keyboard/Vim-first;
  Mobile is touch-first and progressively disclosed.
- **Plugins are releases, not scripts.** Signed, immutable, Machine-scoped
  generations stage, probe, activate, drain, and roll back explicitly.
- **The control plane is yours.** Run the Hub, database, Machines, credentials,
  and release policy on infrastructure you control—there is no shared Matrix
  cloud.

## Quick start

Three steps: build and start one Hub, serve it over HTTPS, then enroll the
Machines where your work lives.

### Prerequisites

- [Nix](https://nixos.org/download/) with flakes enabled
- Linux or macOS
- Git

### 1. Build

Clone Matrix, enter its pinned environment, install checkout-local frontend
dependencies, and build a release:

```sh
git clone https://github.com/dravengarden/matrix.git
cd matrix
nix develop
just install
just build
```

### 2. Start the Hub

Start a local Hub with SQLite persistence:

```sh
MATRIX_PUBLIC_ORIGIN=https://matrix.example ./target/release/cowboy-controller serve \
  --database-url sqlite:///tmp/matrix.sqlite3
```

Put a same-host TLS reverse proxy in front of `127.0.0.1:3333`, then open your
configured HTTPS origin. Product login and device proofs are mandatory: enable
signed [Authentication Provider Plugins](examples/authentication/README.md) for
optional local Password, WebAuthn Passkeys, or standard OIDC (including
self-hosted [Better Auth](examples/authentication/better-auth/README.md),
Google, or Apple). See [transport security](docs/device-transport-security.md)
for proxy setup and device enrollment. SQLite is the zero-operations store;
PostgreSQL implements the same Store API for larger deployments.

The Controller requires a database for durable device bindings. Use
`matrix store-copy --source postgresql://… --destination sqlite:///…` for a
fail-closed production migration into a new SQLite file.

### 3. Enroll a Machine

To add another Linux or macOS host, build the target-platform bootstrap with
<code>just build-machine-bootstrap</code>. Create a one-time enrollment code in
Matrix, then run the generated command on that Machine:

```sh
matrix register https://matrix.example --background
```

The token is entered through a masked prompt and never needs to appear in shell
history. See [Machine operations](docs/machine-operations.md) for installation,
identity verification, background services, and multi-Service isolation.

## Supported agents

Every agent is an independently versioned, signed Provider Plugin. Install it
only on the Machines that should run it; sessions stay pinned to the exact
installed release.

| Agent                    | Vendor    | Runs with                                              | Local + Remote execution |
| ------------------------ | --------- | ------------------------------------------------------ | :----------------------: |
| Codex                    | OpenAI    | Your standard OpenAI account and configuration         | ✓                        |
| Claude Code              | Anthropic | Your standard Anthropic account and configuration      | ✓                        |
| Antigravity              | Google    | The official CLI with a personal Google account¹       | Local                    |
| Grok Build               | xAI       | The official agent with standard xAI authentication    | Local                    |
| Codex · DeepSeek         | DeepSeek  | Codex in an isolated DeepSeek runtime                  | Local                    |
| Claude Code · DeepSeek   | DeepSeek  | Claude Code in an isolated DeepSeek runtime            | Local                    |
| DeepSeek Harness         | DeepSeek  | DeepSeek's native agent harness                        | Local                    |
| Your Plugin              | You       | Any ACP agent packaged as a `.cowboy-plugin`           | Opt-in                   |

<sub>¹ Antigravity in Matrix is not a Google-supported configuration.</sub>

## Architecture

<p align="center">
  <img src="docs/architecture/multi-machine.svg" alt="Desktop and Mobile clients connect to a self-hosted Matrix Hub, which persists authoritative state and routes work to three Machine-owned runtimes" width="1100">
</p>

| Boundary              | Owns                                                                 | Does not own                                      |
| --------------------- | -------------------------------------------------------------------- | ------------------------------------------------- |
| **Desktop / Mobile**  | Input, navigation, rendering, and reconnect                           | Worker lifetime or authoritative session state    |
| **Self-hosted Hub**   | Sequence, persistence, routing, permissions, snapshots, and fan-out   | Worktrees, Provider processes, or Machine secrets |
| **Enrolled Machine**  | Identity, worktrees, detached ACP workers, and installed generations  | Global ordering or cross-client presentation      |
| **Plugin generation** | Exact Provider runtime, typed UI, components, and capability contract | Ambient browser or host capabilities              |

Remote Machines initiate authenticated outbound WebSocket connections, so a
development host needs no public inbound listener. A local Machine can use UDS.
Every session records its Machine and exact Provider generation; fencing,
snapshots, replay, and idempotent commands make reconnect and rolling updates
explicit rather than silently moving or replacing active work.

Read the [architecture overview](docs/architecture/00-overview.md) for the
component map and end-to-end request flow.

### Local and remote execution

Choose a **Project**, grouped by Machine and directory, then an installed AI
such as **Codex · Machine 01** or **Claude Code · Machine 01**. Matrix determines
Local or Remote from the AI runtime and project locations.

Codex and Claude Code each use one Provider Plugin for both modes. In Local
mode, the AI runtime and project share a Machine. In Remote mode, the Agent
runtime, model connection, authentication, and private conversation state stay
on the runtime Machine; files, shell commands, and task processes run on the
project Machine. For example, an AI on Machine 01 can work on a repository on
Machine 02 without installing another AI Provider on Machine 02.

Matrix owns the target binding, transport, reconnect, cancellation, and target
worktree. Each Provider Plugin adapts its native tools to that environment.
Code, Review, Git, and uploads follow the same bound target. If the target is
unavailable, the session never silently switches execution to the runtime
Machine. Other Providers require explicit remote-execution support.

See [Native execution environments](docs/execution-environments.md) for the
ownership, compatibility, and recovery contracts.

## Product surfaces

### Desktop — keyboard first

Dense session navigation, split workspaces, visible tool output, and
keyboard/Vim control for sustained engineering work.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="site/assets/matrix-desktop-surface-dark-v3.webp">
    <img src="site/assets/matrix-desktop-surface-light-v2.webp" alt="Abstract Matrix Desktop workspace with a session rail, prompt editor, and live Agent timeline" width="1100">
  </picture>
</p>

### Mobile — touch first

Touch-first session control, Agent follow-up, and code review reconnect to the
same durable worker.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="site/assets/matrix-mobile-dark-v3.webp">
    <img src="site/assets/matrix-mobile-light-v2.webp" alt="Abstract Matrix Mobile surfaces for sessions, Agent work, and code review" width="960">
  </picture>
</p>

Both clients observe the same server-authoritative model without forcing a
desktop IDE into a stretched mobile layout—or a mobile workflow into desktop
chrome.

### Themes and appearance

**Matrix Dark** and **Matrix Light** ship as the defaults—tuned for all-day reading
and coding comfort with obsidian-pine and eucalyptus-porcelain surfaces and calm
phosphor jade accents. Switch anytime in **Settings → Appearance** to **Lilac
Garden** or 13 community IDE theme families (Everforest, One, GitHub, Tokyo Night,
Catppuccin, Rosé Pine, Gruvbox, Nord, Dracula, Solarized, Kanagawa, Ayu, and
Vitesse). See [brand assets and icons](docs/branding-and-app-icons.md) and
[colour system and themes](docs/design/color-system.md).

<p align="center"><img src="site/assets/matrix-themes-preview.svg" width="760" alt="Preview of Matrix Dark, Matrix Light, Lilac Garden, Everforest, Tokyo Night, and Catppuccin themes"></p>

## Plugin ecosystem

A **Plugin** is Matrix's only discoverable, installable, upgradable, rollback,
and uninstall unit. Publishing makes an immutable release available; it never
silently installs or activates that release on a Machine.

```text
source → signed .cowboy-plugin → Catalog → stage + probe → atomic activation → pinned sessions
```

| Kind                | First-party Plugins                                                                                  |
| ------------------- | ---------------------------------------------------------------------------------------------------- |
| Agent Provider      | Codex, Claude Code, Antigravity, Grok Build, Codex · DeepSeek, Claude Code · DeepSeek, DeepSeek Harness |
| Code intelligence   | Zed — process-isolated symbols, hover, definitions, and references                                    |
| Agent calls         | Review — read-only code and design reviews by another agent family                                    |
| Memory              | [Zion](https://github.com/dravengarden/zion) — shared, evidence-backed long-term memory across sessions                                     |
| Workspace extension | GitHub — pull requests, issues, and Actions through the Machine's GitHub CLI session                  |
| Machine browser     | Machine browser — owner-operated Chromium for account sign-in, isolated per account                   |
| Authentication      | [Better Auth](examples/authentication/better-auth/README.md), Passkeys, Password, Google, Apple — signed data-only local and OIDC sign-in ([overview](examples/authentication/README.md)) |
| Telemetry           | Local Clio observability by default; optional signed OTLP export plugins ([contract](docs/telemetry-plugins.md)) |

Browse every Plugin, with live versions, on the [website](https://dravengarden.github.io/matrix/#ecosystem).

The extension boundary is deliberately narrow:

- package identity binds the manifest, payload, contract fingerprint, runtime
  artifacts, and publisher signature;
- each Machine stages and probes a complete generation before activation;
- failure leaves the previous generation active, while old and new generations
  can drain side by side;
- sessions stay pinned to their exact Provider and authentication generations;
- Provider UI is typed, data-only IR rendered by Matrix—Plugins cannot inject
  arbitrary JavaScript, HTML, CSS, or DOM access.

Start with [Installable Plugin packages](docs/plugin-packages.md), then read
[Plugins and shared components](docs/plugin-components.md) and the normative
[Living Specs](specs/README.md).

## Safety and ownership

| Invariant                       | Matrix's contract                                                                  |
| ------------------------------- | ---------------------------------------------------------------------------------- |
| **Self-hosted state**           | The Hub and SQLite/PostgreSQL data stay on infrastructure you control.              |
| **Outbound Machine transport**  | Remote Machines dial the Hub; development hosts do not expose a public listener.    |
| **Machine-bound identity**      | The Ed25519 private key remains mode 0600 on its Machine.                            |
| **Bounded enrollment**          | Codes are single-use, expire after 15 minutes, and are stored only by digest.        |
| **Scoped credentials**          | Service credentials reach only compatible, installed Machine generations.           |
| **Fail-closed activation**      | Signature, digest, schema, package, and platform mismatches cannot replace active bytes. |
| **Modular authentication**      | Signed data-only Authentication Plugins (Better Auth, Passkeys, Password, Google, Apple, or any conforming OIDC IdP) keep client secrets and account mappings in private server config. |
| **Data-only Plugin UI**         | Plugin surfaces have no ambient DOM, filesystem, process, network, clock, or randomness access. |

The detailed contracts live in [Living Specs](specs/README.md) and
[operations](docs/architecture/11-operations.md).

## Development

Run project commands inside the pinned Nix shell:

```sh
nix develop
just install
just check
```

<code>just check</code> covers formatting, Clippy, dependency policy, Rust
tests, Web typechecking/lint/tests, Plugin conformance, site tests, and release
builds. For local HMR, run <code>just dev</code> and
<code>just dev-web</code> in separate terminals.

`just test-postgres` runs the ignored PostgreSQL contracts and is included in
`just check`. It uses the pinned Nix PostgreSQL executable, not an existing
database service, and gives each test a fresh database in a private temporary
cluster with only a Unix socket. Inherited PostgreSQL connection settings and
test URLs are ignored. The fixture is removed on success or failure after the
server stops; failed shutdown retains it and fails the gate. Run it as a
non-root user. Plain `cargo test` still skips this separate group.

<details>
<summary><strong>Repository layout</strong></summary>

| Path                               | Responsibility                                                         |
| ---------------------------------- | ---------------------------------------------------------------------- |
| <code>src/</code>                  | Core Rust library: ACP runtime, Machine transport, Plugin activation   |
| <code>components/</code>           | Rust Hub, store, Machine, and wire crates; versioned Plugin, Provider, state, and UI packages |
| <code>web/</code>                  | React Desktop, Mobile, Agent, Code, setup, and admin surfaces          |
| <code>plugins/</code>              | First-party Agent Provider, code-intelligence, and extension Plugins   |
| <code>apps/native-shell/</code>    | Tauri desktop and mobile product shell                                 |
| <code>apps/macos-installer/</code> | Native macOS menu-bar installer and Machine manager                    |
| <code>site/</code>                 | Public product website and privacy-safe artwork                        |
| <code>docs/</code>                 | Architecture, product contracts, deployment, and operations            |

</details>

Keep deployed SQL baselines immutable; add a migration instead of editing one
that has shipped. Significant Provider or architecture changes must preserve
the contracts in [Living Specs](specs/README.md).

## Documentation

| Start here                                                | Covers                                                           |
| --------------------------------------------------------- | ---------------------------------------------------------------- |
| [Living Specs](specs/README.md)                          | Canonical product and architecture requirements                  |
| [Documentation index](docs/INDEX.md)                      | Guides, architecture explanations, and operational evidence     |
| [Architecture overview](docs/architecture/00-overview.md) | Hub, Machines, workers, storage, and clients                     |
| [Machine operations](docs/machine-operations.md)          | Enrollment, identity, services, and Provider installation        |
| [Plugin packages](docs/plugin-packages.md)                | Package, typed UI, runtime, authentication, and release contract |
| [Authentication plugins](docs/architecture/17-authentication-plugins.md) | Signed local Password, Passkey, and OIDC providers ([examples](examples/authentication/README.md), [Better Auth](examples/authentication/better-auth/README.md)) |
| [Code review](docs/architecture/13-code-review.md)        | Worktree, Git, file, diff, and language-intelligence data plane  |
| [Build and deploy](docs/architecture/10-deploy-build.md)  | Pinned builds and component-scoped releases                      |

## Project status

Matrix is built in public and remains pre-stable. The architecture and test
suite are substantial, but packaging, compatibility guarantees, and upgrade
policy are still converging toward 1.0. Use it from source today; pin the commit
you deploy and read the repository history before upgrading.

## Contributing

Issues and pull requests are welcome. Read [CONTRIBUTING.md](CONTRIBUTING.md)
for environment setup, project contracts, verification expectations, and the
information to include with a change.

- Use [GitHub Issues](https://github.com/dravengarden/matrix/issues) for
  reproducible bugs and focused feature proposals.
- Run <code>just check</code> before requesting review.
- Include screenshots for visual changes and regression coverage for behavior
  changes.

## License

Matrix is available under the [MIT License](LICENSE).
