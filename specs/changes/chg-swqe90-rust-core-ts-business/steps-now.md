# Briefs for the first steps

Part of [the plan](spec.md), "Now, beside the migration". Three tasks for Astra sessions.
Each has its own paths and a proof. The coordinator reviews and merges them.

**Rules for all three**

- Start from the tip of `matrix/batch49` in a worktree of your own. For task 3, wait until
  the storm guard is merged. Use only `nix develop -c`.
- Change only the paths listed as yours. If you need another file, stop and ask.
- Product code, `Cargo.toml` and `Cargo.lock` at the root, `flake.nix`, the approved Claude
  groups and `claude_safety_tests` stay as they are.
- No live system, no agent account, no push. Commit locally in small commits.
- Report: commit, commands with their times, what is not tested. The author is Astra, so
  the review comes from Neon.

## Task 1: `risk`, a tool that reports

**Goal.** An agent sees, before it starts and before it commits, which parts a change
touches, their level, why, and what they need. It never fails a build yet.

**Read:** [risk.md](risk.md), section 14; `tools/check-module-layers.ts` (import graph of
the crates, use its exported functions); `tools/check-structure.ts` (Rust lexer);
`tools/claude-boundary-baseline.json`.

**Your paths**

| Path | Content |
| --- | --- |
| `tools/risk.ts`, `tools/risk_test.ts` | Command and tests |
| `tools/risk/*.ts` | Manifests, levels, imports, packet. No file over 400 lines |
| `contracts/capabilities.toml` | Closed list: name, level, reason, handler, proof |
| `contracts/components/*.toml` | One manifest for each component of the first table, with `paths = [...]`, because the directories do not exist yet |

**Command:** `bun tools/risk.ts [--base <commit>] [--json] [--packet <file>] [<path>...]`.
Without paths: the changes since the merge base with `origin/main`, also files that are not
committed or not tracked. Exit 0 with a report, 2 for wrong use, 3 if a manifest or the
list cannot be read.

**Output of `--json`** (task 2 depends on it, so do not change it without asking):

```ts
type Report = {
  schema: 1;
  base: string;
  digest: string; // SHA-256 over sorted path and content of all high files that changed
  level: "high" | "medium" | "low";
  touched: {
    component: string | null; // null: no manifest
    level: "high" | "medium" | "low";
    because: string; // one sentence that names the capability or the rule
    files: { path: string; from: string | null; lines: number }[];
  }[];
  added_capabilities: string[];
  lowered: string[]; // components whose level fell, or that lost a proof
  needs: string[];
  lane: "pack" | "web" | "rust" | "none" | "full"; // none: docs only
  packages: string[]; // Cargo packages of the changed Rust files
};
```

**Rules, in this order.** (1) A file of the approved Claude groups is high. (2) The three
core parts, the capability list, manifests, this tool, `flake.nix`, lock files, `justfile`,
migrations and `claude_safety_tests` are high. (3) The longest matching path of a manifest
decides. Two manifests with an equally long match are an error. (4) A moved file has the
higher level of its old and its new place. (5) A file that a high component imports
directly is high; report the chain. Leave out imports that go through a whole crate root,
and count them in the report. (6) No match: high. (7) A deleted or changed line in a test
of a high part is high, a new test is not. The level of a component is computed; a manifest
can only raise it. All components of the first table keep their "level now".

**The packet** (`--packet`) is one Markdown file with parts 1, 5 and 7 of "What the
reviewer gets". The others need the new layout. Say so at its top.

**Proof.** `risk_test.ts` builds small Git repositories and covers: a moved file; a new
directory; a renamed component; an added and a removed capability; a helper that a high part
imports; a file changed after the report (the digest differs); an uncommitted and an
untracked file; a path with spaces; an unreadable manifest; a manifest that claims a lower
level. Then run it for the last 100 commits of `matrix/batch49` and hand over the table of
levels. Time for one report: under 5 s.

**Not part of it:** refusing anything in the gate, records of reviews, changes of
`justfile` or `AGENTS.md`.

## Task 2: the light lane

**Goal.** A change without a high part is checked in 3 to 5 minutes instead of 10. In doubt
the full gate runs.

**Can start at once** with a fixed example of the report above. It is finished when it runs
with task 1.

**Your paths:** `tools/gate-light.ts`, `tools/gate-light_test.ts`, and one new recipe
`check-light BASE` at the end of `justfile`. No other line of `justfile`.

**What it does**

1. Refuse a tree with changes that are not committed. Run `tools/risk.ts --json --base`.
   Level `high`, an error, an unknown field or another schema: print the reason and end
   with exit 3 and the line `needs the full gate`. Never run less instead.
2. Always run the static group: `fmt`, `structure-check`, `namespace-check`,
   `public-names-check`, `failure-signals-check`, `failure-signals-approval-check`,
   `docs-index-check`, `protocol-contract-check`, `typecheck`, `retained-worker-interface-check`.
   `structure-check` contains the check of the Claude groups.
3. `web`: also `test-web`, `build-web`, `design-check`. `pack`: also the Bun tests named in
   `composition-check`, and `plugin-check`. `rust`: also `clippy`, `just test-rust-focus`
   with the packages of the report and those that depend on them directly, and
   `test-rust-sources`. Several kinds: all of them.
4. At the end print one JSON line: commit, base, digest of the report, lanes, seconds of
   each step, and `"release": false`. A light receipt is never good for a release. Do not
   write it where the full gate keeps its own.

Steps run beside each other only if they do not share a build directory.

**Proof.** Tests with fake commands: high, unknown, a broken report and a changed tree each
end with exit 3 and start no lane; a failing step makes the lane red and is named; the
commit changes while it runs: red. Then three real runs, one for each lane, on commits of
the last weeks, with times. For the same three commits the full gate must have been green;
name the gate.

**Not part of it:** the full gate, release scripts, any test that is skipped inside a step.

## Task 3: the ledger tests alone

**Goal.** Edit the ledger, and see its tests in 1 to 2 s instead of building the store.

**Start when** the storm guard is merged. First check that
`components/store/src/actor_ledger` uses from its crate only `digest`, `file_origin` and
the format numbers. If it uses anything else, such as a provider name of the store, stop and
report the lines. The owner of the storm guard changes them, not you.

**Your paths:** `components/ledger-check/` (new: `Cargo.toml`, `Cargo.lock`, `src/lib.rs`,
`README.md` of at most 20 lines), one line in `.gitignore` for its `target`, and one recipe
`ledger-check` at the end of `justfile`. Start after task 2 is merged, or agree on the
place in `justfile`.

**How.** `components/session-rules` is the example: a workspace of its own, outside the
root one, so that the pinned root manifest and lock file do not change. `src/lib.rs`
includes the existing files with `#[path]` under the names they have in the store, so their
`crate::` paths still fit. No file is moved or copied. Versions of all dependencies equal
those of the root lock file, `rusqlite` needs the feature `fallible_uint`. The recipe runs
format, clippy with warnings as errors, and the tests. If a test needs a module of the store
that the shell does not have, leave the module `file_origin` without its own tests; never
leave out a test of the ledger.

**Proof.** The number of ledger tests equals that in the store crate (51 before the storm
guard). Take one check out of the ledger: the shell and the store tests fail in the same
place. Times for three edits in a row. `git diff` shows no change under
`components/store`, in the root manifest or the root lock file.
`retained-worker-interface-check` is green.

**Not part of it:** a crate for the product, a step in the full gate. The store crate keeps
running the same tests there.
