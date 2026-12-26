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
