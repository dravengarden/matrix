# Storage

cowboy is an **event-sourced stateful daemon**: growing event logs, mobile
pagination, restart recovery. Persistence is optional and selected by
`--database-url`: PostgreSQL (`postgresql://...`) and SQLite (`sqlite://...`)
implement the same stable `Store` API. With no URL the daemon runs fully
in-memory and forgets on restart. The deployed Workshop service continues to use
its service-private PostgreSQL database. The legacy `--postgres-url` and
`MATRIX_POSTGRES_URL` spellings remain accepted for deployment compatibility.

Regenerable Code review data is intentionally separate from durable product
state. Saved files and lazy directory pages use the bounded Workshop-local
`data_dir/code-cache` SQLite/CAS store described in
[13-code-review.md](13-code-review.md). It can be deleted without losing user
state; Zed owns unsaved buffers.

## Write-behind

The Hub never blocks on the database. Its process-local `StoreSink` admits
`StoreWrite` intents into one mutex-protected FIFO; a background **writer task**
drains batches, reduces high-frequency events, and executes the corresponding
`Store` operations. Capacity admission, enqueue and refund use the same lock.
There are no detached capacity-waiting tasks that can reorder accepted writes
or escape the queue's bounds.

Normal admission is bounded by 8,192 intents and 8 MiB of estimated payload.
One additional byte lane admits a single oversized intent, up to 64 MiB, inside
the same FIFO and count limit. It does not consume ordinary byte capacity, so
one 16 MiB update does not reject the small events immediately following it.
Non-streaming lifecycle/permission and metadata writes can use another 64 count
slots and 256 KiB of bytes when the normal budget is exhausted. These are finite
reservations, not priority scheduling or unlimited bypasses. A second queued
oversized intent is refused until the first has been dequeued.

The writer stops gathering at 256 intents or an estimated 8 MiB, allowing the
one intent that crosses that threshold; an oversized first item runs alone.
Queue budgets exclude the writer's current batch, reducer and Hub hot tail;
they estimate payload size, not total process RSS. Attachments and private
settings count too. `cowboy_persistence_pending{,_bytes}` measure only intents
still in the FIFO, not database commit acknowledgements.

True exhaustion, admission after close, a receiver dropped without draining,
or a batch that exhausts four retries marks persistence degraded through
`/healthz` and `/api/metrics`. Degradation stays sticky for that Controller
process, even after the queue drains. This is bounded write-behind, not lossless
buffering under arbitrary overload. Admission errors report closed reasons and
event coordinates, never event/attachment/setting payloads.

```mermaid
flowchart TB
    HUB["Hub.push(Event)"] --> CH["StoreWrite FIFO<br/>(count + byte reservations)"]
    CH --> WR["batch + reduce + retry"]
    WR --> STORE{"Store facade"}
    STORE --> PG[("PostgreSQL")]
    STORE --> SQ[("SQLite")]
    PG --> RST["load_all() on boot"]
    SQ --> RST
    RST --> HUB

    style HUB fill:#eef2ff,stroke:#6366f1
    style PG fill:#fef9c3,stroke:#ca8a04
    style SQ fill:#fef9c3,stroke:#ca8a04
    style RST fill:#dcfce7,stroke:#16a34a
```

Writes normally land within milliseconds. On SIGTERM the HTTP/WS server closes
connections and waits up to ten seconds for the writer to drain. Closing
admission retains all already-accepted FIFO entries for that drain. A hard crash can
still lose the latest in-memory batch; synchronous token-path writes would couple
live fan-out latency to storage, so cowboy keeps that window observable and bounded.
Restarting starts new health counters; it cannot establish recovery of previously
rejected intents. See the [admission repair](../persistence-admission.md).

## Schema

Each backend starts from one immutable SQLx baseline: PostgreSQL uses
`migrations/0034_baseline.sql`, while SQLite uses
`migrations/sqlite/0008_baseline.sql`. Each baseline preserves the former
incremental statements in their original order, so fresh-database defaults,
data normalization, constraints, and indexes remain identical.

Later schema changes append backend-specific immutable migrations after those
baselines. They never rewrite the consolidated files, and both backend
histories advance together through the shared storage contract.

Before applying the consolidated baseline, Matrix recognizes only the complete,
checksum-verified predecessor histories (PostgreSQL 1–33 and SQLite 1–7).
Those databases receive the new baseline marker without replaying schema or
data statements. A partial or modified predecessor ledger fails closed.
Fresh databases also receive compatibility ledger rows for the predecessor,
allowing the immediately previous controller binary to roll back safely.

The writer UPSERTs consecutive message/thought chunks into their first sequence
row, folds tool updates into the initial call, and stores only the sequence
watermark for usage/session-info telemetry. Live WS clients still see every
frame. On restore, only the latest 1,000 rows within the serialized-byte cap per
session enter the Hub; older rows stay in the durable Store and are loaded
through cursor-addressed pages of at most 64 events.
Native Postgres fits this better than a Timescale hypertable: reads and
uniqueness are keyed by `(session_id, seq)`, while the actual cost was redundant
large JSON payloads rather than time-range scans.

SQLite starts from the equivalent current schema in
`migrations/sqlite/0008_baseline.sql`. Its timestamps are Unix milliseconds and
JSON is validated TEXT. WAL, foreign keys, a five-second busy timeout, and a
small connection pool make it suitable for one Matrix controller. A SQLite file
must never be shared by multiple controllers or placed on a network filesystem.

## Store API surface

The rest of Matrix calls only the backend-neutral `Store`; its private enum
dispatches to `PostgresStorage` or `SqliteStorage`. `StoreWrite`, the reducer,
retry behavior, DTOs, pagination, and error contracts do not expose the backend.

`load_all()` returns every session's metadata + hot event tail + total event
count + queue/drafts for compatibility callers. Controller startup uses the
separate metadata index and selective bounded-tail reader. SQLite obtains last activity from a
partial event index maintained on event writes, rather than decoding payloads
on restart. Index construction is a one-time migration scan. The eager tail reader remains a compatibility API during the [lazy residency migration](../../specs/domains/execution/session-residency.md).
Mutations mirror the `StoreWrite`
variants: `insert_session`, batched event UPSERT, `update_status`, `update_title`,
`update_agent_session_id`, `delete_session`, `update_pending`,
`update_session_order`, and Mobile review state. `purge_deleted()` hard-deletes
soft-deleted rows. The legacy `auto_resume`, confirm-verdict, and judge-run
columns remain deliberately ignored so rollback can still read the
consolidated schema.

The `settings` table stores only the Hub settings registered in
`src/core/settings_keys.rs` (admin/auth policy, the dormancy clock, and
per-session Provider auto-update opt-ins); both backends refuse other keys on
write and skip them on load, so retired product settings stay ignored. The Hub
never enqueues an unregistered key, because the deterministic rejection would
exhaust the writer's retries and mark persistence degraded. A new key must be
added to the registry and its `examples()`, which the backend round-trip tests
exercise.

## NUL-byte stripping

Postgres `jsonb`/`text` reject `U+0000`, but agent stdout occasionally carries
stray NUL bytes. `strip_nul()` / `strip_nul_str()` drop them before write so one
bad byte can never poison a row's durability — a row that would otherwise fail to
insert is kept (minus the NULs) instead of lost.

## Retention

Deletes are **soft** (`deleted_at` stamp), so a mis-tap is recoverable. A
**purge sweeper** (`run_purge_sweeper()`, first sweep 60s after the HTTP/WS
listener binds, then every 6h) hard-deletes sessions past a
3-day retention window. `/api/metrics` exposes storage/session/RSS values plus
persistence queue, drop, and failed-batch counters.

## Why not file-as-truth (the omega rule)

omega is a near-stateless config panel, so file-only fits it. cowboy's
access pattern — high-rate streaming appends, paginated reads, search, restart
recovery — is exactly a database's job. A pure-file fallback (`events.jsonl` +
`meta.json` per session) is possible, but pagination and search would then be
hand-rolled. A relational backend earns its place here; PostgreSQL remains the
production default, while SQLite removes that operational dependency for a
single-controller deployment.

Provider usage rows are the durable, queryable product ledger for both
interactive DeepSeek requests and cache-protection attempts. The
`request_purpose` column keeps those populations disjoint in every aggregate;
background attempts have their own token, outcome, duration, and cost fields.
Both backends store only content-free dimensions and keyed fingerprints. Exact
request snapshots remain bounded gateway memory and are lost deliberately on
gateway restart. VictoriaLogs continues to own high-volume process evidence,
while the Logs UI derives compact cache-protection audit rows from the durable
usage ledger and loads details lazily.
