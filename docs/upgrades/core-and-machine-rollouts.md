# Core and Machine rollouts (S5–S7)

> Old Matrix only. Use protected `release/old-matrix` at `444e09200a`.
> Activation, publication and convergence are frozen through retirement.
> For new Matrix on main use `next/install/README.md`.


Read [rolling updates](../architecture/12-rolling-updates.md),
[agent-driven Plugin release](../agent-driven-plugin-release.md) and the root
AGENTS.md deployment contract. Use exact committed source whose complete
`nix develop -c just check-compact` passed. Integrate current origin/release/old-matrix and
repeat the gate on the integrated commit before building. Never use a stable
checkout or /etc/nixos as deployment source. Resolve target IDs and current
component activator configuration from live observations, not historical
host names. Obtain distinct maintenance authorization for worker/adapter
generation changes.

## S5: Web and Controller

Publish affected signed Plugins and pass `provider-release-coverage` first.
Build the narrowest Nix release from the verified commit:
`nix build .#matrix-controller-release` and/or `nix build .#matrix-web-release`.
Hand the immutable outputs to the machine-owned component activator using
its documented command. For both, activate Controller before Web.
Controller restarts only cowboy.service; the independent root activator
survives disconnect. Web atomically changes /run/cowboy-web and restarts no
process. Check component receipts, journal, /healthz within 60 seconds,
/version, SPA version/cache headers, and Machine presence. Hard reload the
PWA for Web changes; WS reconnect does not refresh old code. If checks fail,
stop and reconcile/roll back to a compatible accepted artifact, preserving
durable state and reporting the observed receipt.

## S6: Machine and components

- Resident-only maintenance: `nix build .#matrix-machine-host-release`
  retains the accepted worker/Code/Zed bundle and native execution runtime
  from the cowboy-workers input. Verify retained-worker-source.json and
  saved executor digests. Do not silently advance the worker pin.
- Where a schema-one Session deletion writer is active, use
  `.#matrix-machine-writer-host-release` instead; require fixed root
  selection, exact native build and existing accepted reader floor. Normal
  read-only artifacts are explicit recovery targets, not writer activation.
- Mandatory new Machine arguments require advancing the cold recovery input
  using `.#matrix-machine-host-bootstrap-release` (read-only).
- Studio host-only maintenance: follow `tools/ovh-machine-host-release.sh`
  and its documented acceptance options; preserve accepted worker generation,
  deployment receipt and remote execution readiness. See
  production rollout evidence
  for the sequence, not fixed version or target selection.
- Worker pin advancement is separate maintenance. Update cowboy-workers only
  to an explicitly accepted worker/Code/Zed generation, rerun the complete
  integrated gate, build `.#matrix-machine-release` and activate through
  the Machine-owned path. Never recycle Busy workers. Compare original and
  active ACP generation, pending rollouts and per-session worker/executor pins
  via `/api/machines/{id}/deployment-health`; verify reconnect, readiness,
  retained session recovery and exact generation receipts before progressing.
- For non-automatic components use
  `matrix operator component reconcile --machine <id> --kind <kind> [--slot <slot>]`
  or `matrix operator component update-npm --machine <id> --kind <kind> [--slot <slot>]`
  on the authorized Controller host. Discover actual command availability and
  target eligibility first (older Controllers may not implement it); inspect
  correlated receipt and postflight, never substitute direct state edits.

An empty manual Machine cannot run an Agent to install its first Provider.
Break glass through the authorized host CLI on the Controller host, as the
Service owner with explicitly enabled host delegation: inspect Catalog and
Machine admission, select exact Plugin ID/version/digest, dry-run, then use
`matrix operator install` (see --help). Keep the same operation ID and verify
terminal receipt, installed generation and health. If the grant or target
is absent, stop for the operator to arrange it. No browser cookies, credential
mutation or direct install-pointer changes.

## S7: full stack and trailing sessions

Follow the [stable index](README.md) sequence. After Machine upgrades, audit
again and re-converge previously SDK-incompatible/no-admission-target Machines.
Discover sessions.reload_plan and sessions.reload in Matrix MCP, or
`matrix operator session-update --help`. Apply only authorized eligible reloads;
use --when-idle for Busy workers and dormant re-pin for exited sessions.
Check exact generation, saved executor compatibility, session readiness and
receipts; report outstanding drift instead of forcing a worker to stop.
