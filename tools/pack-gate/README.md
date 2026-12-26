# Offline Pack checks

[Start with a rule and a test](../../actors/README.md). The gate runs
trusted checkout code in Bun, including the bundled worker. Use synthetic
or scrubbed fixtures only. The JSON receipt names a local unsigned v1
artifact under `target/pack-gate`. It grants no release authority.

The compiler and typed lint run once across the SDK, actors, generator and
gate. Config links let Oxlint discover the same TypeScript project from
each source directory. `actors/check.sh` installs the pinned direct tools
outside the Web dependency graph. For the first run allow registry access
or use a populated Bun cache.

- `just check-actors actors/pack-example` checks one manifest Pack. Each
  actor supplies `actor.toml`, `worker.ts`, rules, a contract, committed
  generator outputs and tests. Only read-only manifests without inbound
  messages are accepted. Replay checks state and events against fixed
  turns including a malformed command.
- `just check-actors contracts/actor-sdk-v1/automation` checks one pinned
  Pack. Automation, Swarm, quota holds and session supervision use the same
  bundler. They retain their existing target and must reproduce the
  checked-in bytes and answer health checks. They have no generated
  descriptor or stored-row preflight. The v1 host request type describes
  the caller's obligation and does not validate arbitrary JSON.
- `just check-actors` checks all of these and runs the generator, gate,
  SDK and supervisor replay tests.

For an intentional change to a v1 worker, run `bun tools/pack-gate/pinned.ts
contracts/actor-sdk-v1/swarm` with its Pack directory to refresh the local
artifact. Review the diff and run the check again. Host acceptance is separate.

For a manifest Pack, pass a second file argument to replace
`tests/stored.json`. Supply all four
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
