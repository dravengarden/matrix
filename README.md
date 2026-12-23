<p align="right">
  <strong>English</strong> · <a href="README.zh-CN.md">简体中文</a>
</p>

<p align="center">
  <img src="site/assets/matrix-readme-mark.svg" width="99" height="90" alt="">
</p>

<h1 align="center">Matrix</h1>

<p align="center">
  <strong>Your own agent factory.</strong><br>
  Run a team of coding agents on your own machines, and steer it from desktop or phone.
</p>

<p align="center">
  <a href="https://dravengarden.github.io/matrix/">Website</a>
  · <a href="#quick-start">Quick start</a>
  · <a href="docs/INDEX.md">Documentation</a>
  · <a href="LICENSE">MIT License</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="site/assets/shots/desktop-team-dark.webp">
  <img src="site/assets/shots/desktop-team-light.webp" alt="Matrix on the desktop: sessions of several agents on three machines, and Claude Code asking for permission to push a branch that Codex reviewed">
</picture>

<p align="center"><sub>Example project with invented data.</sub></p>

Matrix is a server you host yourself. It starts coding agents such as Codex and
Claude Code on your Linux and macOS computers, and gives you one place to follow
them, answer them and read their changes.

> [!IMPORTANT]
> Matrix is not at 1.0. You build it from source, there is no stable release,
> and interfaces still change.

## Why a factory

- **Your machines are the floor.** Each one connects out to your server, so it
  needs no open port. In a Git project, every session gets its own worktree.
- **Work goes on without you.** Each session is a separate process on its
  machine. Close the browser or restart the server, and it keeps running.
- **Agents of different vendors do the work.** They can ask each other for a
  read-only review, or hand a task to a new session.
- **Automations start work** on a schedule or by hand. You approve each version
  before it may run. They are off until you switch them on.
- **Queues and approvals are the control desk.** Queue the next task, allow or
  deny a command, and read the diff, at the desk or on the phone.

You do not put a requirement in and get a finished product out. You decide what
starts, what is allowed and what is merged.

## Quick start

You need [Nix](https://nixos.org/download/) with flakes, Git, and Linux or macOS.

1. Build the server and start it with a SQLite database:

   ```sh
   git clone https://github.com/dravengarden/matrix.git
   cd matrix
   nix develop
   just install
   just build

   MATRIX_PUBLIC_ORIGIN=https://matrix.example \
     ./target/release/cowboy-controller serve \
     --database-url "sqlite://$PWD/matrix.sqlite3"
   ```

2. Put an HTTPS proxy on the same computer in front of `127.0.0.1:3333`
   ([transport security](docs/device-transport-security.md)). Open your address
   and enter the setup code from the server log to create your account.

3. Add a machine. Build its commands with `just build-machine-bootstrap`, create
   a one-time code in Matrix, and run this on the machine
   ([machine operations](docs/machine-operations.md)):

   ```sh
   matrix register https://matrix.example --background
   ```

4. Install an agent on the machine. Agents are signed plugins, and there is no
   public download of them yet: build, sign and publish the ones you want to
   your own server ([plugin release](docs/plugin-packages.md#dependency-upgrade-and-release)).

## Supported agents

| Agent | Models from | Can review for others |
| --- | --- | :---: |
| Codex | OpenAI | yes |
| Claude Code | Anthropic | yes |
| Antigravity¹ | Google | yes |
| Grok Build | xAI | |
| DeepSeek Harness, Codex · DeepSeek, Claude Code · DeepSeek | DeepSeek | |
| Matrix Pi | OpenAI, Anthropic, Google, DeepSeek | |
| Your own | any agent that speaks [ACP](https://agentclientprotocol.com/), packed as a plugin | |

<sub>¹ Google does not support the use of Antigravity in Matrix.</sub>

## How it works

One server, written in Rust, keeps the order of events, the queues and the
permissions, and stores them in a database. A small host program on each machine
prepares the worktree and starts the agent. Desktop and phone show the same
state, each with an interface made for it.

State that must survive is moving into actors: an actor takes one message at a
time and saves its new state together with everything it wants to happen next.
Automations already run this way. Sessions are being moved.

The [architecture overview](docs/architecture/00-overview.md) has the full map.

## Status

Matrix is built in public and used from source. Each server has one user. Pin the
commit you deploy, and read the history before you upgrade.

## More

- [Documentation](docs/INDEX.md) and [specifications](specs/README.md)
- [Plugins](docs/plugin-packages.md) and [sign-in methods](examples/authentication/README.md)
- [Contributing](CONTRIBUTING.md) and [issues](https://github.com/dravengarden/matrix/issues)
