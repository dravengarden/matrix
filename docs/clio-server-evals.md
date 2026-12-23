---
description: Check Matrix server and runtime evidence with bounded Clio plans and offline replay.
---

# Clio server and runtime checks

Run the [server suite](../observability/clio/server/) from the repository
root with Bash, jq, a writable TMPDIR and Clio supporting source plans,
CEL, Track and RuleV1 recompute (4f73a9e interface). Keep host-wide logs,
message text and identifiers local. The plans group only by service.

```bash
bash observability/clio/check.sh
bash observability/clio/server/check.sh
```

The second check requires complete synthetic coverage, validates a
cross-session mismatch and an expired Track pair, and replays an
action-free rule. Two error rows in one UTC minute fire it. A populated
minute without errors clears it. A row with both an error level and an
embedded error marker counts once. Keep replay.toml offline.

## Read-only Workshop scan

```bash
set -eu
source_args=(--sources /etc/clio/sources.json --service matrix.service --mode fallback --from 6h --json)
clio schema "${source_args[@]}" || test "$?" = 3
for file in observability/clio/server/{volume,runtime,sqlite,outliers,startup}.toml; do
  clio plan check --file "$file" --json
  clio plan run --file "$file" "${source_args[@]}" || test "$?" = 3
done
```

Exit 3 requires inspecting coverage, reasons, truncation and reducer
populations. Each invocation uses a rolling window. Pin both bounds for
comparisons. Do not treat an unverified scan as a release gate.

At 02:47 UTC on 2026-12-14, workshop-victoria returned 413 rows without
truncation. All five plans exited 3 with **unverified** remote coverage.
The schema exposed only `level`, `msg`, `service` and `ts_ms`.

| Plan | Observed in six hours | Interpretation |
| --- | --- | --- |
| volume | 0 normalized warnings or errors, 29 embedded WARN and 4 ERROR, 33 distinct problem rows | The text tests use space-delimited uppercase markers. Embedded text can also match. |
| runtime | 1 listener start, 0 scheduled restarts, 1 Machine failure match, 4 provider problem matches, 0 queued dispatch failures | A listener start does not establish a restart cause. Provider text may match a module or file path. Categories overlap. |
| sqlite | 18 warnings in sqlite_error_scope, 0 explicit busy or locked matches | The scope supplies attribution. Slow SQL and lock contention need separate evidence. |
| outliers and startup | No selected rows | Missing event codes leave hold, wait and startup timing unknown. |

A repeat at 03:03 UTC returned 501 rows with 15 invalid message fields.
Only 486 contributed to text counts (37 WARN, 4 ERROR, 20 SQLite scope
warnings, zero explicit lock matches). Normalized warnings and errors
remained zero across all 501. Inspect `fields.line.invalid` and each
reducer’s `population.unknown` even when selection reports every row valid.

## Where the evidence goes

- The cowboy-server crate starts the **cowboy-controller** log context
  in [server.rs](../components/server/src/server.rs). The
  [Machine](../components/machine/src/machine_cli.rs) starts
  **cowboy-machine** in its own state directory. On Workshop, matrix.service
  sends stdout to the journal and stderr inherits it. The unit view
  cannot establish coverage of remote Machines or workers.
- [Capture](../src/logs/capture.rs) formats plain stderr with EnvFilter
  and slow-log filtering. Its independent LogLayer retains cowboy targets
  at INFO through ERROR with registered fields and event names. Local
  evidence and delivery have separate loss boundaries under
  [req-v10001 through req-v10003](../specs/domains/observability/telemetry-and-logs.md).
  Runtime counts local writer starts, process failures and observed
  provider requests by code. HTTP failures and incomplete streams use
  error severity. Check local loss markers before comparing populations.
- [SQLite observation](../components/sqlite-observe/src/hooks.rs) feeds
  [local snapshots](../src/logs/sqlite_metrics.rs) directly. The outliers
  plan takes maxima of numeric `sqlite.hold_ms` and `sqlite.wait_ms`
  on `sqlite.lock.outlier` only. Check dropped outliers, busy counters and
  observation coverage in the [SQLite guide](design/sqlite-lock-observability.md).
- [ACP milestones](../src/acp.rs) supply ready and execution-retry counts.
  Track pairs native-spawn with ready by `cowboy.session.id` within
  60 seconds (256 keys). Use one service and one lifetime per session
  when interpreting elapsed wall time. Inspect track_loss and retries.
  Reused IDs can pair different attempts.

## Schema follow-ups

Clio's directory scan reported zero rows for the last hour under
`/var/lib/matrix/logs`, which contains Matrix SQLite OTLP segments.
Use Matrix log queries for that store. The synthetic stream exercises
Clio's projection of code and flat dotted fields. It does not demonstrate
a live SQLite reader. Adding tracing fields alone would leave the journal
projection unchanged, so this suite changes no emitter or delivery policy.

Validate severity extraction from the tracing prefix at journal ingestion.
Separately test a local, allowlisted Matrix query projection into Clio
with event name, service, level, numeric durations and a local correlation
key. Verify field types, loss markers and population parity against Matrix
queries before using structured results. Keep SQLite evidence local and
exclude bodies, raw SQL and credentials.
