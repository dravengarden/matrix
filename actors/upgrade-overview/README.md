# Upgrade overview pilot

In the pinned shell run `just check-actors actors/upgrade-overview`.
The worker serves `GET /healthz` and `POST /view`. The offline gate uses
`/transition` to compare an answer as a single event with no state.
There is no Controller registration or activation in this directory.

## Supplying a view

Send one scoped fleet snapshot in `{nowMs, facts: [snapshot]}`. See
[the contract](contract.tsp) and [the recorded exchange](tests/replay.json).
An empty fleet has a snapshot with empty collections. Without exactly one
snapshot the view refuses, since it cannot establish the query or totals.
Use safe integer timestamps and counts. Inputs and answers are limited to
1 MiB. A compact answer also has the existing 10,240-byte budget.

The Rust reader must first apply the caller's visibility and redaction rules.
Keep owner IDs, receipts, intents, account details and raw diagnostics out
of the projection. Supply these observations together.

- Use the resolved query echo. Attach fresh lifecycle fences, unresolved
  rows and their population total. Pass history rows with the opaque
  continuation for each key from the resolved query, including lookahead.
  The answer uses the last retained row's cursor.
- Supply the enabled first-party manifest identities, catalog entries and
  component targets. For each machine, pass installation facts and the
  shared CLI plan's step, removal or skip reason per plugin. Omit unchanged
  decisions. Use `declared: null` for an unmanaged machine. Missing admission
  for a step means no target. The view cannot initiate an upgrade.
- Include only visible, eligible session offers from the Hub. Project
  operation initiators relative to the caller and use closed problem codes.

[Drift comparisons](tests/parity.test.ts) record the planner and probe
results from the Rust parity cases. [View tests](tests/view.test.ts) cover
the synthetic fleet, filters, compaction and history. Keep the Rust reader,
scope, redaction, planner and cursor authority at cutover. Retire the old
projection in a separate change after the signed switch is live.

## Test Home measurement

One isolated test switched between two gated bundles with the same
descriptor. The edit changed the continuation hint from “narrow” to
“choose fewer”. A throwaway signer signed both artifacts. From the forward
switch call through the first changed workerd reply took **223 ms**.
The Home stayed open with no Rust rebuild or restart. Switching back
restored the complete original reply. The timing excludes the offline
TypeScript check, bundling and signing. This was a single synthetic run.

See [the signed release and rollback procedure](release.md) for the operator path.
