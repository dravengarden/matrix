# Pack host

One host serves one actor at a time. The native caller supplies a reviewed
bundle, grants, trusted replay cases and an input from its ledger. The caller
still owns authentication, commit, effect limits and dispatch. No process here
executes a proposed effect.

## Interface

- Call `Runtime::pinned().await?` in the trusted Nix shell. Its PATH supplies
  workerd 2026-12-17 and esbuild 0.27.2. Both children start with an empty
  environment. The worker listens on an inherited private Unix socket with
  outbound access disabled.
- `Runtime::with_rights` takes a map from effect kind to its allowed
  `EffectClass`. An empty map grants nothing. A Pack cannot change these
  grants, even on replacement.
- `Pack::source` is one self-contained TypeScript or bundled ESM module.
  Export a synchronous `turn(input, modules)` returning a Proposal and
  optionally a synchronous `health()` returning true. Build and typecheck
  dependencies before admission. The host only strips types and runs the
  module. The second argument is a fresh map from lowercase SHA-256 hex
  to compiled WebAssembly modules. Instantiate with fresh memory per turn.
  All Wasm bytes in `Pack::modules` must match their keys.
- `Host::start(runtime, limits, pack, &samples).await?` checks health and
  replays 1–32 samples. Each is input JSON and the exact compact response
  bytes, including field order. Use trusted synthetic cases. No replay
  result goes to the ledger. Keep turn functions pure. The worker can
  serve successive inputs in the same isolate.
- `host.turn(&bytes).await?` validates the input and returns a generated
  `actor_contract::Proposal`. Both directions use the generated descriptor
  for bounds and the generated Rust decoder for shape and duplicate fields.
  A malformed bounded answer is available via
  `error.downcast_ref::<pack_host::Rejected>()`. Preserve it with the input.
  Diagnostic values may contain private data. Keep the original input on
  every failure, including transport errors with no usable answer.
- `host.switch(pack, &samples).await?` prepares a candidate beside the
  current worker. Exclusive access places publication between inputs.
  A failure preserves both slots. `host.rollback().await?` prepares the
  last accepted bundle again using its own cases. Slots are in memory.
  Persist accepted releases outside this crate for process restarts.
- Cancellation, timeout and transport failure during an exchange stop
  the child. `host.restart().await?` checks the current bundle again.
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
