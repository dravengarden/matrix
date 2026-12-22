---
description: Read before changing component release outputs, worker retention, boot admission or host recovery.
---

# Component releases and convergence

### req-4p2k7f: Independently activated component artifacts

Build the narrowest immutable release from the exact clean verified
revision. The Nix artifact is the deployment source, not a mutable stable
checkout or a full host-system rebuild.

| Output (prefix `cowboy-`) | Activation boundary |
| --- | --- |
| `web-release` | Web root only; no process restart |
| `controller-release` | Controller service only |
| `machine-release` | Machine, worker and Code/Zed generation; explicit maintenance |
| `machine-host-release` | Resident Machine, retained accepted workers |
| `machine-host-bootstrap-release` | Resident cold-recovery input, retained workers |
| `machine-writer-host-release` | Resident Machine retaining accepted workers and installed writer capability |
| `machine-writer-release` | As `machine-release`, keeping the installed writer capability |

The Web artifact depends on Web tests and structure checks; the Controller
artifact depends on structure checks. Release outputs carry source receipts;
`matrix-*` aliases resolve to the corresponding Cowboy artifacts. Activation
and verification of the component receipt are separate from Git publication.

Source: `flake.nix` release definitions. Operational acceptance:
[deploy and build](../../docs/architecture/10-deploy-build.md).

### req-4p2k7g: Retain worker and writer boundaries

Host-only releases bind the `cowboy-workers` input's exact worker generation
and native execution runtime. They retain its source receipt in
`retained-worker-source.json`; recovery preserves existing executor digests.

- Retention requires byte-identical native wire, SDK and dependency interface
  files. A changed interface needs a separately accepted worker maintenance
  boundary, not a forced host-only artifact.
- Ordinary and bootstrap Machine builds are reader-only. Bootstrap omits
  the desired-generation argument; ordinary builds carry it.
- Both writer variants are non-bootstrap. One retains the accepted workers, the
  other advances them. They declare Session deletion and incarnation
  reader/writer schema 1; other variants declare reader 1, writer 0. A target
  with an installed writer takes a writer variant for every activation: an
  ordinary build there silently stops durable deletions. Writer startup admission is separate from
  constructing the artifact.

Source: `flake.nix` (retained-worker-interface-compatible and
machine-release-matrix).

- Verified-by: `check:retained-worker-interface-check`

### req-4p2k7j: A release reads a Home ledger format before any release writes it

A Controller release declares in `source.json`, under `actorLedger`, the newest
Home ledger format it reads (`readerSchema`) and the newest one it puts in use
(`writerSchema`, 0 for none). Both come from
`components/store/src/ledger_format.json`.

- The writer is never above the reader, and never above the reader of the
  integrated base. A format is never withdrawn. The host checks the same rule on
  the accepted and the rollback release before it activates a writer.
- The formats are one sequence, and reader N reads every format up to N. A new
  kind of data takes the next free number when its reader ships, never one that a
  released reader already claims. Format 1 was claimed before any data existed
  and stays unused. Format 2 is the preferences.
- A release names each format that it puts in use (`WRITES`); `writerSchema` is
  the newest of them. A newer one says nothing about an older one, so two kinds of
  data can be switched on in any order, and one can stay unused.
- The ledger is in use once its `ledger_use` row exists. The row names the
  oldest reader that can serve it and only rises. A release writes it only when
  the host's reader floor (`MATRIX_LEDGER_READER_FLOOR`) covers the format.
- `serve --check-startup-admission` opens the configured ledger read-only and
  creates or changes nothing. It refuses a ledger that needs a newer reader. It
  refuses an unreadable or lost ledger once the host has recorded a floor;
  before that it only reports the problem.
- An actual start refuses a ledger that needs a newer reader before it migrates
  or writes anything.

- Verified-by: `test:tools/check-ledger-format_test.ts::a_format_is_readable_in_the_base_before_it_is_written`
- Verified-by: `test:components/store/src/ledger_format_tests.rs::release_metadata_declares_these_formats`
- Verified-by: `test:components/store/src/ledger_format_tests.rs::a_mark_waits_for_the_floor_and_refuses_older_readers`
- Verified-by: `test:components/store/src/ledger_format_tests.rs::formats_are_put_in_use_in_any_order`
- Verified-by: `test:components/store/src/ledger_format_tests.rs::a_serving_ledger_is_read_without_changing_it`
- Verified-by: `test:components/server-runtime/src/server/startup_restore/ledger.rs::a_ledger_problem_refuses_only_when_it_matters`

### req-4p2k7h: Reboot convergence is a product invariant

After a successful host boot, the Controller and Machines must converge
without a human step; no production reboot is needed to test this contract.

- Service managers start host processes at boot and restart failures,
  including requested exit 75, without a permanent start-rate lockout.
  Peer readiness is retried; transient sockets and units are reconstructed.
- Preserve native identities, durable queue and workspace across loss of
  transient execution. A running turn ends interrupted; unknown outcomes
  are not replayed as new effects. Pending explicit sends resume when ready.
- A lost lifetime requires boot identity or exact unit evidence; missing
  legacy boot evidence is uncertainty, not proof of loss.
- Current macOS per-user LaunchAgent starts on login, not before login:
  pre-login convergence remains an acceptance gap.

Source: `packaging/matrix-machine.service`,
`components/cli/src/machine_install.rs`,
`components/machine/src/worker_execution_tests.rs`. Isolated recovery
scenarios: `tools/execution_session_conformance.py` (`runtime_reboot`,
`execution_boot_recovery`).

- Verified-by: `test:components/cli/src/machine_install.rs::service_managers_restart_the_machine_after_every_boot_and_host_restart`
- Verified-by: `test:components/machine/src/worker_execution_tests.rs::reconnect_preserves_effect_identity_and_fences_replies`

### req-yc7gms: Minimum Provider-platform acceptance is outcome-based

Release acceptance requires automated, isolated evidence at the exact clean
revision, with both Store backends where applicable:

| Obligation | Owning evidence/contract |
| --- | --- |
| Each Plugin builds independently from clean source, pins complete SDK and component closure; malformed, over-capable, unsigned, wrong-platform and incompatible packages never activate | `plugin-isolation-check`, `provider-build-check`, `plugin-check`, req-5r8c2a, req-5r8c2b, req-5r8c2c, req-6m3v9d, req-6m3v9e |
| Independent install, upgrade, rollback, uninstall with exact retained session generations; slot races, corrupt retained bytes, definite failure and unknown outcome behave as specified | req-5r8c2e, req-e10001, req-e3kjct, req-d3j41r, req-f6xp3d, req-pxxf22 |
| Permitted portable authentication converges to every eligible enrolled Machine (including reconnect/new enrollment); concurrent refresh uses one authoritative generation, logout blocks new work and distributes wipe or pending revocation | req-a8k2pf, req-a8k2pm, req-a8k3sn, req-tz2gen |
| Uninstall removes only the admitted impact and hard purge honors deadlines, event cascades and shared attachment references | req-phr0gt, req-6d2x7f |

Use exact artifact/reader-floor conformance before enabling changed lifecycle
formats. Source tests, synthetic credentials, current inventory or a successful
build alone are not a production or real-account acceptance receipt. A native
credential path must be accepted against its own supported runtime (not
forced through the portable test).

- Verified-by: `manual:Run just plugin-isolation-check for each affected Provider from clean source (parameterized recipe).`
- Verified-by: `check:provider-build-check`
- Verified-by: `check:plugin-check`
- Verified-by: `check:test-postgres`
- Verified-by: `test:components/store/src/provider_service.rs::runtime_refresh_is_a_single_service_generation_cas`
- Verified-by: `test:components/store/src/store/storage_contract_tests.rs::sqlite_purge_prunes_only_unreferenced_aged_artifacts`

### req-cf7f0c: Rollout order and verification preserve independent lifetimes

Build, sign, publish and check Catalog coverage of affected Plugin releases
before activating a Controller that requires them. In a combined Controller/Web
rollout, verify Controller first, then the compatible Web bundle. Machine
host, retained worker pin and accepted component maintenance remain separate
authorizations. On full-stack rollout, re-evaluate previously SDK/admission-
blocked Machines after their host upgrades, then consider trailing sessions
through idle-safe reload; never force active workers to drain for Web or
Controller activation.

Build/deploy only the exact clean source that passed its complete gate; after
merging a new default branch, repeat the gate. Verify release receipt,
`/healthz`, source version, Web shell/lazy assets/cache and Machine presence
as applicable. A service-worker cached old bundle or reconnect is not proof
the new UI is loaded. Publication and activation are separate evidence.

Source: `src/cowboy_skills_catalog/upgrade/SKILL.md`,
`docs/upgrades/core-and-machine-rollouts.md`, `flake.nix`.

- Verified-by: `check:provider-release-coverage`
- Verified-by: `check:check-compact`
- Verified-by: `manual:Verify exact immutable release and component-specific activation receipts; no production action is part of this draft.`
