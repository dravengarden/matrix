# Pack host

One actor instance runs one turn at a time. The native caller supplies a reviewed
bundle, grants, trusted replay cases and an input from its ledger. The caller
still owns authentication, commit, effect limits and dispatch. No process here
executes a proposed effect.

## Plugin admission

Use `Catalog` for all plugins, including built-ins. Stage one flat directory
with the generated `manifest.json` (contract version `1`), a self-contained
`index.js`, and optional `<sha256>.wasm` files. An external
program alone needs only a manifest with no actors and a program identifier.
The native link verifies and launches that program separately. One module
serves all declared actors. A directory is limited to 34 regular files and
16 MiB. Use a trusted staging root with no concurrent changes.

1. `Directory::read` snapshots the files. The lowercase SHA-256 covers
   each name then its contents in sorted UTF-8 name order, each prefixed
   with its byte length as a big-endian u64.
2. Native policy must independently approve the digest and bind the
   grants to that plugin and publisher. `Catalog::install` takes this
   approval, the expected current digest (None to add), a runtime with
   those grants, limits and samples. The manifest must request only granted
   rights. Only requested rights reach the isolate. An external program
   without actors has no local replay cases.
3. Use `Catalog::run` for a native turn. It pins the selected plugin
   after waiting for the actor. Publishing a checked replacement changes
   future pins immediately. Existing turns finish on their pinned version.
   Removal still requires the current version to have no pins.
4. To restore a prior release, reinstall its retained directory with its
   approved digest, current grants and trusted replay cases. To remove,
   call `Catalog::remove(id, current_digest)`.

The native ledger owns accepted items, their full text and the attempts
table. Only that table establishes what was sent. Keep state opaque.
A proposal cannot confirm delivery, and a failure or removal cannot
settle, resend or delete an item. Read the visible outcome from native
storage even if no plugin can be pinned or its state cannot be decoded.

## Native turns

Before accepting a prompt, call `pack_host::check_input` on compact
ActorInput JSON and surface any refusal. The generated contract limits
state to 106,496 Unicode scalars and each payload to 65,536. Together
they leave at least 16 KiB for the envelope even at six bytes per scalar.
A lower `Limits::bytes` caps answers only. Inputs keep the full 1 MiB
so a valid state always leaves room for the next message or stop.

Pass a plugin ID, a declared actor name, the stable instance key used by
the ledger, a priority and a native `TurnHost` bound to one operation.
Share one catalog across callers. Use a globally unique key independent
of plugin version. Each key admits one turn and up to 128 waiters.
Foreground precedes background, with FIFO order within each priority.
Each plugin runs up to two isolates with room for 128 additional
evaluations. A free isolate takes the next waiter. A full actor queue
leaves the accepted input with the caller.

`prepare` authenticates the operation and checks its receipt and the
pinned digest before reading a snapshot. Return `None` only for an
already committed operation. The generated contract checks the input
and proposal. Native `Ledger::commit` must recheck authority, input
identity, source position and revision and persist the entire turn
atomically. Only a fresh commit calls `after_commit`. Once started, the native
task continues through publication even if the caller disconnects.
On evaluation failure the lane and pin stay held through
`TurnHost::set_aside(snapshot, cause, reason, answer)`. The native adapter
checks the revision and records the outcome atomically.

- `Cause::NotEvaluated` leaves the item waiting up to a fixed native
  attempt limit, then held. This includes failure to prepare an isolate.
- `Cause::Failed` includes throws and uncertain exchanges. Hold the input
  with its reason and remove it from automatic processing.
- `Cause::AnswerRefused` also carries the exact bounded answer bytes.
  Store them in the same transaction. An oversized response has no
  usable body and counts as a failed exchange.

Reasons are limited to 1,024 UTF-8 bytes. Restrict both reasons and
answers to people authorized for the session. Block subsequent inputs
when a worker event or effect result is held. A person may re-evaluate
that input after repair. Never resend the prompt. Recover uncommitted
items at startup. Pin and native preparation errors have no snapshot,
so the caller must keep them visible independently of the callback.

## Execution interface

- Call `Runtime::pinned().await?` in the trusted Nix shell. Its PATH supplies
  workerd 2026-12-17, util-linux `setpriv` and Bash. The Linux launcher
  uses one dedicated thread per host to launch all its workers. Linux
  ties the parent-death signal to that thread, so retiring a Tokio thread
  leaves workers running. The launcher checks the parent PID after arming
  the signal and executes workerd with an empty environment. Each isolate
  listens on an inherited private Unix socket with outbound access disabled.
- `Runtime::with_rights` takes a map from effect kind to its allowed
  `EffectClass`. An empty map grants nothing. A Pack cannot change these
  grants, even on replacement. `Runtime::with_targets` takes a set of
  actor IDs. Reserve `message:<actor>` in `requested_rights` for each
  destination. Only requested and granted destinations can receive a
  plain message. No message can report a native attempt outcome.
- The entry file is a self-contained JavaScript ESM module.
  Export a synchronous `turn(input, modules)` returning a Proposal and
  optionally a synchronous `health()` returning true. Typecheck and bundle
  TypeScript before computing the release digest. The host runs those exact
  bytes. The second argument is a fresh map from lowercase SHA-256 hex
  to compiled WebAssembly modules. Instantiate with fresh memory per turn.
  Wasm bytes must match the digests in their filenames.
- `Catalog::install` checks health and
  replays 1–32 samples. Each is input JSON and the exact compact response
  bytes, including field order. Use trusted synthetic cases. No replay
  result goes to the ledger. Keep turn functions pure. Successive inputs
  can share an isolate.
- For evaluation alone, `Catalog::pin(id)` and `pin.turn(actor, &bytes).await?`
  validate the input and return a generated
  `actor_contract::Proposal`. Both directions use the generated Rust decoder
  for bounds, shape and duplicate fields.
  A malformed bounded answer is available via
  `error.downcast_ref::<pack_host::Rejected>()`. Preserve it with the input.
  Diagnostic values may contain private data. Keep the original input on
  every failure, including transport errors with no usable answer.
- A failed installation leaves the active directory in place. Retain
  approved directories and their replay cases outside the process for
  rollback and restarts.
- A timeout or transport failure retires only that child. When a slot
  needs a child, it makes one bounded preparation attempt with health
  and recorded replay before sending a fresh input. An explicit
  `pin.restart().await?` replaces the idle pool when no turn is evaluating.

Default limits are 2 seconds per exchange, 1 MiB per input or answer and
128 MiB per isolate. Hard ceilings are 10 seconds, 1 MiB and 3584 MiB.
Preparation has a 15-second deadline. At most 32 Wasm modules fit within
16 MiB of combined source and module bytes. Memory limits on the isolate do not bound the
entire process. The host assumes trusted tools and reviewed source.

## Rust Wasm fixture

From this crate, with Rust 1.99.1 and its wasm32-unknown-unknown target,
reproduce the 63-byte fixture with

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -O -C strip=symbols tiny.rs -o tests/tiny.wasm
```

The test loads that digest in workerd. It checks twice(21) during replay
and twice(23) on the next input. Running the test needs no Wasm compiler.
