# Matrix upgrade runbooks

> Old Matrix only. Use protected `release/old-matrix` at `444e09200a`.
> Activation, publication and convergence are frozen through retirement.
> For new Matrix on main use `next/install/README.md`.


Stable entry point for the built-in `/matrix:upgrade` Meta Skill. Resolve the
Matrix repository using `harness-cli project path matrix`, fetch origin/release/old-matrix
and create a fresh isolated worktree of origin/release/old-matrix. Never edit the stable
checkout. Read its AGENTS.md, use the pinned shell and distinguish source
verification, publication, convergence and activation authorization.

- S1 fleet audit, S2 Plugin convergence/reconcile, S3 trailing session reload:
  follow the self-contained built-in skill from any project.
- S4 Agent Provider upgrades: [dependency audit, upstream and Recommended
  presets](agent-provider-upgrades.md), [Plugin publication and reader
  floors](plugin-publication.md), [Claude Remote and change-selected remote
  checks](claude-remote-and-remote-checks.md).
- S5–S6: [core and Machine rollouts](core-and-machine-rollouts.md).
- S7: S4 (Plugins and provider-release-coverage) → S5 (Controller before Web)
  → S2 (canary then fleet) → S6 → S1 + S2 (re-converge targets previously
  SDK-incompatible or without admission targets) → S3.
  Verify each boundary before proceeding.

Keep these runbooks canonical with the Matrix contracts; do not fork them
into user-home skills. The workflows describe authorized maintenance, not
permission to publish, activate, or change account state.
