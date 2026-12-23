---
description: Read Matrix Evals metrics, session exemplars and ledger health.
---

# Matrix Evals

## Ledger health

Call `control.read` with
`{"name":"evals.health","input":{},"selection":{"describe":false}}` or send
`GET /api/evals/health`. The read requires an Operator or Owner. HTTP also
accepts an admin session with Operator or Owner privileges.

The `matrix.evals.health/v1` response includes ledger backend, fact row count
and SQLite file size when available. Capture totals count this Controller
process. The 24-hour capture counts come from persisted capture intervals.
Each projector reports elapsed milliseconds since its state was recorded,
the number of projected rows and its last error code, if any. `facts_24h`
counts by family using fact observation time. Only families with rows appear.
The rollup watermark and pending-work counts report processing progress.
Session-daily coverage lists materialized or sealed UTC ranges and reports
late facts and facts without a session incarnation. The registry and schema
fields describe active packs and supported fact families. Lane totals use
the preceding 24 closed UTC hours and estimate p95 lag from log2 histograms.

`evals.mode` is an operator-host setting that takes effect on restart.
In `off` mode the read reports process counters and empty ledger diagnostics.
In `monitor` and `full`, the Controller folds dirty closed hours every five
minutes and merges their daily totals from hourly data. Retention removes
expired raw facts, account-window observations and hourly rollups. Daily
rollups are kept. Account windows without a numeric `usedPercent` are skipped.

If hourly retention removes an hour from a day that still accepts raw facts,
its contribution stays available to that day's totals until the day closes
to late facts.

## Copy in Vela

`--evals-vela-url` (`MATRIX_EVALS_VELA_URL`) names a Vela collector on the
same host, for example `http://127.0.0.1:4318`. Only `http` on a loopback
address is accepted. In `monitor` and `full` mode the Controller then sends
every fact to it as an OTLP log record: service `matrix-evals`, event
`matrix.eval.fact`, the envelope as plain attributes, dimensions as
`dim.<name>` and measures as `measure.<name>`. The first run sends all
retained facts. A fact is sent about one minute after the ledger takes it.

The ledger is the record. Matrix never reads the copy, and digests and
account-window reset times are not in it. `evals.health` lists the copy as
projector `copy.vela`; error `delivery` means that the collector refused a
batch or did not answer, and the Controller tries that batch again.

Give the stream `sync_interval = "0s"` in Vela, so an accepted batch is on
disk before the position advances, and a `max_age` of 365 days.

## Metric registry

`evals.registry` (`GET /api/evals/registry`) lists the metric declarations
from active Controller packs in `monitor` and `full` mode. Both reads
require an Operator or Owner. Registry pages default to 20 declarations
and accept `limit` up to 50 and `detail=compact|full`. Repeat the same
parameters with `next_cursor` to continue. A change to the active pack
digest invalidates the cursor. Retired declarations remain visible in
the registry.

An admin Operator selects a signed pack by exact version and artifact
digest in the Controller's Plugin host activation policy. Removing its
pin and restarting the Controller removes its metrics. Recorded facts
remain in the ledger. Publishing additional versions leaves the active
generation unchanged. Registry diagnostics list selected packs that
failed validation.

The first-party `evals-cache`, `evals-tools`, and `evals-mcp` packs include
interactive sessions and managed children. Their p95 estimates use log2
histograms, so they have bucket resolution. The MCP pagination metric uses
the captured `calls.result` operation, and both p95 guardrails are
descriptive in v1.

## Session exemplars

`evals.exemplars` (`GET /api/evals/exemplars`) returns session
identifiers and observation counts for the requested metric term. By default
it uses the numerator and the last seven days. Pass `side=denominator`
for a metric with a denominator, or narrow to a declared `dim` and `value`.
The server samples up to 20,000 of the newest matching visible facts and
orders session incarnations deterministically by hash. Product Operators
only receive sessions they can access. The result contains no session content.

Use the same filters with `next_cursor` to continue. The cursor pins the
time bounds and expires when the registry digest or rollup watermark changes.

## Metric reads

Use `control.read` with the action name and `input.query`, or send GET
requests to the corresponding `/api/evals/<action>` endpoint.

| Action | Query and result |
| --- | --- |
| `evals.overview` | Scorecard by domain, default 7 days and maximum 90 days. Use `include=sparkline` for compact trends. Deltas compare with the preceding equal window. |
| `evals.metric` | A metric declaration, summary and series. Use `by` for a declared stratum, `granularity=hour\|day\|auto`, and `include=series,distribution,control`. Log2 distributions are available for quantiles with `detail=full`. |
| `evals.compare` | Compare two windows or two values of a declared stratum. Changes run from A to B. |
| `evals.drilldown` | Ranked strata, excess share where defined, and eligible shrinkage estimates. Use the same filters with `next_cursor` to continue. |

The aggregate reads require an Operator or Owner and report installation-wide
aggregates. Modes `monitor` and `full` serve reads. In mode `off` these reads
return HTTP 409 with `evals_off`.

Resolved windows echo their UTC alignment and processing watermark. A
session-daily interval requires complete tier coverage for every family and
day of the window. When coverage is missing the daily tier supplies point
estimates for the whole window, subject to the statistic's requirements.
Hourly results supply point estimates. A per-session mean requires session
incarnations, so identity-free tiers report `session_identity_unavailable`.

Filters accept up to 16 CSV values each. A session-origin filter can narrow
the metric population. Compact responses are capped at 10 KiB and full
responses at 256 KiB. `omitted` reports response trimming and
`budget.exhausted` identifies affected estimates. A busy reader returns HTTP
429 with `Retry-After: 2`.
