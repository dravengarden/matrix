# SQLite lock observability (`sqlite-observe`)

Status: design rev 3 (after design review rounds 1–2), phase 1 (observe only).
Owner: Matrix Controller store.

## Problem

On 2026-12-09 (11:16–13:20 UTC, Workshop) Desktop prompt confirmation
(`delivery_confirmed`, send → durable queue confirmation) reached p95 10.6 s
and max 27.2 s (n=27) while local persistence stayed under 300 ms. In the same
windows the Controller journal logged 55 sqlx `slow statement` warnings
(1–7 s) for trivial single-row statements, e.g.
`UPDATE machines SET status … WHERE status='reconnecting' …` (26×, often
`rows_affected=0`) and `UPDATE provider_account_registries SET revision=revision`
(16×, max 7.0 s). Elapsed values cluster at 1.03/1.23/1.43/2.03/3.03/7.03 s,
which matches SQLite's busy-handler sleep schedule. `matrix.service`,
`matrix-machine.service`, host fsync latency (p50 0.9 ms) and cgroup PSI were
all quiet at the time, so the stall is internal to the Controller. Machine
runtime frame writes then hit the 15 s `WEBSOCKET_FRAME_SEND_TIMEOUT`, both
Workshop and Studio Machine connections were torn down, and an in-flight prompt was
retained as a draft.

The existing evidence only shows **waiters**. Nothing records which
transaction **holds** the single SQLite write lock, for how long, what it did
while holding it, or what each waiter queued behind. This design adds that
evidence with negligible overhead and **no change to locking behaviour**.
Remediation (narrower transactions, a single-writer queue, decoupling the
Machine connection from runtime back-pressure) is a later phase chosen from
the data.

## Goals

1. Attribute write-lock **hold** time to a transaction origin, with a
   breakdown (statement count, SQL execution time, idle time).
2. Measure write-lock **wait** time per waiter and name the holder it waited
   behind.
3. Make pool saturation, `SQLITE_BUSY`/`SQLITE_BUSY_SNAPSHOT` failures and
   slow read-only statements visible.
4. Hot-path overhead < 1 µs per statement, < 2 % on a write micro-benchmark.
5. Bounded local volume: ≤ 2 MiB/day steady state, hard daily caps during
   incidents.
6. Standard OpenTelemetry data model, so Clio can read it without a
   proprietary SDK.

Non-goals: changing busy semantics, transaction scopes or pool size; logging
bound parameter values; per-statement log records; exporting to
VictoriaMetrics.

## Reading the bounded hold evidence

A completed hold's `idle_ms` is total hold minus measured SQL execution.
It is not CPU time: it can include SQLite busy waits within the hold and
application work, result delivery, task scheduling or worker handoff between
statements. The largest completed hold retained in the existing five-minute
used-pool marker also carries the longest *completed* PROFILE-to-next-STMT
gap and the two sanitized fingerprints and compile-time source sites when
available. The optional next-dispatch duration bounds first poll of the
next execution through its trace start; it is not a pure scheduler or
SQLite execution measurement. A multi-statement execution or missing span
cannot establish that phase. A final close without another traced statement
does not invent an endpoint.

Action time starts once the observing connection handle is acquired.
`action_setup_ms` now measures that preceding handoff separately from the
action body. Both are subsets of the idle interval, not additional hold
duration. These fields ride the capped outlier and independent peak marker
records; there is no per-statement evidence stream and no change to the
busy schedule or writer fences.

## Crate and safety boundary

A new crate `components/sqlite-observe` owns all FFI. It is the only crate
with `#![allow(unsafe_code)]` (documented exception to the workspace
`unsafe_code = "deny"`), pins `libsqlite3-sys` to the version sqlx already
links (bundled), and exposes only safe APIs. Every `extern "C"` callback body
is wrapped in `std::panic::catch_unwind`; a caught panic disables observation
for that connection and never unwinds into SQLite.

Hooks are installed from `SqlitePoolOptions::after_connect` on the main
database pool (`components/store/src/store/sqlite.rs::connect`) through
`conn.lock_handle().await?.as_raw_handle()`. Other SQLite pools may opt in
later.

### Per-connection state and lifetime

State is `Arc<ConnState>` shared by the SQLite callbacks (raw pointer from
`Arc::into_raw`) and a pool registry used by the snapshotter. All fields the
snapshotter reads are atomics. Teardown:

- `SQLITE_TRACE_CLOSE`: guarded by an `AtomicBool closed` (repeat close calls,
  e.g. after an `SQLITE_BUSY` close, are no-ops). It clears every raw hook
  installed by this crate (`sqlite3_trace_v2`, `sqlite3_busy_handler`,
  `sqlite3_rollback_hook` → NULL; legal under SQLite's recursive
  `db->mutex`), CAS-clears the holder slot if this connection owns it, and
  only then drops the callbacks' `Arc` reference. Because the rollback hook is
  cleared before `sqlite3RollbackAll` runs during close, no callback can
  observe freed state.
- The registry holds a `Weak<ConnState>`; the snapshotter skips dead entries.

## Busy handling (behaviour-preserving)

`sqlite3_busy_handler` replaces `busy_timeout(15s)`. The handler reproduces
SQLite's `sqliteDefaultBusyCallback` exactly: the same delay table
(1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50, 100 ms, then 100 ms) and the same
**count-based** cumulative planned-sleep limit (`totals[count]`), not wall
clock, so retry counts match SQLite.

The timeout is a per-connection `AtomicU32` (default 15 000 ms). Because a
custom busy handler makes `PRAGMA busy_timeout` read 0 and a later
`PRAGMA busy_timeout = N` reinstalls SQLite's default handler, **no code may
issue `PRAGMA busy_timeout` on an observed connection**. The one existing user,
`components/store/src/store/managed_calls/wait_observation.rs` (save → 250 ms →
restore), is changed to a scoped guard
`sqlite_observe::BusyTimeoutGuard::new(&mut conn, 250ms)` that stores and
restores the atomic. If a connection is not observed (instrumentation failed),
the guard falls back to the current PRAGMA path. A test asserts that after the
guard drops, the handler is still the observing handler with 15 s.

The handler adds the time it actually slept to the current statement's
`busy_wait_ns` and, on **every** retry, samples the holder slot, keeping the
holder observed for the longest cumulative wait.

## Hold/wait state machine

SQLite hook order matters: `SQLITE_TRACE_STMT` fires at `OP_Init`, before
`OP_Transaction` takes the WAL write lock; `BEGIN IMMEDIATE` only clears
autocommit after locking; `sqlite3_commit_hook` runs before the WAL write,
fsync (`synchronous=FULL`) and lock release. Therefore:

- `TRACE_STMT` never opens a hold. It records a monotonic `Instant` start,
  resets `busy_wait_ns`, and hashes `sqlite3_sql(stmt)` into the current
  fingerprint.
- `TRACE_PROFILE` (statement finished; SQLite's own ns value is ignored,
  elapsed comes from the monotonic start), with `exec = elapsed - busy_wait`:
  - If no hold is open and `sqlite3_txn_state(db, "main") == SQLITE_TXN_WRITE`,
    open a hold with `start = now - exec` (lock acquired after the wait),
    `origin = origin label or this fingerprint`, and publish the holder slot.
    This covers `BEGIN IMMEDIATE` and the first write of a deferred
    transaction.
  - If a hold is open, add `stmt_count += 1`, `sql_exec_ns += exec`,
    `last_fingerprint = fp`.
  - If a hold is open and `sqlite3_txn_state(db, "main") != SQLITE_TXN_WRITE`
    (the statement was `COMMIT`/`ROLLBACK`, which completes after the WAL
    write, fsync and lock release), close the hold: `hold = now - start`,
    record it, and CAS-clear the holder slot only if
    `slot.conn_id == self.conn_id`.
  - Autocommit write (no hold open, transaction state none after the
    statement, `!sqlite3_stmt_readonly`): record `hold = exec` under its
    fingerprint. It is not published in the holder slot (it already finished);
    its waiters still see the longest-observed holder or "unknown/autocommit".
  - Waits: if `busy_wait > 0`, record a wait with the longest-observed holder.
- `rollback_hook` and `TRACE_CLOSE` are fallbacks that close an open hold.
- `sqlite3_commit_hook` and `sqlite3_wal_hook` are not used.

Idle-in-transaction time is `hold - sql_exec_ns`; a large value means the hold
spanned Rust `.await`s or pool waits, not SQL work.

### Busy failures and slow reads

`sqlite3_extended_errcode(db)` cannot be used inside `TRACE_PROFILE`: SQLite
runs the profile callback before it transfers the statement's result into
`db->errCode`. Instead:

- The busy handler sets a per-connection `busy_timed_out` flag when it gives
  up (returns 0). `TRACE_PROFILE` reads and clears it: it counts
  `busy_timeout` for the statement's fingerprint and skips the autocommit-hold
  branch, so a timed-out autocommit write never records a hold.
- `SQLITE_BUSY` and `SQLITE_BUSY_SNAPSHOT` that bypass the busy handler
  (deferred read→write upgrade) are counted where sqlx surfaces them: a store
  helper `sqlite_observe::observe_error(&sqlx::Error)` maps the
  `SqliteError` extended code (5 → `busy`, 517 → `busy_snapshot`) into the
  same counter. It is called from the main store's error conversion path, so
  every failed query is covered without per-call-site edits.

Any statement with `exec > 1 s` (including read-only `SELECT`s) produces an
outlier record, so disabling sqlx's slow-statement log loses nothing.

### Holder slot

One slot per database file: an `AtomicU64 seq` plus three `AtomicU64` fields
(conn id, fingerprint, start ns). Publish and clear can race (a previous
holder clears after SQLite already released the lock while the next writer
publishes), so writers are serialised on `seq` itself:

- Writer (publish or clear): loop `seq.compare_exchange_weak(s, s + 1,
  Acquire, Relaxed)` only while `s` is even (spin while odd; the critical
  section is a few stores). Inside, publish writes all fields; clear first
  re-checks `conn_id == self` and zeroes only if it still owns the slot. Then
  `seq.store(s + 2, Release)`.
- Reader (busy handler): read `seq` (Acquire), fields, `seq` again; retry if
  odd or changed, at most 8 attempts, then record holder "unknown". Readers
  never spin unboundedly.

## Attribution

### Fingerprints

Fingerprint = 64-bit fast non-cryptographic hash (e.g. `rapidhash`) of
`sqlite3_sql(stmt)` (the template with `?N` placeholders, no bound values),
computed directly in `TRACE_STMT` (~20–50 ns for 100–300 bytes). No
pointer-keyed cache, so no ABA misattribution when sqlx evicts or SQLite
finalizes statements. The ~70-byte normalised summary is copied into a fixed
`[u8; 80]` buffer in the per-connection fingerprint table the first time a
fingerprint is seen (published with an `AtomicU8` empty/writing/ready state).

### Origin labels

sqlx runs SQLite on a dedicated OS thread per connection and enters the
caller's `tracing::Span` there; Tokio task-locals do not cross. Origins
therefore use tracing: `sqlite_observe::origin("provider_accounts::renewals",
fut)` instruments `fut` with a span carrying the label, and a small
`tracing_subscriber::Layer` (registered in `src/logs/capture.rs`, not subject
to the `EnvFilter`) maintains a thread-local `&'static str` origin stack in
`on_enter`/`on_exit`. Callbacks read the top of that stack. Phase 1 labels the
`provider_accounts` transactions that share the
`UPDATE provider_account_registries SET revision=revision` first write, plus
the machine status writers.

## Hot path

Callbacks do: two monotonic clock reads, one hash, `Relaxed` adds into
pre-allocated `AtomicU64` log₂ histogram buckets in a 256-slot per-connection
fingerprint table (overflow → slot "other"), and seqlock writes for the
holder slot. No allocation, no locks, no I/O, no `tracing` calls. Outlier
candidates are written into a per-connection bounded lock-free ring (64
fixed-size entries; overwrite counted as dropped). A Tokio task every 60 s
drains rings and `swap(0, AcqRel)`s the buckets.

## Output and pipeline

### Local only

The Controller's OTLP egress (`src/metrics_egress.rs`) admits only
`cowboy.client.*`/`cowboy.wait_cache.*` and is not changed. These records are
written **only** to the Controller's local evidence store (`src/logs`), like
frontend performance data, and are read via `matrix logs` and
`diagnostics.*`. Required pipeline changes:

- `src/logs/data.rs`: an `Entry::metric` constructor for delta Histogram,
  delta Sum and Gauge points (OTel protobuf body, same schema as client
  aggregate rows).
- `src/logs/capture.rs`: a direct submission API used by the snapshotter, so
  nothing goes through the tracing `LogLayer` (which drops non-`cowboy`
  targets and unregistered fields).
- `matrix logs metrics` learns to aggregate OTLP histogram rows (bucket sums,
  p50/p95 from buckets); it currently reports `duration_count=0` for
  histogram metrics.

### Instruments (delta temporality for all Sums and Histograms)

Global, every 5 min, skipped when empty:

- `sqlite.lock.wait.duration` (histogram, `s`)
- `sqlite.lock.hold.duration` (histogram, `s`)
- `db.client.operation.duration` (histogram, `s`)
- `sqlite.busy.errors` (sum, `{error}`, attribute `sqlite.error` =
  `busy|busy_snapshot|busy_timeout`)
- `sqlite.outlier.dropped` (sum, `{event}`)
- `db.client.connection.count` (gauge, `{connection}`,
  `db.client.connection.state=used|idle`, `db.client.connection.pool.name`)
- `db.client.connection.saturated` (sum, `s`): seconds in the interval with
  zero idle connections, from a 1 s in-process sampler (pool `size()` and
  `num_idle()`), plus `db.client.connection.max_used` (gauge)
- `sqlite.db.size`, `sqlite.wal.size` (gauge, `By`, from `fs::metadata`),
  `sqlite.freelist.pages` (gauge, `{page}`, `PRAGMA freelist_count` from the
  snapshotter's own short read)

Common attributes: `db.system.name=sqlite`, `db.namespace` (file stem).

Per fingerprint, every 5 min, only fingerprints with wait > 50 ms, hold
> 100 ms or a busy error in the interval: top **5** by hold + wait, wait and
hold histograms only, attributes `db.query.summary`, `sqlite.fingerprint`,
`sqlite.origin`.

Outlier log records, `event = sqlite.lock.outlier`, when hold > 500 ms,
wait > 1 s or exec > 1 s: kind, holder and waiter fingerprints, summaries and
origins, `hold_ms`, `wait_ms`, `exec_ms`, `stmt_count`, `sql_exec_ms`,
`idle_ms`, `action_ms`, `last_fingerprint`, error code, connection ids.
`action_ms` attributes the elapsed non-SQL portable-account action (including
any scheduling while awaiting the action) to the holder. Subtract it from
`idle_ms` to estimate other idle time; this is not a CPU-time measurement.
Uninstrumented actions contribute zero; histogram rows are unchanged.

The used connection gauge carries `sqlite.observation.sampled_seconds`,
`sqlite.observation.observed_seconds` and `sqlite.observation.complete`.
Complete markers require five drains, a 295–305 s span, 295–305 sampled
ticks and every tick fully observed. A pool reservation still connecting
before its hooks are installed is not usable and does not invalidate a tick.
Disabled live hooks invalidate ticks; install failures are separately counted
and conservatively invalidate coverage for that pool's lifetime. The
overview still requires contiguous complete markers across the requested
window, including its boundaries, and reports dropped evidence separately.

The same used gauge carries one `sqlite.peak_hold.*` exemplar when a
completed hold longer than 500 ms was available in the five-minute
interval: its own origin/fingerprint/sanitized summary, hold/SQL/idle/action
duration and statement count. Select the largest candidate before per-minute
or per-day detail admission, rather than spending the entire day's detailed
outlier allowance on early contention. This adds no metric rows or log
events. In the overview, `sqlite.peak_holders` exposes up to three highest
retained exemplars, with observation and interval-end timestamps, restricted
to the requested observation window. These are not a proof of the true
maximum when a ring, sampler or evidence store lost observations; an empty
list (including from an older Controller) is not proof of no long holder.
The existing drop counters, daily caps and completeness checks remain.

sqlx slow-statement logging is turned off for the observed pool in the same
release that makes the outlier path live.

### Volume

Rows are ≈ 0.5–0.7 KiB each. Global: ≤ 13 rows × 288 intervals ≈ 1.8–2.6 MiB
per day worst case, typically less because empty histograms are skipped.
Hard daily caps enforced by the snapshotter, counted in
`sqlite.outlier.dropped`: per-fingerprint rows ≤ 1 500/day (≈ 1 MiB),
outlier records ≤ 500/day and ≤ 30/min (≈ 0.4 MiB). Worst case ≈ 4 MiB/day,
≈ 28 MiB over the 7-day / 128 MiB store.

## Clio and Matrix integration

- Clio stays SDK-free. Its repository documents the `sqlite.*` names and the
  local-store row shape in `docs/otel-mapping.md`, and adds a "SQLite
  contention" recipe to `docs/runbook.md` that reads the evidence through
  `matrix logs query/metrics` (or `clio query --file` on an export). Nothing is
  pushed to `clio serve` in phase 1.
- Matrix adds a `sqlite` section to `diagnostics.observability_overview`
  (top holders by origin, top waiters, busy errors, pool saturation seconds,
  outlier/dropped counts) and a step to the built-in `perf` skill: check
  SQLite contention before attributing slow confirmations or Machine
  disconnects to the network.

## Verification

- FFI tests on real bundled SQLite, deterministic where timing matters:
  - busy handler delay table and count-based limit equal SQLite's default;
    retry count identical to `busy_timeout(15000)` for the same contention;
  - `BusyTimeoutGuard` restores the observing handler and 15 s; a static test
    rejects `PRAGMA busy_timeout` in store code outside the guard fallback;
  - `BEGIN IMMEDIATE` opens a hold at the BEGIN statement; a deferred
    transaction opens at its first write; read-only transactions never open;
    the hold closes after COMMIT and after ROLLBACK and includes the commit;
  - a waiter on a second connection records wait ≈ holder's remaining time
    and names the holder; a waiter that fails with `SQLITE_BUSY` is counted
    and never becomes a holder;
  - `SQLITE_BUSY_SNAPSHOT` (via `observe_error`) and busy timeouts (via the
    handler flag) are counted; a timed-out autocommit write records no hold;
  - holder slot: concurrent publish/clear stress test never yields a torn or
    stale holder and readers give up after 8 attempts;
  - idle-in-transaction (sleep between statements) is reported as `idle_ms`;
  - closing connections with an open transaction never touches freed state
    (stress test closing 1 000 connections mid-transaction);
  - an origin label propagates through sqlx's worker thread;
  - no bound values appear in any output; caps and ring overflow are counted.
- Overhead: 100 000-statement insert/update benchmark, hooks on vs off,
  < 2 % (numbers in the PR).
- Volume: simulated 24 h of steady and contended traffic stays within caps.
- Full gate: `nix develop -c just check-compact`.

## Rollout

Controller release. Lock behaviour is unchanged by construction; the busy
handler and the `wait_observation.rs` guard are the semantic risks and are
covered by the tests above. If `after_connect` instrumentation fails, the
connection keeps sqlx's normal `busy_timeout` and is counted as unobserved.
Observe one day of production traffic, then choose phase 2.

## Decisions from review rounds 1–2

- No `sqlite3_wal_hook` (it would displace SQLite's auto-checkpoint hook);
  WAL size is sampled from the filesystem.
- No `sqlite3_commit_hook`; hold close is detected via `sqlite3_txn_state`
  after the statement completes.
- No pointer-keyed fingerprint cache.
- Origins propagate via tracing spans, not task-locals.
- No VictoriaMetrics or `clio serve` egress in phase 1.
- Busy errors are not read from `sqlite3_extended_errcode` inside the
  profile callback; timeouts use a handler flag, other busy codes use
  `observe_error` on sqlx errors.
- The holder slot uses CAS-acquired writers on the seqlock sequence and
  bounded reader retries.
