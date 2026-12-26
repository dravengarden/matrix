# Signal views

Run `nix develop -c just check-actors actors/signal-views` from the root.
This builds an unsigned Pack for tests. The upgrade overview goes first.
Production continues to use the Rust readers and projections. Retire each
Rust projection in a separate change after its host integration is ready.

## Window size blocks replacement

The Rust reader accepts up to 65,536 points per window (`WINDOW_POINTS`).
The view contract accepts 4,096 points per window (HTTP 422 above that
limit), and the whole request must fit in 1 MiB (HTTP 413 otherwise).
The view cannot replace Rust until the host can handle larger windows
without losing evidence or changing coverage and verdicts.

## Calling the worker

`POST /view` accepts one resolved snapshot in `{nowMs, facts: [snapshot]}`
and returns `{tag, value}`. The tag selects a view in [contract.tsp](contract.tsp).
Empty facts return the empty digest. The offline replay route only accepts
the empty fixture. Only answers can carry finite fractions. Counts and
timestamps are safe nonnegative integers. Bodies are limited to 1 MiB.

Rust must resolve the query and authorize, filter and redact facts before
the call. It retains file and database reads, the incident journal floor,
trace proofs, cursor issuance, admission, durable triage and notice delivery.
Never pass owner tags, deployment secrets, raw logs or private trace bindings.

| View | Host projection |
| --- | --- |
| `overview` | Histogram points in scan order with integer bucket counts, 22 modern or 15 legacy. Replace each page identifier with a request-local ordinal shared by retries. Optional sections supply scoped UI and incident rows plus space reserved for host metadata. |
| `latency`, `locks` | Half-open windows for find, top, series and compare. Supply the resolved baseline separately. Lock groups have integer summed nanoseconds and return seconds for sum. |
| `catalog`, `targets`, `spans` | Visible inventory and provider availability. For authorized spans use a request-local binding label per correlation, session, agent and context generation, or null for unbound. |
| `ui`, `anomaly_page`, `find` | Rollups or a scoped newest-first page. Supply an opaque continuation per item when fitting the UI response. |
| `incidents`, `journal` | Redacted, newest-first rows. The overview includes the right edge. The performance query excludes it. Supply the floor flag before filtering to the requested window. |
| `digest` | Ordered days with source inventory and caller-visible rows, notice state, policies and triage. Use the same opaque finding key across days and triage. |

The Pack returns typed projections. Trend and series points have named
fields and SLO dimensions are under `labels`. A future host adapter must
map them to the public tuples and flattened fields, join storage and
query metadata, recheck final sizes, and preserve evidence limits.
Do not present an incomplete input as a complete scan.

[Recorded exchanges](tests/recorded.json) are synthetic Rust test cases.
The performance tests also read the Rust golden fixture and check the local
budget constants against the production contract. No stored state exists.
