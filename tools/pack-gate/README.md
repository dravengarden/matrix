# Test an unsigned Pack

From the root in `nix develop`, run `just install` and `bash contract/install.sh` once.
Edit [the example rule](../../actors/pack-example/rules.ts) and run
`just pack-gate actors/pack-example`. The default directory is the example.
The gate runs trusted checkout code in Bun, including the bundled worker.
Use only synthetic or scrubbed fixtures. The JSON result identifies the local
v1 artifact under `target/pack-gate`, the descriptor and the stored sample file.
It grants no release authority. Run `bun test ./tools/pack-gate/gate.test.ts`
when changing the gate itself.

Each `actors/<name>` supplies `actor.toml`, `worker.ts`, rules, a T1 contract
and its committed generator outputs. This slice accepts only `read` and
no inbound messages. Production source gets the T1 compiler settings with
exact optional properties enabled. Bun tests use the repository tools types.
The SDK fake host records proposed work in memory. The read-only worker
replay allows state and events only, supplies `nowMs` on each turn and
requires both a successful response and refusal of an invalid command.

Pass a second file argument to replace `tests/stored.json`. Supply all four
descriptor pins and decoded business bodies. Queued, parked, wake and report
bodies are commands, and open effects use the effects entry. A parked command
that neither identical reader understands is reported by index. Other bad
rows fail. This compares only the supplied sample. Exact equality excludes
contract changes even if every sampled row happens to fit.

## What the host still needs for T2

The Controller still pins artifact bytes. Before opening supervisor updates,
ship the T1 readers, generated supervisor contract and Rust checks before
commit. Pin the contract and capability ceiling per component. A separate
signer must rebuild from the gated commit. Rust must verify the artifact,
component, contract and increasing release number against the release key,
enforce rollback floors and check rights again. Keep other Packs pinned.

Run health and fixed transitions in the isolated candidate worker. Recheck
the active digest at switch time. Equal contracts allow in-flight turns to
finish without migration. Persist the selected release and keep the previous
host's baseline artifact, configuration and record outside pruning. Restore
that baseline if the older host cannot accept the selection. Change the
supervisor cache generation on every switch and rollback, bound its requested
next check in Rust, and recheck facts before notifying. Prove twenty switches,
five rollbacks under load and previous-host startup on a test Home.
