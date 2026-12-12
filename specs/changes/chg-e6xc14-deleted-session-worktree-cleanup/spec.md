# Reclaim safe Session worktrees on the execution Machine after permanent deletion

## Goal

Recover disk space from permanently deleted Sessions while preserving work
that exists only on the execution Machine. The reported Hawk backlog includes
173 retained worktrees among 175 deleted split-placement Sessions.

The runtime broker nominates the departing worker's cwd. With runtime on OVH
and execution on Hawk, that directory belongs to the runtime and cannot
identify the Hawk checkout. Even for colocated Sessions, the existing
`cleanup_build_artifacts` deliberately preserves source files. Execution
`Close` also preserves the worktree and can occur outside deletion.

Extend the existing broker cleanup path with a final Git removal step.
Keep stop and close receipts separate from authority to reclaim source.

## Delta

### ADDED req-v8h2sk: Permanent deletion reclaims only safe Session worktrees

- After permanent deletion through Trash purge or direct deletion, the
  Controller targets the execution Machine recorded for the Session, even
  when the runtime ran elsewhere. Reversible Trash, reset, hibernation and
  closing an execution environment alone never authorize source removal.
- The execution Machine uses the same cleanup path for colocated and split
  Sessions. Require a terminal deletion journal fence, the per-Session
  lifecycle gate, settled launches, confirmed owner exit and a validated
  Session-owned linked Git worktree. Revalidate the captured directory
  identity before removal. Preserve shared, caller-owned and in-place directories, and refuse paths that pass
  through a symlink or point to a replacement directory. A continuation only nominates
  a root. It cannot grant authority.
- Keep the existing marked build-artifact cleanup. Remove the worktree only
  when Git confirms no staged, unstaged or untracked changes outside those
  artifacts and HEAD is reachable from origin's default branch or the
  corresponding pushed branch on origin. A local branch or configured
  upstream alone is insufficient. Use non-forced Git worktree removal and
  preserve branch refs.
- On retention emit one structured event per decision with Session ID,
  path and reason. Use `dirty` for local changes, `unpushed` for an
  unpublished HEAD and `check_failed` when safety cannot be established.
  A failed Git or remote check preserves the worktree. Keep bounded
  cleanup retries for transient failures.
- At Controller startup and on the six-hour purge cadence, reconcile
  bounded pages of permanent deletions against worktrees still reported
  by connected execution Machines. Advance across pages so retained entries
  cannot starve later ones. Include pre-upgrade deletions with durable
  terminal evidence. Preserve outstanding cleanup evidence through row
  purge. A missing Session row, directory name or disconnected broker
  alone cannot establish permanent deletion.
- Reissue the same cleanup only for confirmed matches. Repeated delivery,
  a lost reply and an already absent worktree have no duplicate removal
  effect. Skip disconnected Machines. Negotiate support before sending
  new requests, log and skip older Machines and retry on later passes.
  Retain schema-one writer admission and previous-protocol connectivity.

- Verified-by: check:check-compact

## Verification

Exercise real linked worktrees and a local Git origin in isolated tests.
Cover OVH runtime with Hawk execution, colocated deletion, reversible Trash,
a missed pre-upgrade deletion and repeated sweeps. Check both default-branch
ancestry and a pushed topic branch. Assert retention and structured reasons
for staged, unstaged, untracked, unpublished and unverifiable work. Exercise
missing owner exit, directory replacement, offline and previous-protocol
Machines, bounded progress and a missing checkout on repeat delivery.

Run `nix develop -c just check-compact` before and after integrating
`origin/main`. No production cleanup, release build or activation is part
of this change.
