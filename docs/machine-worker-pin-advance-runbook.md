# Advancing the retained worker pin on Workshop — runbook

> Old Matrix only. Use protected `release/old-matrix` at `444e09200a`.
> Activation, publication and convergence are frozen through retirement.
> For new Matrix on main use `next/install/README.md`.


Written from what was run and read during the October 5–6 work, to make the next
advance quick. It authorizes nothing: advancing the pin needs the user's explicit
go, and the consequence below must be accepted first. Items marked *expected* were
reasoned, not observed.

## What it does

**Observed on 2026-11-07:** advancing to protocol-42 source `a9b8d77b0`
through release `84b6e45bf` did trigger managed generation cutovers for two
retained Workshop Sessions. Both returned to `running`, unpaused with empty queues,
using the accepted new worker binary. Their old PIDs ended. The October 7
observation below is historical, not a guarantee that a restart preserves worker
PIDs. Verify the current broker behavior and Session outcomes for each advance.

**Observed on 2026-10-07, correcting the paragraph below:** activating a Machine
release with a new worker generation restarted only the Machine. All 7 live workers
and 22 keepers kept their PIDs and sessions, and no drain or "rollout started" line
appeared. The broker's desired generation starts empty after a restart, so
`set_desired_generation` just adopts the value; a rollout needs a desired-generation
change inside a live broker. Existing workers keep their old generation and are
recycled when their session revives ("recycling stale worker before session revive"),
and new launches use the new generation. The drain description below was reasoned,
not observed, and did not happen.

The Controller takes a Machine's desired worker generation from its Active
`AcpRuntime` component and sends it on every connection (`SetDesiredGeneration`).
The Machine then marks every worker whose generation differs for `Drain`: idle
workers are replaced at once and busy ones after their current turn, restored
through native resume. So a pin advance is a **real native-generation replacement of
every live Workshop worker**, including concurrent tasks, not a host-only fix. Record the
live worker list before activation.

**Keep the writer.** Workshop has an installed Session deletion writer. From
2026-12-13 15:12 to at least 2026-12-20 it ran `matrix-machine-release`, which is
reader-only, because no output combined new workers with the writer. Deletions in
that window lived only in memory. Activate `matrix-machine-writer-release` when
advancing Workshop's workers, and check the startup log for `writer_enabled=true`.

## When it is needed

`matrix-machine-host-release` and `matrix-machine-writer-host-release` assert that
`Cargo.toml`, `Cargo.lock`, `runtime_wire.rs`, `execution_protocol.rs`,
`execution_environment.rs`, `machine_protocol.rs` (and its directory) and the SDK
sources are byte-identical to the `cowboy-workers` input
(`retained-worker-interface-compatible`). Any change to them refuses a host-only
build until the pin advances. Landing such a change on `release/old-matrix` blocks every other
task's resident-only Machine release until then, so land it together with the pin
commit, not ahead of it, unless the owner explicitly accepts staging an interface
change ahead of separate worker maintenance.

`just retained-worker-interface-check` evaluates the same byte comparison without
building a release. Its normal result is `compatible`. For an explicitly
approved pending advance, `nix/retained-worker-interface-pending.json` names the
approved change, exact retained pin and SHA-256 of every differing interface file.
The result is then `expected_pending_worker_advance`, never a compatible host
release. Unexpected, additional or stale differences fail the gate. Clear the
pending record to JSON `null` in the accepted pin-advance commit; do not bypass
the release assertion.

## Steps

1. **Choose the revision `R`** (the release/old-matrix commit whose worker generation is wanted,
   with the wire changes included). *Expected:* the pin is a `git+ssh` URL to the
   GitHub repository, so `R` must exist there before the pin commit is built.
2. **Independent acceptance of `R`**, all against `.#matrix-machine-release` of `R`,
   disposable loopback fixtures, no production credential, a **new receipt path every
   run** (reusing one fails the input check, not the Provider):
   - `just execution-worker-conformance` (Codex; Claude needs its own input). Input:
     `native_cli`, `sha256`, `version`, `keeper` (the release's `matrix-execution-host`)
     and `adapter_launcher`, which is the packaged `app/cowboy-launch.mjs` of the active
     Codex generation, not `codex-acp`.
   - `just execution-session-conformance`. Input needs `"browser_device": true`
     (otherwise the Controller refuses the HTTP origin and the harness reports a
     timeout) and the native `.matrix-machine-wrapped` ELF as `machine`, because the
     release wrapper already passes `--desired-generation`.
   - `just agent-worker-conformance` for Codex and for Claude coexistence. The harness
     wants `<id>-<version>.release.json`, its sibling `.cowboy-plugin`, and
     `artifacts/artifacts/<digest>/<file>` as **regular files** (the artifact root is
     that outer `artifacts` directory), and an absolute, symlink-free worker path.
   - `just logs-conformance`.
   - Claude native and managed read-only execution for the repository's current
     Claude plugin (its runtime has to be built through the release skill), and
     connected Code with the exact native Zed pair. Connected Code deliberately
     discards replies and waits for production timeouts; allow the fixture's full
     deadline instead of shortening the product timeout.
   - Use a short fixture `TMPDIR`, such as `/tmp`, for native Unix sockets. A long
     dev-shell temporary path can exceed the socket path limit before a test
     reaches the operation under examination. Keep real host memory admission
     enabled; wait for actual pressure to subside if it refuses a fixture launch.
   - Native Codex's `/tmp/codex-daemon-<uid>` and
     `/tmp/codex-bwrap-synthetic-mount-targets-<uid>` must be real, owner-only
     directories, not storage-migration symlinks. Its sandbox rejects symlinks
     intentionally. Inspect ownership, live users and registry locks before any
     repair; preserve existing data and do not disable the native check.
3. **Pin commit.** Change the `cowboy-workers` revision in `flake.nix`, update
   `flake.lock`, keep it a small commit on top of fresh `release/old-matrix` (as `48d3054d` did).
4. **Build** `.#matrix-machine-writer-host-release` and `.#matrix-machine-host-release`
   from the committed tree (dirty or revisionless sources are refused). Check each
   `source.json` for the new `workerGeneration` and `retained-worker-source.json`
   for `R`.
5. **Native production conformance** (`just session-deletion-production-conformance`)
   requires the old writer, new writer and reader-only fallback to share **one worker
   generation** (the script asserts it), so the currently active old-generation writer
   cannot be the "old" side of an advance. Use a writer and a reader-only release built
   at two different revisions that carry the new pin, as done on October 6
   with builds of `48d3054d`, `331ed2d1` and later commits, which all carry the same pin. Always pass literal store roots and a fresh
   receipt path (a root-written receipt cannot be removed from the sticky `/tmp`).
6. **Dispatch** through the installed owner from a current Columbus worktree:
   `nix develop -c just --justfile machines/justfile cowboy-machine-activate <writer store root>`.
   The owner refuses a Matrix revision that does not contain freshly fetched
   `origin/release/old-matrix`; integrate, rebuild and dispatch in one tight sequence. Dispatch
   success is not deployment success.
7. **Verify** the component receipt (`succeeded`, `committed`), the root unit journal,
   startup logs (`writer_enabled=true`, the incarnation namespace line), `/healthz`,
   `/version`, the SPA and service-worker cache headers, Machine deployment-health, and
   compare worker/keeper IDs, PIDs and states, the Controller PID, the deletion and
   incarnation floors, sudoers digest, host source and the Controller/Web receipts
   before and after. A pin advance will change worker PIDs by design; record which.

## Open questions

- **Claude file-helper mask (2026-11-23, pin `ae664807a`).** The acceptance
  bar is the standard `execution-worker-conformance` input. No doc or tool
  passes `require_file_helper`; it appears only in
  `worker_execution_tests.rs`. With `require_file_helper: true` added, the
  Claude 3.20.74 worker run accepted 90 checks, then asserted helper mask 2
  (read-range only) where 3 was expected: its runtime calls the `snapshot`
  helper only for sha256 hook transcripts. The standard input passed (96
  checks). Not a blocker. It stays open until someone decides whether
  snapshot coverage should be part of acceptance.

## Boundaries

A Controller release restarts only `cowboy.service`; a Web release moves only
`/run/cowboy-web`. Neither authorizes this. Do not edit sudoers, delete local-auth
pins or authority markers, or replace a worker by hand to make a step pass.
