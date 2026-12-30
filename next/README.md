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

## Files outside this directory

`main` also builds the old Matrix, so its sources outside `next/` stay as the old
one needs them. The new Matrix needs some of them in another form: its Claude
package without repeats, the worker, the Machine, the page and their tests.
These changes are in `overlay/`, and only `tools/overlay` puts them together.

- `next/tools/overlay tree DIR` makes a worktree with all of them. Build the page,
  the adapter, the Machine, the worker and the Provider packages there, and run the
  page comparison and the browser tests there. Paths and commands of the other
  documents mean such a worktree. Its commit depends only on the commit it is made
  from, so a release names that one. A plain checkout is enough for `next/` itself.
- Edit there as usual, then `next/tools/overlay record DIR` in the checkout takes the
  edits back, `next/` included.
- `just gate` tells when a change of the old Matrix no longer fits the series.
- Merging `main` into an older branch of the new Matrix removes these changes from
  its files. Go on in a worktree of the overlay instead, never on that merge alone.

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
