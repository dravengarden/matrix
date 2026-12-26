# Write and test a rule

Start in [pack-example](pack-example). From the repository root, run
`nix develop`, then `just check-actors actors/pack-example`. The first run
installs the pinned TypeScript tools. Later runs reuse them.

1. Read [rules.ts](pack-example/rules.ts). A turn gets the current state
   and facts from the host. Build the next state with the generated
   constructors. Return `Refusal` when a value is out of range. Keep time,
   randomness and I/O out of the rule.
2. Add a case to [tests/rules.test.ts](pack-example/tests/rules.test.ts).
   For example, decode a state with count 99 and check that one step
   returns 100. The next step must refuse. Keep the worker thin.
3. If a turn changes, update [tests/replay.json](pack-example/tests/replay.json)
   with its input, time and expected state and events. Include both a
   success and an invalid input. Use synthetic data.
4. Run the same command. It checks types, lint, tests, generated files,
   [stored samples](pack-example/tests/stored.json), health and replay.
   The last JSON line gives the unsigned artifact path and digest.
   Nothing is deployed.

For a new Pack, copy the example directory and align the directory name,
`actor.toml`, actor prefix and sample IDs. For a new contract, edit
`contract.tsp` and run `bun contract/build.ts actors/<name>`.
Commit the generated TypeScript and descriptor. Changing a published
contract needs a compatibility review. Never replace stored pins to make
a check pass.

Run `just check-actors` for the generator, SDK, gate and every Pack.
See [gate details](../tools/pack-gate/README.md) for the four pinned v1 Packs.

## Apple silicon and Linux

Use a fresh Git checkout on each system. From its root, check one actor
with a single command. The Apple silicon shell reads the root nixpkgs,
Bun and Node pins directly. It needs no release inputs, Cargo metadata,
Rust toolchain or private SDK.

```sh
# Apple silicon
nix develop ./actors -c bash -c 'bash actors/dev.sh actors/pack-example > mac.json'
# Linux
nix develop -c bash -c 'bash actors/dev.sh actors/pack-example > linux.json'
```

Replace the example directory with the actor you changed. An optional
second argument selects another scrubbed stored-row sample. The first run
needs the public package registry or a populated cache. Use checkout-local
dependencies. Bash and GNU utilities come from the shell, including
`mapfile -d`, `timeout`, `sha256sum` and GNU sed. The driver resolves the
physical checkout path, fixes the locale and uses UTC. Match import case
exactly even on a case-insensitive volume.

Both commands run the shared strict compiler and typed lint, selected tests,
generated-file check, stored-row preflight, bundle, health check and replay.
Stored rows test reader compatibility. The recorded commands, clock and
expected state and events come from `tests/replay.json`. The driver replays
the unsigned artifact again to capture every response, including refusals.
The inner redirect keeps the Linux shell banner out of the receipt.
Keep receipts outside the checkout
or remove the local receipts after comparison.

On the same commit with identical fixtures, require both commands to exit
zero. Bring the two receipts together and run `cmp linux.json mac.json`.
The receipts include SHA-256 of the artifact bytes, contract, stored sample
and replay inputs, plus ordered HTTP statuses and body hashes starting with
health. Equal receipts and successful replay establish equality for those
cases, including resulting state after each accepted turn. Refused turns
leave the harness state untouched. Inspect the artifact at the receipt's
`file` path on each system if the digests differ. This exercises trusted
code in Bun. Host admission, other actors and the full Linux gate remain
separate.

For Web work, use `nix develop ./actors` on Apple silicon, then `just install`
at the root and `cd web && bun run typecheck && bun run lint && bun run test`.
Use `just dev-web` from the root for Vite. Live API flows need a separate
running service.
