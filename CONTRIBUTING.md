# Contributing to Matrix

Thanks for helping improve Matrix. Focused bug fixes, documentation repairs,
Provider work, tests, and thoughtful product proposals are welcome.

## Before you start

- Search [existing issues](https://github.com/dravengarden/matrix/issues) before
  opening a duplicate.
- Open an issue before a large architectural change, new persistence model, or
  Provider-platform contract change so the direction can be agreed first.
- Keep a pull request focused on one behavior or design goal.

## Development environment

Matrix uses a pinned Nix development shell for Rust, Bun, Node, and project
tools.

```sh
git clone https://github.com/dravengarden/matrix.git
cd matrix
nix develop
just install
```

Build everything:

```sh
just build
```

For frontend HMR, run the Controller and Vite server in separate terminals:

```sh
just dev
just dev-web
```

## Repository layout

| Path | Responsibility |
| --- | --- |
| `src/` | Core Rust library: ACP runtime, Machine transport, Plugin activation |
| `components/` | Rust Hub, store, Machine, and wire crates; versioned Plugin, Provider, state, and UI packages |
| `web/` | React Desktop, Mobile, Agent, Code, setup, and admin surfaces |
| `plugins/` | First-party Agent Provider, code-intelligence, and extension Plugins |
| `apps/native-shell/` | Tauri desktop and mobile product shell |
| `apps/macos-installer/` | Native macOS menu-bar installer and Machine manager |
| `site/` | Public website: text in `copy.ts`, designs in `directions/`, screenshots from `capture/` |
| `docs/` | Architecture, product contracts, deployment, and operations |

## Project contracts

Please preserve these boundaries when making changes:

- Matrix is Provider-agnostic. New Provider behavior belongs in versioned Plugin
  contracts rather than Provider-ID branches in the product shell.
- Plugin UI is typed, data-only IR. It cannot inject arbitrary JavaScript, HTML,
  CSS, or DOM behavior.
- Desktop and Mobile share domain state but intentionally keep separate,
  input-appropriate interaction models.
- A Machine owns its worktrees and detached workers; client and Controller
  lifetimes must not become worker lifetimes.
- Consolidated PostgreSQL and SQLite migration baselines are immutable after
  release. Add a new migration instead of editing a shipped file.
- Public documentation and artwork must not contain private machine names, local
  paths, credentials, tokens, internal endpoints, or deployment details.

The normative Provider and platform contracts are in the
[Living Specs](specs/README.md). Use the `spec` skill for scoped changes under
`specs/changes/`; keep `docs/` for guides, runbooks, explanations and evidence.
The implementation map starts at
[docs/architecture/00-overview.md](docs/architecture/00-overview.md).

## Verification

Run the complete gate from the repository root inside <code>nix develop</code>:

```sh
just check
```

The gate covers formatting, Clippy, dependency policy, Rust tests, Web
typechecking/lint/tests, Plugin conformance, the product website, and release
builds. A smaller test is useful while iterating, but it does not replace the
complete gate before review.

`just test-postgres` runs the ignored PostgreSQL contracts and is included in
`just check`. It uses the pinned Nix PostgreSQL executable, not an existing
database service, and gives each test a fresh database in a private temporary
cluster with only a Unix socket. Inherited PostgreSQL connection settings and
test URLs are ignored. The fixture is removed on success or failure after the
server stops; failed shutdown retains it and fails the gate. Run it as a non-root
user. Plain `cargo test` skips this separate group.

Add regression coverage for behavior changes. For visual work, include
screenshots for the affected Desktop and/or Mobile surface and verify both light
and dark themes when relevant.

## Pull requests

A useful pull request includes:

- a concise problem statement and the intended behavior;
- the implementation and important tradeoffs;
- tests or other deterministic verification;
- screenshots for user-visible changes;
- migration, compatibility, and rollback notes when the change affects stored
  state, Plugins, Machines, or deployment.

Use clear English for source, documentation, identifiers, and commit messages.
Avoid unrelated cleanup in the same change.

## License

By contributing, you agree that your contributions are licensed under Matrix's
[MIT License](LICENSE).
