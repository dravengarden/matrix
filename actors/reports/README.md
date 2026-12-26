# Reports

With the shared view tooling from `98b87e746e`, run `nix develop -c just check-actors actors/reports` from the root.
This unsigned, read-only Pack has no live registration. Its only capability
is reading the supplied facts. It emits no actions or state.

## Reader contract

Send `POST /view` with `{nowMs, facts: [snapshot]}`. A single response has
the same tag as the snapshot. [TypeSpec](contract.tsp) defines the closed
shapes. A missing or mixed snapshot is refused. The worker accepts at most
1 MiB in either direction. Never truncate an input to fit. Use unavailable
when the complete scoped snapshot or answer does not fit. Only answers
carry finite fractions. Time and counters in facts are safe integers.

Rust authorizes the query, scopes all rows and label dictionaries to the
caller and strips private fields before creating a snapshot. The reader
keeps credentials, raw fingerprints, prompts, transcripts and diagnostics
out of the Pack. All identifiers are already authorized display values.

| Tag | Supplied by Rust | Returned display fields |
| --- | --- | --- |
| `index` | Authorized page, first 200 assignments per row and pending experiment IDs across the scope | Randomized and pending counts |
| `experiment` | Arm definitions, primary treatment ID, planned cells and assignments joined with call and turn aggregates by session incarnation and agent | Arm, cohort, exposure, latency, coverage and subagent summaries |
| `summary` | One provider's deduplicated records covering both windows, retained agents and recent producer coverage | Totals, breakdowns, UTC days and trailing 24 hours |
| `activity` | Checked filters, records including the preceding six hours across model families, coverage for the selected records | Timeline, breakdowns and low-hit causes |
| `account_cache` | Account and window, normalized turn facts and backfill completion | Totals, top models, coverage and resume counts |
| `session_cache` | One authorized session incarnation with Rust-attributed causes and break segments for all its turns | Totals, top models, coverage, segment counts and newest turns |
| `spend` | Already aggregated buckets in display order and scoped labels | Labelled entries preserving unknown costs and real zeroes |

Pass through the existing source label on both usage queries.
Use the usage reader in `store/usage/sqlite.rs` at `da51cb80e`. Order tied
rows as the reader does. Replace the complete machine, producer, account,
agent and session lineage key with an opaque number unique within the
snapshot. Use null for absent session lineage. Replace boot and prefix
identifiers with local equality tokens in the same way. Omit absent
optional metrics. All 49 usage totals are emitted, including the four
optional source-age and search/fetch fields. Unsafe output counters
refuse the report. Cache totals instead use the existing saturation rule,
with shares computed before clamping.

## Cutover

The [synthetic comparisons](tests/parity.test.ts) use the Rust storage,
enrollment, turn-cache, usage validation and passive spend test cases.
The [offline replay](tests/replay.json) also checks a rejected command.
No live facts or release key are needed.

Keep Rust responsible for scope, cursors, eligibility, assignment, safety,
decision statistics, guardrails, approval, billing, limits and resets.
The experiment fragments are display data only. Rust still consumes
the metrics report for conclusion and the running experiment watcher.
Retire only the redundant rendering code in a separate commit after the
reader, signed switch and caller integration are available.
