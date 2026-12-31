---
name: upgrade
description: Audit, publish, converge, and roll out Matrix plugins, runtimes, and core components.
---

# Matrix upgrade

> Old Matrix only. Use protected `release/old-matrix` at `444e09200a`.
> Activation, publication and convergence are frozen through retirement.
> For new Matrix on main use `next/install/README.md`.


## S1 — fleet audit first

Discover MCP help once per revision. Start with
`matrix.control.read("diagnostics.upgrade_overview", {})`.
Expand with `{query:{compact:false,machines:"<machine-id>,<machine-id>",plugins:"codex,claude-code",layers:"plugins,operations"}}`.
Scalar CSV filters (<=16): machines, plugins, drift_status, layers
(fleet,plugins,components,sessions,operations). Never mix singular machine/plugin
with plural aliases. Fleet counts precede filters; drift_status selects Plugin
rows. Read resolved_query, omissions and next_hint; absence is not proof.
History: operations_from_ms/to_ms (epoch ms, 1m..30d; missing to_ms = now),
include_operations:true, operations_limit 1..50. Default is retained history
ordered by creation, not update. Repeat machine/Plugin filters with
operations_next_cursor in operations_cursor to continue the pinned timeline.
Keep unresolved attention separate. Retry http_429 after 2s; no raw journals.
On older Controllers fall back to machines.list, plugins.catalog,
plugins.installations, machines.health and plugins.operations. Never infer
versions, freeze state, SDK eligibility or fences from memory.

Classify: S1 audit; S2 install/converge/reconcile; S3 session reload;
S4 Provider source/publication; S5 Controller/Web rollout; S6 Machine
host/components/workers; S7 full stack. Audit, repo edits, publication,
convergence and activation are separate authorizations. Config is guidance,
not admission or authorization.

## Invariants

- Exact release (plugin_id, version, artifact_digest), slot (machine_id,
  plugin_id). Pin private executable/protocol dependencies; no moving tags
  or latest, disable auto-updaters. Publishing never installs. Separate
  core and Provider dependencies.
- Dry-run first: targets, eligibility, blockers, dependency order. Keep
  deterministic operation IDs and exact inputs; inspect receipts on uncertainty.
  Never retry unknown outcomes or NeedsReconcile fences under a new ID.
  Reconcile the original operation.
- Preserve Busy workers and leases; never force-kill or bypass OperatorApproval.
  Keep worker and resident maintenance separate.
- Service owns Provider auth and credentials. Never log in, mutate active
  credentials, substitute browser credentials, copy unmanaged credential
  stores or clone refresh lineages across Machines. Named accounts require
  independently verified per-recipient grants; keep admission closed until accepted.
- Fail closed on missing prerequisites/platform, SDK incompatibility, digest
  mismatch, authorization or uncertain outcomes. Report blockers; require measured activation receipts.

## S2 — converge Plugin installations

Use live Catalog and Machine registry, respecting managed/unlisted policy,
platform, admission target, SDK, leases and unresolved operations.
Start with `cowboy operator converge` (dry-run); inspect plan and exact
versions/digests. With authorized host delegation, run on the Controller as
Service owner; discover options with --help. Canary there first, then eligible
registry targets. Use `cowboy operator converge --apply` only after checking plan.
For one installation use `cowboy operator install --machine <id> --plugin <id> --version <version> --digest <digest> --operation-id <id>`
or discover `plugins.install` in MCP control help; exact release/Machine IDs,
same operation ID and current revision. For an empty manual Machine with no
Provider session, use the authorized Controller-host operator path; do not
require a session in the missing Provider.

If uncertain inspect original receipt, `plugins.machine_receipt` and
`plugins.recovery_assessment`; use `cowboy operator reconcile-install` (host
Operator) for that operation only if assessment allows. Verify installed
digest/generation, Machine health, terminal receipt and admission state.
Authentication pending is not reconciliation or permission to log in.
No blind retries.

## S3 — trailing sessions

Use overview trailing sessions (live Provider update offers), then discover
`sessions.reload_plan` for eligible sessions. Check pending input, approvals,
busy state, retained executor and exact current/target Provider generation.
Apply only authorized plans using `sessions.reload` and its receipt. Use
`cowboy operator session-update <session> --when-idle` (or --all after checking
every target); exited sessions re-pin. Never --force or re-pin unrelated
executors. Verify reload/re-pin receipts, readiness, generation, remaining
drift; queued reload is not completion.

## S4–S7 — source and core maintenance

Resolve checkout with `harness-cli project path matrix`, fetch origin/release/old-matrix and
prepare an isolated worktree therefrom (never edit the stable checkout).
Read `docs/upgrades/README.md`; follow scenario runbook and gates. Non-automatic/npm components use
authorized host `cowboy operator component reconcile` /
`cowboy operator component update-npm`, not direct state changes.

S7 order: S4 (publish Plugins and pass provider-release-coverage before
Controller when component releases bump), S5 (Controller before Web), S2
(canary convergence), S6 (Machine host/components/workers), S1 + S2 again
for previously sdk_incompatible/no_admission_target Machines, then S3.
Verify each layer before advancing; preserve accepted worker pin unless
separately authorized. Record exact commit, release tuples, target IDs,
receipts, health and outstanding drift. Source checks, a build or accepted
submission do not prove rollout.
