# Briefs for the first steps

Part of [the plan](spec.md), "Now, beside the migration". Two tasks for Astra sessions,
reviewed by Neon.

**Rules for both.** Start from the tip of `matrix/batch49` in a worktree of your own. Use
only `nix develop -c`. Change only your paths; if you need another file, stop and ask.
Product code, the root `Cargo.toml` and `Cargo.lock`, `flake.nix`, the approved Claude
groups and `claude_safety_tests` stay as they are. No live system, no agent account, no
push. Commit locally in small commits. Report the commit, the commands with their times,
and what is not tested.

## Task 1: `risk`, a tool that reports

**Goal.** Before the work and before the commit, an agent sees which parts a change
touches, whether they are `high` or `ordinary`, why, and what they need. It only reports: it
never fails a build and records nothing.

**Read:** [risk.md](risk.md), section 14; `tools/check-module-layers.ts` (import graph, use
its exported functions); `tools/check-structure.ts` (Rust lexer);
`tools/claude-boundary-baseline.json`.

| Your paths | Content |
| --- | --- |
| `tools/risk.ts`, `tools/risk_test.ts`, `tools/risk/*.ts` | Command, tests, parts. No file over 400 lines |
| `contracts/capabilities.toml` | Closed list: name, level, reason, handler, test, limits |
| `contracts/components/*.toml` | One manifest for each row of the first table, with `paths = [...]`, because the directories do not exist yet |

**Command:** `bun tools/risk.ts [--base <commit>] [--candidate <commit>] [--json] [--packet
<file>] [<path>...]`. Default base: the merge base with `origin/main`. Default candidate:
the worktree, with files that are not committed or not tracked. Exit 0 with a report, 2 for
wrong use, 3 if the base or the candidate cannot be read.

**`--json`** (task 2 depends on it):

```ts
type Level = "high" | "ordinary";
type Report = {
  schema: 1;
  base: string;
  candidate: string | null; // null: the worktree
  digest: string; // SHA-256, see rule 8
  level: Level;
  touched: {
    component: string | null; // null: no manifest
    level: Level;
    because: string; // one sentence that names the capability or rule
    files: { path: string; from: string | null; added: number; removed: number }[];
  }[];
  unresolved: { path: string; reason: string }[]; // each makes the change high
  owner: string[]; // changes that need the owner: lower level, removed test, new capability
  needs: string[];
  docs_only: boolean;
};
```

**Rules.** Read manifests, capability list and imports from **both** trees, and take the
higher level.

1. High by name: the list in "Two levels" of risk.md, all manifests, and this tool.
2. The longest matching path of a manifest decides. Two equally long matches are an error,
   which counts as unresolved. The `level` of a manifest can only raise.
3. A manifest inside the paths of another one cannot be lower than the outer one, unless
   the base has the same manifest with the same capabilities.
4. A capability that the base does not have is high, whatever the candidate's list says.
   The same for one whose level or handler changed.
5. A moved file has the higher level of both places. A deleted file counts by its old one.
6. A file that a high component imports directly is high; name the importer. An import that
   cannot be resolved, or goes through a crate root to an unknown file, is unresolved.
   Do not try to follow authority any further.
7. No match is high. A changed or removed line in a test of a high part is high; a new test
   there is not.
8. The digest covers path and content of all high files of the change, and of all normative
   documents it touches: everything under `specs/`, `docs/`, and each `AGENTS.md` and
   `SKILL.md`. Sorted; a deleted file counts with an empty mark.
9. `docs_only`: all files are under `specs/` or `docs/` or end with `.md`, and none is high.

**Packet** (`--packet`): one Markdown file with the diff of the high files, the removed or
changed test lines, and names and levels of all other files. Say at its top that contracts
and handlers are missing until the directories exist.

**Proof.** Tests on small Git repositories: a moved, deleted, new and uncommitted file; a
path with spaces; a renamed component; an added and a removed capability; a list that
lowers a capability; a nested manifest that claims less; a helper that a high part imports;
an import that cannot be resolved; a broken manifest in the base only and in the candidate
only; a spec edited after the report (the digest differs). None of them may give
`ordinary` where a rule says high. Then run it over the last 500 commits of
`matrix/batch49` and hand over the table: high, ordinary, unresolved, docs only. Those
commits have no manifests, so a test script, not the command, passes today's manifests for
both trees. By a coarse sort by path, 73 of the 500 have no Rust and no SQL, and 42 of those
are only documents. A report takes under 5 s.

**Not part of it:** the gate, `justfile`, `AGENTS.md`, records of reviews, any other level.

## Task 2: the docs lane

**Goal.** A change of documents only is checked in about 2 minutes instead of 10. That is
42 of the last 500 commits, if they come alone. In doubt the full gate runs.

**Your paths:** `tools/gate-docs.ts`, `tools/gate-docs_test.ts`, and one new recipe
`check-docs BASE` at the end of `justfile`.

1. Refuse a tree with uncommitted changes. Run task 1's tool with `--json`. If
   `docs_only` is false, `level` is high, or the report is broken or has another schema:
   print the reason and `needs the full gate`, exit 3.
2. Run the static group: `fmt`, `structure-check`, `namespace-check`, `public-names-check`,
   `failure-signals-check`, `failure-signals-approval-check`, `docs-index-check`,
   `protocol-contract-check`, `typecheck`, `retained-worker-interface-check`, and the spec
   check. List each test that reads a document, and run those too.
3. Print one JSON line: commit, base, digest, seconds of each step, `"release": false`. Do
   not write it where the full gate keeps its receipts.

**Proof.** With fake commands: high, unresolved, a broken report, a code file and a changed
tree each end with exit 3 and run no step; a failing step makes the lane red; a commit that
changes during the run makes it red. Then three real commits, with times.

**Not part of it:** lanes for code. They wait for the release tool, which first has to
refuse a host or Web release without a full-gate receipt for that commit. The times of the
static group and of the main tests belong to the agent for build speed.
