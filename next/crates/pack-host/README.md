# Pack host

One host serves one actor at a time. The native caller supplies a reviewed
bundle, grants, trusted replay cases and an input from its ledger. The caller
still owns authentication, commit, effect limits and dispatch. No process here
executes a proposed effect.

## Plugin admission

Use `Catalog` for all plugins, including built-ins. Stage one flat directory
with the generated `manifest.json` (contract version `1`), a self-contained
`index.ts` or `index.js`, and optional `<sha256>.wasm` files. An external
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
   after waiting for the actor. A pinned plugin refuses replacement and
   removal. Other plugins keep running while a candidate is checked.
4. To restore a prior release, reinstall its retained directory with its
   approved digest, current grants and trusted replay cases. To remove,
   call `Catalog::remove(id, current_digest)`.

The native ledger owns accepted items, their full text and the attempts
table. Only that table establishes what was sent. Keep state opaque.
A proposal cannot confirm delivery, and a failure or removal cannot
settle, resend or delete an item. Read the visible outcome from native
storage even if no plugin can be pinned or its state cannot be decoded.

## Native turns

Pass a plugin ID, a declared actor name, the stable instance key used by
the ledger, a priority and a native `TurnHost` bound to one operation.
Share one catalog across callers. Use a globally unique key independent
of plugin version. Each key admits one turn and up to 128 waiters.
Foreground precedes background, with FIFO order within each priority.
A full queue or busy isolate leaves the accepted input with the caller.

`prepare` authenticates the operation and checks its receipt and the
pinned digest before reading a snapshot. Return `None` only for an
already committed operation. The generated contract checks the input
and proposal. Native `Ledger::commit` must recheck authority, input
identity, source position and revision and persist the entire turn
atomically. Only a fresh commit calls `after_commit`. Cancellation once
commit is queued leaves the pin and lane with that task through publication.
Read the original receipt after an uncertain result.

## Execution interface

- Call `Runtime::pinned().await?` in the trusted Nix shell. Its PATH supplies
  workerd 2026-12-17 and esbuild 0.27.2. Both children start with an empty
  environment. The isolate listens on an inherited private Unix socket with
  outbound access disabled.
- `Runtime::with_rights` takes a map from effect kind to its allowed
  `EffectClass`. An empty map grants nothing. A Pack cannot change these
  grants, even on replacement.
- The entry file is one self-contained TypeScript or bundled ESM module.
  Export a synchronous `turn(input, modules)` returning a Proposal and
  optionally a synchronous `health()` returning true. Build and typecheck
  dependencies before admission. The host only strips types and runs the
  module. The second argument is a fresh map from lowercase SHA-256 hex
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
- Cancellation, timeout and transport failure during an exchange stop
  the child. `pin.restart().await?` checks the current bundle again.
  It never retries a live input.

Default limits are 2 seconds per exchange, 1 MiB per input or answer and
128 MiB of isolate memory. Hard ceilings are 10 seconds, 1 MiB and 3584 MiB.
Preparation has a 15-second deadline. At most 32 Wasm modules fit within
16 MiB of combined source and module bytes. The same byte limit applies
to transformed JavaScript. Memory limits on the isolate do not bound the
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
