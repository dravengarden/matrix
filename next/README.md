# New service workspace

Run commands in this directory inside the repository's pinned development
shell. On a shared builder, submit the command through its build queue.
From the repository root the command is `nix develop -c just --justfile next/justfile gate`.
The gate also replays session stories against Wasm. If the shell lacks
`wasm32-unknown-unknown`, set `WASM_TOOLCHAIN` to a Rust toolchain directory
with that target and Clippy.


- `just gate` checks isolation before compiling, verifies generated files,
  runs strict TypeScript and Rust lint, builds the workspace and runs the tests.
  It fails above ten minutes. The first run restores locked npm dependencies
  with lifecycle scripts disabled.
  After isolation, Rust runs alongside the contract and Pack checks. Nextest
  runs up to eight Rust tests at once without retries. Cargo runs doctests
  separately. When available, sccache shares native objects across builds
  in the user cache under `next-c` using a socket private to each run.
- `just measure` uses a disposable copy under `target/`. It times a fresh
  Rust build and test, adds one line to the contract crate and repeats.
  The second pass must take at most two minutes. Compiler caches stay enabled.
- `just generate` updates the checked-in TypeScript, Rust and descriptor
  from `contract/contract.tsp`. The generator and strict JSON reader originated
  at `68e580ad7ad79c634f211474a3e522253b27a265`. The compiler settings and
  typed lint rules come from the same revision's actor checks.
- `default.nix` exposes the independent Rust build for a supplied
  `rustPlatform` and `lib`. Nothing here installs or starts the service.
  Follow the [Machine update runbook](machine-update.md) before changing the Machine program.

## Contract

Rust crates use `actor-contract` from workspace dependencies. The two public
traits are in `contract/src/lib.rs`. Use `actor_contract::decode` on wire bytes.
TypeScript imports the `T_*` types and `decode*` functions from
`contract/contract.generated.ts`. Parse untrusted text first with
`strictJson(text, 1048576, 32)`. Retain rejected input for inspection.
Treat rejection details as private input.

The 1 MiB wire limit includes JSON escaping. In compact UTF-8 JSON the
106,496 state scalars and 65,536 payload scalars cost at most 1,032,192
bytes together, even if every scalar needs a six-byte escape. This leaves
16 KiB for the fixed envelope and bounded IDs. A session text of at most
8,192 scalars fits inside the payload even after the inner JSON encoding.
Only the native side may supply an event or effect result. An outgoing
message carries a plain message.

The envelope carries opaque state and payload strings. Each actor owns their
schema and validates them before use. A proposal becomes actionable only
after its entire turn commits. A requested effect class grants no rights.
The host must enforce its own rights and retry limits. A Pack can send
messages and request timers. Native code supplies timer firings, events and
effect results. Treat message payloads as untrusted even if they resemble
a receipt.

The ledger must retain the accepted text and derive its visible status from
attempts independently of Pack state. On startup compare the generation
against a witness outside the database. A mismatch must mark every unsettled
attempt unknown and stop dispatch until a person reviews it.

After a lost start or write response, use lookup with the original attempt
ID. Never issue another create for that attempt. While the Machine may hold
the text, show the unknown status and a link to the original, with no local
resend action. These are implementation requirements for the ledger,
service and link crates. The skeleton defines their boundaries only.

The isolation check reads Cargo metadata and scans tracked and unignored
source paths in both directions. Use literal imports and includes. This
check does not sandbox arbitrary build scripts.
One outside crate is allowed, by name and folder: `components/config`, the
configuration framework that the old system uses too (owner, 31 December 2026).

## Interface and timing preview

The normal gate and measurement keep their existing limits. Leave the
preview out of the normal gate until the first real session is confirmed.
At that point review any drift since this initial snapshot before enabling it.

- `just check-interfaces` compares the workspace with `interfaces.txt`.
  It uses the pinned nightly rustdoc JSON and cargo-public-api from the
  pinned Nix package set, offline. It checks all workspace libraries with
  all features on the build platform, including re-exports and derived
  implementations, excluding blanket implementations. Binary command lines
  and constant values are outside this comparison. Each `contract.tsp` is
  compared as parsed types, including field bounds and optionality.
- Keep new behavior in Packs or Wasm. For a necessary interface change,
  run `just record-interfaces`, inspect the diff and commit the list with
  the changed source. Include a nonblank Git trailer such as
  `Interface-Reason: Preserve the worker position during replay`.
  The check reads first-parent history, so a merge changing the list needs
  that trailer too. An uncommitted list or a later explanation fails.
- `just preview-stability [crate]` runs the full gate and interface check
  with a combined 30-second limit, then measures one crate (default
  `actor-contract`) in a disposable copy. After warming that crate it adds
  one test line and limits the rebuild plus tests to five seconds. The
  initial warmup is outside both budgets. Run for each affected crate.
  `python3 -B tools/stability_probe.py` exercises both generators on a
  disposable fixture after setup.

### Returning to a service without calls, steering, uploads or Antigravity

Stop the service and keep it stopped. Run the current binary with
`service --check-call-rollback LEDGER_DIRECTORY` before replacing it.
Any error blocks the switch. If the check names parents, run the current
version until their notices drain, then stop and check again. An older
reader cannot dispatch these prompts. Notices still owed outside the parent
queue remain on disk until the current version returns.

The check also names children that still run, since the older version never
reports their end to the parent. Let them end first. It names sessions with a
waiting picture or long prompt too. Withdraw it, or let a long prompt without
a picture or file be delivered.

There is no way back for a ledger from the first of these moments:

- a prompt with a picture or file is handed to a Machine
- an addition to a running turn is handed to a Machine, or given up before
- a checkout is confirmed for an Antigravity start

The outcome does not matter, and neither do later turns. The older version
cannot read these records and can close the Machine's line for all its
sessions. The check then always refuses and names the sessions. The only way
is forward to a corrected new version.

### Returning to a service without the Machine switches and the supervisor

Nothing has to be undone by hand. The choices lie in `service_about_layout`
under keys of their own, which an older service ignores. `service.py back`
takes `maintenance` and `supervisor` out of the settings when they were put
there by `service.py on`. In a manual return remove both keys, also when they
are `false`. What remains until the newer service runs again:

- The choices are kept and have no effect. An idle session gives its place to a
  waiting message at once, whatever "Free idle workers" says.
- A waiting notice of a used-up limit stays where it is, as
  `push-limit:HASH:DEVICE`. It holds up no other. The newer service deletes it
  at its start if its device or session is gone or it is older than an hour.
- A session that the older service deletes for good leaves two kinds of rows:
  `supervised:SESSION`, and its ID in the `push-limit:` rows above. Both hold
  its reserved ID and nothing of its content. The first one stays and has no
  effect, since the ID is never used again.

### Returning to a service without the choice "owner-started only"

A person can close an account for sessions that an agent or an automation
starts. A service from before this choice opens the same ledger and ignores
it: **agents can start sessions with a closed account again.** The choice is
kept and counts again once the current version returns.

Where an account is closed, hold these before the older version starts:

- take `agent_create` and `agent_calls` out of the service settings
- pause the automations of that account, or take out `settings_automations`
- stop each session that an agent made and that still waits for its place

The older version would start the last ones by itself. Sessions that run
already, and those that a person starts, are not affected.

## Development measurements

Run `nix develop -c just --justfile next/justfile dev-speed` from the
repository root with the same Wasm toolchain and runtime as the gate.
Add `--web /path/to/prebuilt/shell` for the installed page and
`--cold-crates` for a separate empty target per crate. The latter is slow.
Each JSON line reports seconds, initial one-minute system load, the largest
child's peak RSS in KiB on Linux and Cargo's local rebuilds. Caches outside
the disposable workspace remain warm. Check, build and test run in order,
so later steps can reuse earlier work.

The workspace runs first without edits, then unchanged, then after adding
a unit test to each crate in turn. Nextest builds the workspace and runs the
edited package's tests. The optional cold pass uses Cargo for each package
in isolation. Browser timings distinguish the small web client from assembly
of the installed page with the supplied shell. Run the normal gate for
release evidence.
