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
`vela` says whether the reads work: `configured`, `readable`, an `error` code,
the facts that were not sent yet and the age of the oldest one. All other
fields come from the ledger, so the page also works when Vela does not. Lane
totals are for the last 24 hours and estimate p95 lag from log2 histograms.
The registry and schema fields describe active packs and supported fact
families.

`evals.mode` is an operator-host setting that takes effect on restart.
In `off` mode the read reports process counters and empty ledger diagnostics.
Account windows without a numeric `usedPercent` are skipped.

`evals.sqlite` also has the cache facts of each turn (`turn_cache_facts`) and
of the MCP calls of experiments. The fact of a turn is written right after the
turn. When that fails, the next start adds it from the transcript. A clear or
purge first writes the missing facts of its session. When `evals.sqlite` cannot
take them, it writes them to the table of the same name in the main database.
Each start copies the tables of the main database, which otherwise have only the
rows of earlier releases.

The facts of MCP calls stay until their retention ends, also after a purge of
the session. They have the id of the session, but no text.

In `monitor` and `full` mode a clear or purge first projects the remaining turns
of its session to Evals facts. These have no place in the main database. While
`evals.sqlite` cannot be read or written, such a clear or purge fails and deletes
nothing. It works again when the file does.

## Facts in Vela

The Controller writes facts to its ledger (`evals.sqlite`), sends
them to a Vela collector on the same host, and computes every number of the
reads below from the facts in Vela. There are no local rollups.

| Setting | Meaning |
| --- | --- |
| `--evals-vela-url`, `MATRIX_EVALS_VELA_URL` | Collector that gets the facts, for example `http://127.0.0.1:4318`. Only `http` on a loopback address. |
| `--vela-data-dir`, `MATRIX_VELA_DATA_DIR` | Data directory of that collector, the same setting as for the [UI logs](telemetry-plugins.md). The Controller needs to read it. |
| `--vela-bin`, `MATRIX_VELA_BIN` | Program that reads it, default `vela`. |
| `evals.raw_retention_days` | Days that a fact stays in the ledger after it was written, default 14. Applies only to facts that were sent. |

In `monitor` and `full` mode the Controller sends every fact as an OTLP log
record: service `matrix-evals`, event `matrix.eval.fact`, the envelope as plain
attributes, dimensions as `dim.<name>` and measures as `measure.<name>`. A
fact is sent a few seconds after the ledger takes it.

A fact that was not sent is never deleted. Without a collector the ledger grows
without limit. `evals.health` lists the sender as projector `copy.vela`; error
`delivery` means that the collector refused a batch or did not answer, and the
Controller tries that batch again. Release markers always stay in the ledger,
and so do the ids of sessions and the keyed hashes of user texts, because
later facts depend on them.

Give the stream `sync_interval = "0s"` in Vela, so an accepted batch is on
disk before the position advances, and a `max_age` of 365 days. The reads
start `vela sql`, at most three at a time together with the reads of the UI
logs, each with four threads, 512 MiB of
memory and what is left of the 15 seconds that a read may take. An answer is
used only if Vela calls it complete. Too many rows for one answer make the
Controller split the time. Everything else is an error with HTTP 503:

| Code | Meaning |
| --- | --- |
| `evals_vela_not_configured` | No data directory is set. |
| `evals_vela_unavailable` | The program did not start, or could not read the store. |
| `evals_vela_timeout` | The read ran out of time. |
| `evals_vela_incomplete` | Vela skipped data, or does not have a fact that was sent to it, for example because the directory is wrong. Also when a window starts before the oldest day that Vela keeps after it deleted older ones. |
| `evals_vela_too_much` | The answer has too many rows also after splitting. |

Capture, projection and turns do not depend on Vela.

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
All matching facts of the window, at most 90 days, count. Session incarnations
are ordered deterministically by hash. Product Operators
only receive sessions they can access. The result contains no session content.

Use the same filters with `next_cursor` to continue. The cursor pins the
time bounds and expires when the registry digest or the watermark changes.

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

Resolved windows echo their UTC alignment and processing watermark. A window
has at most 365 days, and an exemplar window at most 90 days. Daily and hourly
series both have confidence intervals where a bucket has enough sessions.
Control limits need the 28 days before the window, so a window that reaches
back almost a year has none (`short_baseline`). A response may be up to 15
seconds old.

Filters accept up to 16 CSV values each. A session-origin filter can narrow
the metric population. Compact responses are capped at 10 KiB and full
responses at 256 KiB. `omitted` reports response trimming and
`budget.exhausted` identifies affected estimates. A busy reader returns HTTP
429 with `Retry-After: 2`.
