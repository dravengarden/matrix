---
name: spec-migrate
description: Safely onboard an existing repository to Vasco SDD by auditing existing docs and code, scaffolding specs/, migrating Living Specs in verified batches, and tightening gates progressively.
---

# Adopt and migrate a repository to Vasco SDD

Use this skill for brownfield adoption: onboarding an existing repository
with legacy `docs/` or undocumented code into Vasco SDD
(`specs/`). Once a module's Living Specs exist, use the `spec` skill for
day-to-day changes.

Use `vasco version --format=json` (`paths.examples`) for built-in spec examples.
Optionally consult user-named reference repos (tracked blobs at a recorded SHA only).
Follow `paths.conventions` / `exemplars.md`; if paths are absent, never scan arbitrary directories.

## Vasco safety invariants

- **Isolated worktree and small commits:** work only in an isolated branch or
  worktree from freshly fetched `origin/main`. Land each stage and migration
  batch as an independent, clean, revertible commit—never one mega-commit.
- **Additive coexistence (dual-format safe):** never break existing `docs/`,
  `vasco.config.ts`, or repository CI gates while migrating.
  Stopping mid-migration must leave the repository green and consistent.
- **English source of truth:** write all Living Specs and ADRs in English.
  Never commit translated copies to Git.
- **Code and tests beat stale prose:** never blindly copy old design docs
  into `specs/`. Cross-check every migrated requirement against live code
  and tests. When an existing doc contradicts current behavior, stop and
  surface the conflict to the user ("doc drift" vs "real bug") instead of
  guessing.
- **No silent deletion or anchor fabrication:** never delete legacy docs or
  active change packages without explicit user approval, and never invent
  `Verified-by:` anchors for untested requirements.

## Preflight (no repository edits)

1. Verify `vasco version --format=json` lists `spec` in `features` (use
   the repo's pinned dev shell or an installed Vasco). Check for
   `doc-graph` for read-only navigation before any spec scaffold exists.
2. Confirm a clean, isolated branch or worktree and identify the repository's
   existing verification gate. Read its existing guidance and toolchain pins.
3. If the repository needs a Vasco pin, propose adding it to its existing
   dev shell (see the generic flake snippet in `examples/README.md`); do not
   alter the toolchain or create `specs/` yet.

## Stage 1 — Read-only audit and triage

Inspect existing Markdown, source modules, and tests without editing them.
With `doc-graph`, start with:

- `vasco doc find --scope=docs --format=json` to inventory non-spec Markdown.
  Use `--in=headings`, `--in=frontmatter`, and `--text=<term>` to narrow it.
- `vasco doc outline <file>` and `vasco doc show <path#slug> --span-only`
  to locate sections before reading their exact source.
- `vasco doc refs <path-or-symbol>` to identify incoming links, requirement
  deltas, declared targets and verification anchors before moving anything.
- If specs already exist, also use `vasco doc find --scope=specs` and
  `vasco spec index`. The DocGraph is navigation, not SDD validation.

These commands do not need spec initialization. If the feature is absent,
use the repository's Git-tracked Markdown and native read/search tools.
Triage the inventory into:

- **Bucket A — Migrate to Living Specs (`specs/{architecture,domains,ui}/`):**
  still-valid contracts, boundaries, and behavioral requirements.
- **Bucket B — Migrate to ADRs (`specs/decisions/adr-<id>-<slug>.md`):**
  durable architecture decisions (mark replaced ones `superseded-by`).
- **Bucket C — Keep in `docs/`:** runbooks, tutorials, setup guides,
  troubleshooting notes, and reference manuals (do not force into `specs/`).
- **Bucket D — Outdated / do not migrate:** superseded brainstorms, dated
  execution plans, and historical postmortems.

Include in the proposed plan:
- Proposed `specs/vasco-spec.ts` `areas` and target Living Spec file paths.
- Legacy requirement IDs or anchors that must remain searchable as aliases
  (for example `RFC-001`).
- Ordered small batches (1–2 high-value modules per batch) and the baseline
  verification gate/evidence.
- Any needed toolchain pin and the scaffold paths; keep all enforcement
  opt-in initially.

## Approval gate — approve the inventory before scaffolding

Present the concise inventory, area map, scaffold and batch order to the
user for explicit approval. Do not create `specs/`, change root guidance,
draft Living Specs, pin new tools, or alter existing docs before approval.

## Stage 2 — Scaffold (after approval)

1. Run `vasco spec init` (or scaffold `specs/README.md` and
   `specs/vasco-spec.ts` without modifying root `vasco.config.ts`).
2. Add the approved module `areas` map matching actual source boundaries,
   with default `bloatLimits` (`maxLines: 300`, `maxReqs: 25`) and
   `requireSpec: false` initially. Repositories may tighten these limits
   in `specs/vasco-spec.ts`. For unmigrated areas use `specs: []` until
   there is a real Living Spec or active target to register.
3. If approved, add the Vasco pin to the existing dev shell and commit its
   lockfile; do not replace the owning language toolchain.
4. Add a concise note to the repo's `AGENTS.md` stating that new specs and
   design changes belong under `specs/` (do not add new dated plan/design
   files under `docs/`).
5. Run `vasco spec check` and the repository's existing verification gate;
   commit the scaffold cleanly before starting the first batch.

## Batch 1 — Evidence-backed migration (repeat for later batches)

Execute the first approved batch (1–2 modules), then repeat this sequence
for each later approved batch:

1. Read the bucket-A source docs together with the owning source files and
   test suites. List any doc-vs-code contradictions for the user to resolve
   before finalizing the spec.
2. Author concise English Living Specs (`specs/{architecture,domains,ui}/`
   and `specs/decisions/`):
   - Follow `authoring-for-agents.md` under `paths.conventions` when
     available; otherwise continue with the repository's guidance.
   - Stay within `bloatLimits` (`maxLines`, `maxReqs`); split large domains
     by cohesion rather than creating monoliths. Register the new files
     in the corresponding area as part of the batch.
   - Preserve legacy IDs as aliases so existing references remain queryable.
   - Attach `Verified-by:` only to real, verified tests, stories, or checks.
     Leave genuinely untested requirements unanchored so `vasco spec audit`
     reports real coverage gaps accurately.
3. Run `vasco spec check` and the repository's verification gate.
4. Present the batch for user review (using read-only review when available) and incorporate feedback before committing.

## Stage 3 — Legacy source cutover (separate approval gate)

Eliminate dual sources of truth safely after each batch is committed:

- Never delete or overwrite migrated `docs/` files silently. Propose for
  explicit user approval whether each migrated doc becomes a thin pointer
  to its canonical `specs/<path>` (preserving existing links and doc index
  checks) or is removed.
- Update `specs/README.md` and `docs/INDEX.md` (if present) and verify all
  repository checks stay green.

## Stage 4 — Progressive governance

Tighten enforcement only after Living Specs prove stable in daily use:

1. Wire `vasco spec check` into the repository's standard verification gate
   so committed specs stay valid. Inspect `vasco spec audit` and
   `vasco doc find --in=requirements --unverified` before tightening it.
2. Flip `requireSpec: true` per stabilized `area` in `specs/vasco-spec.ts`
   rather than enabling it repo-wide on day one. It warns about matching
   multi-file/contract changes without an active change; `--strict` makes
   warnings fail the gate. Resolve existing warnings before using strict
   checks and keep unmigrated areas opted out.
3. Add `vasco spec check-diff <base>..HEAD` once active work flows through
   `specs/changes/` and `Vasco-Closed:` / `Vasco-Sync:` trailers.
4. Run `vasco spec audit` after rollout to review remaining unverified
   requirements and plan follow-up batches or tests.
