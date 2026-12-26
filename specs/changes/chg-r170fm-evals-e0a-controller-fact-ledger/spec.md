# Matrix Evals E0a: Controller fact ledger

## Context

Phase E0 of the approved umbrella `chg-1sq9ck` (`specs/changes/chg-1sq9ck-matrix-evals/spec.md`,
sections "Optionality and extension boundary", "L0 — Fact ledger",
"Migration / Compatibility") is split in two because its Machine lane needs a
full Machine release and maintenance acceptance (`AGENTS.md` deploy section):

- **E0a (this change)** — Controller only, shipped by a Controller release:
  mode switch, ledger storage in both backends, non-blocking Controller
  capture, durable-source projectors, rollups, retention, release markers,
  account windows, Controller-visible prompt footprint, `evals.health`.
- **E0b (later change)** — protocol 75 Machine telemetry frame, per-Provider
  request observers (Codex, Antigravity, Matrix Pi stderr `model_request`
  lines), worker outbox loss counting, worker-side memory-injection footprint.

Facts established at `639d4c524` (paths relative to repo root):

- Durable MCP fact writes are awaited on the response path and only for
  experiment-assigned sessions: `actions.rs:765-781` (execute),
  `experiments_runtime.rs:73,154-169` via `agent_api.rs:155` (read),
  `memory_relay.rs:145,203,319-322` (relay). Store insert:
  `components/store/src/store/experiments/queries_store.rs:612`.
- `normalize_inner_op` (`components/store/src/store/experiments/telemetry_types.rs:198-285`)
  lacks `skills.load`; `skills.load` reaches `record_cowboy_read_telemetry`
  through `observed_ops` (`skills_reads.rs:82`).
- The Clio capture choke point (`src/logs/capture.rs:95`) drops undeclared
  fields and has no per-session id on the Controller, so eval capture uses
  typed hooks at emitter sites instead.
- Templates: bounded channel `components/store/src/store/cache_events/collector.rs:11-61`
  (no drop counter) and loss accounting `src/logs/capture.rs:80-133,614`;
  projector `run_turn_cache_backfill` (`components/server-runtime/src/server.rs:515`,
  store side `turn_cache_facts/queries.rs:893-1058`); pruning
  `run_purge_sweeper` (`components/server-runtime/src/server.rs:412-436`);
  second SQLite file `components/store/src/plugin_storage.rs:296-345` and
  `store/core_security.rs:298-345`.
- `store::copy` requires the PostgreSQL base-table set and the main SQLite
  set to equal `TABLES` (`components/store/src/store/copy.rs:18-169,321-457,577`).
- `Store::retained_session_ids()` is one UNION on the main pool
  (`store/session_metadata.rs:112`; caller `startup_restore.rs:40`).
- Latest migrations: PostgreSQL `0126_session_agents.sql`, SQLite
  `0101_session_agents.sql`; checksums registered in `src/migration_policy.rs`
  (`PUBLISHED_POSTGRES_MIGRATIONS` :12, `PUBLISHED_SQLITE_MIGRATIONS` ~:386).
- Config fields: `src/config/schema.rs` (`Key` consts + `SERVICE_FIELDS`),
  example regenerated with `cowboy config init --print`, tests
  `src/config/tests.rs:60-90,510`; operator-only predicate
  `src/config/experiments_spec.rs:17`.
- Request evidence already durable on the Controller: Claude Code
  `session_cache_events(kind='request_observed')` (`src/remote_runtime/cache_events.rs:39`);
  DeepSeek-gateway Providers `provider_usage_events`. Codex, Antigravity and
  Matrix Pi request evidence is E0b.

- Placement facts that constrain the design: `clear_conversation` lives in
  `components/store/src/store/session_metadata.rs:251-378` (PG) and
  `components/store/src/store/sqlite/session_metadata.rs` (SQLite);
  `purge_deleted` in `components/store/src/store/session_lineage/{pg.rs:680,sqlite.rs:656}`;
  the `cowboy` crate (`src/`) cannot depend on `cowboy-server-runtime`;
  shared code reaches the server through `src/controller_hooks.rs`. The
  existing capture precedent `store::cache_events::run` lives in the store
  crate and is started from `startup_restore.rs:486`.
- `managed_agent_calls` has no completion-time column (`0058`, `0062`,
  `0086`–`0088`); `runtime_incidents` rows are upserted in place
  (`updated_at` PG / `updated_at_ms` SQLite, unindexed).
- Named Provider account usage is collected in
  `components/server-accounts/src/server/provider_accounts/usage.rs`
  (`refresh_owned` :769, `collect` :1018, `run` :1123); `src/usage.rs` only
  serves retired legacy cards. Limit payloads are
  `rate_limits.<limit_id>.{limitName, primary|secondary: {usedPercent, resetsAt}}`
  (`components/machine/src/machine_plugins/native_usage/named_native.rs:741-995`).
- Gates an executor will trip: `tools/check-session-mutation-inventory.ts`
  (writer-verb calls from `src/` and `components/server*/src/` into store
  functions are inventoried in `tools/session-mutation-inventory.json`),
  `tools/structure-baseline.json` (already-over-limit files such as
  `components/store/src/store.rs`, `copy.rs::postgres_to_sqlite`,
  `actions.rs::execute`, `control.rs::dispatch|route`, `src/usage.rs` must
  not grow), `flake.nix:192-198` hand-lists `models/*` files,
  `contracts/agent-api-coverage.json`, `docs/INDEX.md` (`just docs-index-check`),
  route classification in `components/server-auth/src/server/http_policy.rs`
  (unclassified `/api/*` defaults to admin-only and is refused to MCP).

## Options & Trade-offs

| Decision | Chosen | Rejected and why |
| --- | --- | --- |
| Ledger storage | PostgreSQL: tables in the operational DB. SQLite: separate `evals.sqlite` beside the durable DB with its own migration ledger | SQLite main file: writer-lock contention (`req-v8rdhq`) |
| `store::copy` | Add `EVAL_LEDGER_TABLES`; PG set must equal `TABLES ∪ EVAL_LEDGER_TABLES`, main SQLite must equal `TABLES`, `evals.sqlite` must equal `EVAL_LEDGER_TABLES`; copy writes ledger tables into `evals.sqlite` | Skipping ledger copy: live-lane facts are not re-derivable |
| JSON columns | `TEXT` in both backends | `JSONB` breaks paired-migration textual equality (`req-6d2w4a`) |
| Capture placement | Capture collector, fact types and pure event→fact mapping live in the **store crate** (`components/store/src/store/eval_facts/`), reachable from `src/`, store hooks and every server crate | Server-runtime placement: unreachable from `src/` and from store pre-delete hooks |
| Capture tap | Typed `eval_facts::capture::emit` at emitter sites that hold session/call ids | Tapping `Capture::submit`: no session ids, undeclared fields dropped |
| `events` projection | Per-session watermarks, projected only up to each session's latest persisted `turn_end`, driven by dirty-session notifications plus periodic reconciliation | Global `(session_id, seq)` keyset: skips sessions sorting below the cursor and splits in-flight turns |
| Terminal delegations and findings | Captured live at `managed_calls/runner/outcome.rs` (record at hand); one-shot historical backfill over `managed_agent_calls` by `admission_order`; same deterministic `fact_id` in both | Continuous projector: table has no completion-time column and `revision` moves after terminal |
| Mode reload | `Reload::Restart`; the store holds an `evals_mode` atomic set at startup | Live: runtimes spawn at boot |
| Fact identity | Deterministic `fact_id` = hex(sha256(family ‖ "\x1f" ‖ canonical source key))[0..32]; inserts `ON CONFLICT DO NOTHING`; source keys fixed per family below | Random ids: replays duplicate |
| Repeat detection | `user_turn.text_key` = HMAC-SHA256(per-installation key, normalized text)[0..16 hex]; `repeat_of_prior` computed by the projector against the session's previous `text_key`s read from `eval_facts` | Plain hash: short texts guessable; in-cursor hash sets unbounded |
| Daily rollups | Merged from hourly rollups; hourly recomputed only for dirty closed hours newer than raw retention | Recomputing from raw: corrupts days whose raw facts were pruned |
| Mutation inventory | Each task updates `tools/session-mutation-inventory.json` for its own call sites; the planner resolves JSON merge conflicts at integration | Renaming store APIs to dodge the check |

## Decision

### Mode

`[evals] mode = "off" | "monitor" | "full"` (`Kind::Choice`, default `off`,
`Reload::Restart`). Also `evals.raw_retention_days` (Integer, default 90,
7..=365) and `evals.hourly_retention_days` (Integer, default 365, 30..=1825).
All `evals.*` keys are operator-host-only: extend the predicate in
`src/config/experiments_spec.rs:17-20` to `starts_with("evals.")` and the
matching test (`src/config/tests.rs` ~953). In E0a `full` behaves as
`monitor`. At Controller startup the mode is written into
`Store::set_evals_mode(mode)` (an `AtomicU8` on `Store`), which store-level
hooks read.

- `off`: ledger databases are created and migrated but receive no rows (no
  facts, no `lane_health`, no account-window snapshots, no pre-delete
  projection); no projector, rollup or release-marker job runs; existing
  experiment MCP facts are still written; `evals.health` reports
  `mode: "off"` from in-memory counters.
- `monitor`/`full`: all E0a lanes run.

### Storage (`components/store/src/store/eval_facts/`)

Ledger tables (identical DDL in PG `migrations/0127_eval_ledger.sql` and
`migrations/evals_sqlite/0001_eval_ledger.sql`, `BIGINT`→`INTEGER` only):

- `eval_facts(fact_id TEXT PRIMARY KEY, family TEXT NOT NULL, schema_version
  INTEGER NOT NULL, observed_at_ms BIGINT NOT NULL, ingested_at_ms BIGINT NOT
  NULL, lane TEXT NOT NULL, owner_user_id TEXT, session_id TEXT,
  session_created_at_ms BIGINT, agent_no INTEGER, session_origin TEXT,
  eval_trial_id TEXT, task_episode_id TEXT, turn_seq BIGINT, provider TEXT,
  provider_version TEXT, model TEXT, effort TEXT, account_id TEXT, machine_id
  TEXT, execution_mode TEXT, workspace_key TEXT, release_set_digest TEXT,
  config_digest TEXT, dims TEXT NOT NULL, measures TEXT NOT NULL)`; indexes
  `(family, observed_at_ms)`, `(observed_at_ms)`,
  `(session_id, session_created_at_ms, family)`, `(ingested_at_ms)`. No
  foreign keys.
- `eval_digests(digest TEXT PRIMARY KEY, kind TEXT NOT NULL, body TEXT NOT
  NULL, first_seen_ms BIGINT NOT NULL)`.
- `eval_projector_state(family TEXT PRIMARY KEY, cursor TEXT NOT NULL,
  rows_projected BIGINT NOT NULL, last_error_code TEXT, updated_at_ms BIGINT
  NOT NULL)`; `last_error_code` ∈ `store_unavailable`, `source_decode`,
  `ledger_write`, `timeout`, `other`.
- `eval_session_cursors(session_id TEXT, session_created_at_ms BIGINT,
  last_seq BIGINT NOT NULL, updated_at_ms BIGINT NOT NULL, PRIMARY
  KEY(session_id, session_created_at_ms))`.
- `eval_rollups_hourly` / `eval_rollups_daily(family TEXT, bucket_start_ms
  BIGINT, dims_key TEXT, dims TEXT, n BIGINT, stats TEXT, PRIMARY KEY(family,
  bucket_start_ms, dims_key))`; `stats` per measure: `count, sum, sumsq,
  min, max` and, for histogram measures, log2 bucket counts (all additive
  except min/max, which merge by min/max).
- `eval_rollup_dirty(family TEXT, bucket_start_ms BIGINT, PRIMARY KEY(family,
  bucket_start_ms))`.
- `eval_meta(key TEXT PRIMARY KEY, value TEXT NOT NULL)`; the HMAC key
  `user_text_hmac_key` (32 random bytes, hex) is created lazily on first
  use, never in `migrate()`.
- `eval_account_windows(account_id TEXT, provider TEXT, limit_id TEXT,
  observed_at_ms BIGINT, used_ppm BIGINT NOT NULL, resets_at_ms BIGINT,
  PRIMARY KEY(account_id, limit_id, observed_at_ms))` — normalized numbers
  only, no raw payload; ledger table (not the main store).

`EvalLedger` handle on `Store`:

- PG: main pool.
- SQLite file DB: pool on `<durable db dir>/evals.sqlite`, WAL,
  `synchronous=NORMAL`, busy timeout 5 s, **one writer connection** (all
  writes serialized through it, transactions `BEGIN IMMEDIATE` via the
  existing observed-sql helper) plus up to 3 read connections; sidecar and
  creation checks as in `core_security.rs:298-345`; own migration ledger as
  in `plugin_storage.rs:296-345`.
- SQLite in-memory main DB (tests): ledger uses a separate shared-cache
  in-memory database with `max_connections(1)`.
- `Store::close_for_test` closes the ledger pool.

API (names are the contract; writer verbs are expected and inventoried):
`insert_eval_facts`, `eval_projector_cursor`, `advance_eval_projector`
(cursor + facts in one transaction), `eval_session_cursor` /
`advance_eval_session_cursor`, `mark_eval_rollup_dirty`,
`upsert_eval_rollups`, `prune_eval_facts_before`,
`prune_eval_hourly_before`, `prune_eval_account_windows_before`,
`intern_eval_digest`, `eval_user_text_hmac_key`, `insert_eval_account_window`,
`eval_ledger_session_ids` (merged in Rust into
`Store::retained_session_ids()`), `eval_health_counts(since_ms)`.
`next_session_number()` is unchanged (session ids are random CR-13 ids; only
`retained_session_ids()` guards reuse).

`store::copy`: `EVAL_LEDGER_TABLES` lists every ledger table; PG base
tables must equal `TABLES ∪ EVAL_LEDGER_TABLES`; the main SQLite target must
equal `TABLES`; the `evals.sqlite` target must equal `EVAL_LEDGER_TABLES`.
Copy refuses an existing target `evals.sqlite`, clears `eval_meta` before
copying it, verifies row counts and `PRAGMA quick_check` on both files, and
deletes `evals.sqlite` (and `-wal`/`-shm`) on failure, mirroring
`copy.rs:419-568`. Migration immutability: add
`PUBLISHED_EVALS_SQLITE_MIGRATIONS` to `src/migration_policy.rs` with an
immutability test and a PG-vs-`evals_sqlite` DDL parity test for the ledger
tables.

### Families, vocabularies and fact identity (`eval_facts/families.rs`)

`enum Family`, `schema_version` 1 each. Dims are declared as `DimSpec`:
`Closed(&'static [&'static str])`, `Bool`, `Int`, `Hex16` (16 lowercase hex,
HMAC keys), `Token48` (`[a-z0-9._-]{1,48}`, for Provider-defined ids such as
limit ids and presets). Each family also declares `rollup_dims` (a subset;
never `Hex16` dims) and histogram measures. `EvalFact::validate` rejects
unknown keys or invalid values; producers map unknown vocabulary to
`"other"`.

| Family | Dims | Measures | `fact_id` source key |
| --- | --- | --- | --- |
| `turn` | `stop_reason`, `prompt_origin`, `renewed`, `compacted`, `resume_cause` | `input`, `uncached_input`, `cache_read`, `cache_write`, `output`, `reasoning`, `tool_calls`, `idle_gap_ms`, `duration_ms` | `session_id, session_created_at_ms, turn_end_seq` |
| `tool_call` | `tool_origin` (`native`,`matrix_mcp`,`zion_mcp`,`other_mcp`), `tool_kind` (ACP `ToolKind` + `other`), `tool_name` (Matrix/Zion MCP tool names, else `other`), `status` (`completed`,`failed`,`cancelled`,`unknown`), `retry_of_same_tool` | `duration_ms`, `response_bytes` | `session_id, session_created_at_ms, toolCallId` |
| `user_turn` | `after_cancel`, `length_bucket` (`0-31`,`32-255`,`256-2047`,`2048+`), `repeat_of_prior`, `text_key` (Hex16) | `latency_since_turn_end_ms` | `session_id, session_created_at_ms, first_chunk_seq` |
| `mcp_call` | `server`, `tool_name`, `mode`, `inner_op`, `status`, `error_code` (closed list from `telemetry_types.rs`, else `other`), `repeat_help`, `paginated`, `producer_kind` (no `subagent_id`, no `model_bucket`) | `bytes`, `duration_ms` | existing `(producer_kind, event_id)` |
| `skill_load` | `skill_id` (built-in catalog ids + `other`), `op` (`list`,`get`,`read`,`config`,`load`,`prompt`) | `bytes` | `session_id, event_id` |
| `delegation` | `purpose`, `preset` (Token48), `risk`, `state`, `error_code` (closed list from managed calls, else `other`), `verdict` (`approve`,`needs-attention`,`incomplete`,`other`,`none`), `event` (`started`,`refused`,`routed`,`preflight`,`finished`) | `total_tokens`, `uncached_input`, `output`, `wall_ms`, `findings` | `call_id or delegation id, event` (refused/routed without call id: `session_id, event, observed_at_ms`) |
| `review_finding` | `severity`, `has_location`, `path_key` (Hex16, not a rollup dim) | `line_start`, `line_end` | `call_id, finding_index` |
| `cache_event` | `kind` (session cache event kinds + `rollover_decision`,`rollover_first_turn`,`rollover_hibernate`,`rollover_digest`,`rollover_history_read`,`cache_opt_decision`), `outcome` (closed per source, else `other`) | `tokens`, `idle_ms` | durable: `session_id, event_id, kind`; live: `session_id, kind, event_id or observed_at_ms` |
| `execution_event` | `kind` (runtime incident kinds, else `other`) | `count` | `incident id` (first sighting only) |
| `capability` | `capability` (closed list from `capability_exposure.rs`), `outcome` (`refused`) | `count` | `session_id, capability, observed_at_ms` |
| `post_edit` | `stage` (`push`,`observation`,`followup`,`inspect`), `outcome` (closed, else `other`) | `delay_ms`, `diagnostics` | `session_id, stage, event id or observed_at_ms` |
| `llm_request` | `semantics` (`inclusive`,`exclusive`), `retention` (`5m`,`1h`,`unknown`), `source` (`claude_otlp`,`deepseek_gateway`) | `input`, `uncached_input`, `cache_read`, `cache_write`, `cache_write_5m`, `cache_write_1h`, `output`, `reasoning`, `duration_ms`, `request_bytes` | Claude: `session_id, event_id`; DeepSeek: `machine_id, producer_id, sequence` |
| `cost` | `grain` (`turn`,`request`), `price_status` (`priced`,`unknown_model`,`unknown_provider`) | `usd_micros` | source fact id |
| `account_window` | `limit_id` (Token48), `window` (`primary`,`secondary`), `phase` (`observed`,`reset`) | `used_ppm`, `expired_unused_ppm` | `account_id, limit_id, window, observed_at_ms` |
| `prompt_footprint` | `component` (`matrix_mcp_tools`,`matrix_mcp_instructions`,`session_preamble`,`renewal_preamble`,`memory_relay_recall`) | `bytes` | `session_id, component, observed_at_ms` |
| `release_marker` | `component` (`controller`,`machine`,`web`,`skill`,`experiment`), `change` (`version`,`digest`,`transition`) | `count` | `component, subject, new value` |
| `lane_health` | `lane` (`capture`,`projector`), `family` (projector lane) | `emitted`, `dropped`, `lag_ms` (per-interval deltas, not cumulative) | `lane, family, interval_start_ms` |

Envelope rules: `session_origin` = `system` for system sessions;
`managed_child` for managed-call children, delegated executors, subagent,
swarm and workflow children; `automation` for automation-run sessions;
`eval_trial` reserved; else `interactive`. `session_created_at_ms` is the
session's real creation time (never 0; resolve from session metadata when no
experiment assignment exists). `agent_no` from `session_agent_segments`
(event seq → agent) or the active agent at capture time. `execution_mode`
from the execution binding (`native`,`remote`,`split`). `workspace_key` =
HMAC of the workspace id (Hex16). `release_set_digest` = interned canonical
JSON of `{controller: CARGO_PKG_VERSION, machine_components: {...},
provider_version, provider_generation_digest}`; `config_digest` = interned
canonical JSON of `{mcp_profile, mcp_surface, skills_catalog_digest,
capability_policy_digest}` with absent keys omitted. Delegation `provider`
is the envelope `provider`, not a dim.

### Capture lane (`components/store/src/store/eval_facts/capture.rs`)

- `EvalCapture` struct: tokio `mpsc` capacity 8192, `emitted`/`dropped`
  `AtomicU64`, a mode, and a `Store`. `EvalCapture::install(store, mode)`
  sets a process-global `OnceLock<Arc<EvalCapture>>` at Controller startup;
  tests construct instances directly and call `instance.emit(...)` and
  `instance.flush().await`.
- Free function `emit(fact)`: no-op when not installed or mode `off`
  (except experiment facts); `try_send`; on full, increment `dropped`.
- Collector task: batches up to 256 facts or 1 s; writes through
  `insert_eval_facts`; failed batch retried twice with 1 s backoff, then
  dropped and counted; on shutdown (`watch::Receiver<bool>`) drains the
  channel and flushes before exit. Every 60 s it persists a `lane_health`
  fact with per-interval deltas (skipped in `off`) and emits registered
  signal `cowboy.evals.capture_loss` when the interval drop delta > 0.
- **Experiment MCP facts**: the three call sites
  (`actions.rs:765-781`, `experiments_runtime.rs:154-169`,
  `components/server-runtime/src/server/memory_relay.rs:319-322`) call
  `capture::submit_experiment(store, fact, exposure)`. If a capture is
  installed, it enqueues an `Experiment` item (written with
  `insert_experiment_mcp_call_facts_batch`; exposure marks deduplicated per
  `(session_id, session_created_at_ms, experiment_id)` within the collector
  and written with `mark_session_assignment_exposed`; failures counted in
  `dropped`). If none is installed (unit tests, CLI tools), it awaits the
  writes directly, preserving existing test behaviour. Experiment items are
  accepted in every mode.
- `mcp_call` facts (monitor/full) at the same three sites for every session;
  `session_created_at_ms` from session metadata when unassigned (fix the
  current `assignment.map_or(0, …)` defaults at `experiments_runtime.rs:107`
  and `memory_relay.rs:263`).
- `skill_load`: `skills_reads.rs:46-93` records `(skill_id, op)` into the
  per-request telemetry context consumed by `record_cowboy_read_telemetry`
  (add the needed field to the context passed from `agent_api.rs:155`); add
  `skills.config`, `skills.load`, `skills.prompt` arms to
  `normalize_inner_op` (`telemetry_types.rs:198-285`).
- Typed `emit` hooks (existing `tracing` emission unchanged):
  - delegation `started`/`refused`/`finished` (Sol delegation):
    `sol_delegation/gate/slots.rs:130`, `sol_delegation/gate.rs:62`,
    `gate/refusals.rs:153`, `peer_notices.rs:1335`;
  - review `routed`: thread `session_id` and `call_id` (when known) from
    `managed_calls/coordinator/review_routing.rs:349,419,459` into
    `managed_calls/selection.rs:300,443,500`; `astra_gate.rs:107,121`,
    `fable_gate.rs:92`;
  - managed call `finished` (+ `review_finding` facts from the structured
    review result) at `managed_calls/runner/outcome.rs:180,218` — the only
    live source of terminal delegation facts; `preflight` at
    `coordinator/preflight.rs:34`;
  - `capability`: `capability_exposure.rs:241`;
  - `cache_event`: `session_context/rollover.rs:155,205,339,550,1015,1073`,
    `agent_api/event_reads.rs:145,167`;
  - `post_edit`: `code_reads/codex_push.rs:395,414,466,476`,
    `code_reads/effectiveness.rs:155,167`, `code_reads/post_edit_inspect.rs:74,601`.
- `prompt_footprint`: `src/session_context.rs:552-593` returns preamble byte
  counts by kind (`session_preamble`, `renewal_preamble`) and emits them via
  `eval_facts::capture::emit` (reachable from the `cowboy` crate); the MCP
  catalog and `INSTRUCTIONS` byte counts (`src/agent_mcp/discovery.rs:88-99`)
  are emitted from the launch-MCP path (`controller_hooks.launch_mcp`
  implementation in the server crate; locate it via `ControllerHooks`
  installation and emit there); `memory_relay::handle` emits recall
  response body bytes for all paths.

### Projector lane (`components/server-runtime/src/server/evals/projectors.rs` + `projectors/`)

Runtime pattern from `run_turn_cache_backfill` (`server.rs:515`): bounded
batches, 50 ms yield, backoff 2 s→60 s recording `last_error_code`, 10 s
idle sleep, stop on shutdown; one task per source group.

- **Events group** (`turn`, `tool_call`, `user_turn`, `cost` at turn
  grain): driven by dirty-session notifications — the store's event-batch
  write path (`upsert_event_batch*`) calls `capture::mark_session_dirty`
  (non-blocking `try_send` of the session key when the batch contains a
  `turn_end`, mode ≠ off) — plus reconciliation at startup and every 6 h
  over sessions with `turn_cache_facts.occurred_at_ms` or `sessions`
  update time newer than the last reconciliation minus 1 h. Per session:
  read events with `seq > eval_session_cursors.last_seq` up to and
  including the latest persisted `turn_end` seq, map with the pure mapper
  `eval_facts::events_map` (store crate), write facts and advance the
  session cursor in one transaction. `turn` joins `turn_cache_facts` by
  `(session_id, turn_end_seq)` (already written synchronously with the
  events, so no lag). `tool_call` pairs `tool_call` with its last
  `tool_call_update` by `toolCallId` within the turn; `user_turn`
  aggregates `user_message_chunk` runs; notice echoes (`cmid` prefixes in
  `agent_model.rs:82-101`) are excluded; `repeat_of_prior` compares
  `text_key` with the session's earlier `user_turn` facts.
- **Pre-delete projection**: `clear_conversation_inner`
  (`session_metadata.rs:298`, SQLite `sqlite/session_metadata.rs`) and
  `purge_deleted_pg`/`purge_deleted_sqlite` call
  `eval_facts::project_session_before_delete(store, session)` (mode ≠ off)
  before deleting `events`; on SQLite it writes to `evals.sqlite` before the
  main transaction (facts are idempotent if the main transaction later
  fails).
- **Claude `llm_request`** + request-grain `cost`: `session_cache_events`
  `kind='request_observed'`, cursor `at_ms` with a 2 h lookback window on
  every pass (idempotent ids absorb re-reads).
- **DeepSeek `llm_request`** + `cost`: `provider_usage_events`, cursor map
  `(machine_id, producer_id) → sequence`.
- **Durable `cache_event` kinds**: `session_cache_events` other kinds, same
  2 h lookback cursor.
- **`execution_event`**: `runtime_incidents` scanned by
  `received_at`/`occurred_at` (PG `received_at`, SQLite equivalent column;
  first sighting only) with a 24 h lookback.
- **Historical delegations** (one-shot): `managed_agent_calls` by
  `admission_order` from 0 to the maximum at first start, emitting
  `delegation(event=finished)` and `review_finding` for rows terminal at
  scan time, using the same ids as live capture; state stored in the
  cursor; never re-runs once completed.
- **`release_marker`**: 5-minute poll diffing a last-known set held in its
  cursor: Controller version, `machines.inventory` component versions,
  built-in skill digests, web root target (`AppState.web_roots`), experiment
  transitions from `experiment_audit_log`.
- **`account_window`**: projector over `eval_account_windows` by
  `observed_at_ms` (2 h lookback); when a snapshot's `resets_at_ms` has
  passed and a later snapshot shows a new window, emit `phase=reset` with
  `expired_unused_ppm = 1_000_000 − used_ppm` of the last pre-reset snapshot.
- `models/prices.toml`: `[[price]] provider, model (exact or glob), input,
  cache_read, cache_write_5m, cache_write_1h, output, reasoning` (USD per
  million tokens), `effective_from`; seeded from public list prices with
  source URLs and date in the header; added to `flake.nix` server files.

Every fact write marks its `(family, hour)` in `eval_rollup_dirty`.

### Maintenance (`components/server-runtime/src/server/evals/maintenance.rs`)

- Rollups every 5 minutes: for each dirty closed hour newer than the raw
  retention cutoff, recompute the hourly rows from raw facts (grouped by
  envelope `provider, model, account_id, machine_id, execution_mode,
  session_origin` + the family's `rollup_dims`), then recompute the
  affected days by merging that day's hourly rows; clear the dirty marks.
- Retention (inside `run_purge_sweeper`, which receives the config handle
  from its spawn site): raw facts older than `raw_retention_days`,
  `eval_account_windows` older than `raw_retention_days`, hourly rollups
  older than `hourly_retention_days`; daily rollups kept. Batched deletes
  by `(family, observed_at_ms)` in chunks of 5,000 rows.
- Account-window snapshots: after each successful named-account
  observation in `provider_accounts/usage.rs` (`refresh_owned` /
  `collect`, :769-1018), and in `src/usage.rs` `collect_and_store` after
  `reconcile_provider_attempt` for any remaining legacy binding, spawn
  `insert_eval_account_window` per `rate_limits.<limit_id>.{primary,secondary}`
  entry with `usedPercent` → `used_ppm` and `resetsAt` (seconds) →
  `resets_at_ms`; skip when mode is `off`; never await under a lock; extract
  the helper into a new module to avoid growing `src/usage.rs`.

### `evals.health` (read action)

`GET /api/evals/health`, classified in
`components/server-auth/src/server/http_policy.rs` next to
`/api/observability/overview` as `RouteAuth::ProductOrAdminOperator`;
mounted in `components/server-routes/src/lib.rs`; mapped to `evals.health`
in `contracts/agent-api-coverage.json`; registered with the diagnostics
read actions. Response:

```json
{
  "schema": "matrix.evals.health/v1",
  "resolved_query": {},
  "mode": "off|monitor|full",
  "ledger": {"backend": "postgres|sqlite", "rows": 0, "bytes": null},
  "capture": {"emitted_total": 0, "dropped_total": 0, "emitted_24h": 0, "dropped_24h": 0},
  "projectors": [{"family": "turn", "cursor_age_ms": 0, "rows_projected": 0, "last_error_code": null}],
  "facts_24h": [{"family": "turn", "rows": 0}]
}
```

## Tasks (delegation plan)

Executors work in their own worktrees from the stated base, run the
verification, commit, and report. They do not deploy or prepare releases.
All new store tests use the shared-contract pattern (`*_contract(store)`
with a `sqlite_*` test and an ignored `postgres_*` twin, `req-6d2w4e`).
Files listed in `tools/structure-baseline.json` as over a limit must not
grow: put new logic in new modules and call it. Each task updates
`tools/session-mutation-inventory.json` for its own new call sites.

```text
id: t1
goal: Ledger storage, families and capture collector in the store crate, mode config, wiring and copy/migration contracts pass in both backends.
owns: migrations/0127_eval_ledger.sql, migrations/evals_sqlite/**,
  components/store/src/store/eval_facts/** (mod.rs, families.rs, capture.rs, ledger, tests.rs; events_map.rs as an empty module owned later by t3),
  components/store/src/store.rs and components/store/src/store/sqlite.rs (EvalLedger wiring, set_evals_mode, close_for_test only),
  components/store/src/store/copy.rs, components/store/src/store/session_metadata.rs (retained_session_ids merge only),
  src/migration_policy.rs, src/config/schema.rs, src/config/tests.rs, src/config/experiments_spec.rs, config/*.example.toml,
  components/server-runtime/src/server.rs (`pub mod evals;`, config handle parameter for spawn_purge_sweeper/run_purge_sweeper),
  components/server-runtime/src/server/evals/mod.rs (start fn spawning stub projectors.rs, maintenance.rs, health.rs modules),
  components/server/src/server.rs (EvalCapture::install, store.set_evals_mode, evals::start in spawn_background_tasks, config handle to spawn_purge_sweeper),
  tools/session-mutation-inventory.json, tools/structure-baseline.json (only if a new file needs an entry)
depends_on: []
context: this spec "Mode", "Storage", "Families", "Capture lane" (collector core only); copy.rs; plugin_storage.rs; core_security.rs; cache_events/collector.rs; src/logs/capture.rs:80-133
decided: everything in those sections; capture collector, emit, submit_experiment and mark_session_dirty are implemented here (call sites are t2/t3)
verify: nix develop -c just check (exit 0)
tests: components/store/src/store/eval_facts/tests.rs::every_family_rejects_unknown_dimension_values;
  components/store/src/store/eval_facts/capture.rs::full_capture_channel_drops_and_counts_without_blocking;
  components/store/src/store/eval_facts/capture.rs::mode_off_captures_only_experiment_required_facts;
  ledger insert idempotency / cursor advance / prune / account window contract tests; copy contract with evals.sqlite; evals_sqlite migration immutability and PG parity
stop_only_if: the copy contract cannot be satisfied without changing TABLES semantics for existing tables
executor: codex/sol-6-2-max — two backends, a second database, migration immutability and the copy contract
```

```text
id: t2
goal: Every Controller capture call site emits facts; experiment MCP facts leave the response path; prompt_footprint emitted.
owns: components/server-agent-api/src/server/agent_api/{actions.rs,experiments_runtime.rs,skills_reads.rs},
  components/server-agent-api/src/server/agent_api.rs (telemetry context field only),
  components/server-runtime/src/server/memory_relay.rs,
  components/store/src/store/experiments/telemetry_types.rs (normalize_inner_op),
  components/server-runtime/src/server/managed_calls/coordinator/review_routing.rs, every emitter file listed under "Capture lane",
  src/session_context.rs (byte counts + emit), the launch-MCP hook implementation file, src/agent_mcp/discovery.rs (size accessor only),
  observability/signal-codes.toml + generated signal files (cowboy.evals.capture_loss),
  tools/session-mutation-inventory.json (own entries)
depends_on: [t1]
context: this spec "Capture lane", "Families"
decided: as in "Capture lane"; missing envelope fields stay NULL; terminal delegation and review_finding facts are emitted only at outcome.rs
verify: nix develop -c just check (exit 0)
tests: components/server-agent-api/src/server/agent_api/experiments_runtime.rs::mcp_call_facts_persist_for_unassigned_sessions_without_blocking;
  existing experiment telemetry tests unchanged in behaviour (no capture installed → direct writes);
  outcome.rs emits finished + review_finding with deterministic ids
stop_only_if: an emitter site cannot obtain a session or call id without changing a file owned by t3 or t4
executor: codex/sol-6-2-max — response-path changes and many call sites
```

```text
id: t3
goal: Projector runtime and durable-source projectors (events group, Claude and DeepSeek llm_request, cost, durable cache_event, execution_event, historical delegations, release_marker, account_window) plus pre-delete projection.
owns: components/server-runtime/src/server/evals/projectors.rs, components/server-runtime/src/server/evals/projectors/**,
  components/store/src/store/eval_facts/events_map.rs, components/store/src/store/eval_sources/** (keyset reads),
  components/store/src/store/session_metadata.rs and components/store/src/store/sqlite/session_metadata.rs (pre-delete call only),
  components/store/src/store/session_lineage/{pg.rs,sqlite.rs} (pre-delete call only),
  the store event-batch write path (mark_session_dirty call only),
  models/prices.toml, flake.nix (models/prices.toml entry only),
  tools/session-mutation-inventory.json (own entries)
depends_on: [t1]
context: this spec "Projector lane", "Families"; run_turn_cache_backfill and turn_cache_facts/queries.rs:893-1058; agent_model.rs:57-101; turn_usage.rs
decided: as in "Projector lane"
verify: nix develop -c just check (exit 0)
tests: components/server-runtime/src/server/evals/projectors.rs::projector_resumes_from_watermark_without_duplicates;
  events_map fixtures (tool_call pairing, in-flight turn not projected, notice echoes excluded, after_cancel, repeat_of_prior);
  clear_conversation and purge_deleted keep facts and do nothing in mode off; price lookup glob/unknown; account window reset
stop_only_if: a structured review result lacks parseable findings for a current review purpose (t2 owns that parsing; report it)
executor: codex/sol-6-2-max — largest task, many source schemas and cursors
```

```text
id: t4
goal: Rollups, retention, account-window snapshot hooks and the evals.health read action.
owns: components/server-runtime/src/server/evals/maintenance.rs, components/server-runtime/src/server/evals/health.rs,
  components/server-runtime/src/server.rs (run_purge_sweeper retention body only),
  components/server-accounts/src/server/provider_accounts/usage.rs (spawned snapshot call only) + a new helper module beside it,
  src/usage.rs (spawned snapshot call only),
  components/server-auth/src/server/http_policy.rs, components/server-routes/src/lib.rs, contracts/agent-api-coverage.json,
  components/server-runtime/src/agent_api/control.rs, components/server-agent-api/src/server/agent_api/control.rs (registration only; logic in health.rs),
  docs/evals.md, docs/INDEX.md, tools/session-mutation-inventory.json (own entries)
depends_on: [t1]
context: this spec "Maintenance", "evals.health"; run_guardrail_watcher (experiments_api.rs:1220); run_purge_sweeper; analytical query contract
decided: as in "Maintenance" and "evals.health"
verify: nix develop -c just check (exit 0)
tests: hourly recompute idempotent; daily merged from hourly survives raw pruning; retention boundaries; account snapshots skipped in mode off; evals.health shape and MCP permission tests
stop_only_if: a Provider's rate_limits payload lacks usedPercent (then skip that limit and report)
executor: codex/sol-6-2-high — moderate, patterned code
```

Waves: **W1** t1 → planner integrates into `main` → **W2** t2, t3, t4 in
parallel from the integrated t1 commit → planner merges t2, t3, t4 (resolving
`tools/session-mutation-inventory.json` conflicts), runs
`nix develop -c just check` once, then deploys a Controller release
(`.#cowboy-controller-release`) and sets `mode = "monitor"` on Workshop when no
delegated executors or managed reviews are active.

## Migration / Compatibility

- Additive migrations; predecessor binaries ignore the new tables
  (`req-6d2w4b`). `evals.sqlite` is unknown to predecessors and harmless.
- Default `off` keeps behaviour identical except that experiment MCP fact
  writes become asynchronous when the Controller capture is installed
  (bounded, counted, drained on shutdown).
- Rollback leaves ledger tables in place; roll-forward resumes from cursors.
- Umbrella `chg-1sq9ck` Verified-by anchors that name
  `components/server-runtime/src/server/evals/capture.rs` move to
  `components/store/src/store/eval_facts/capture.rs` (and the unassigned
  MCP test to `experiments_runtime.rs`); the umbrella is updated when it
  closes.

## Delta

### ADDED req-e0amde: Evals mode gates every Evals lane and defaults to off

`[evals] mode` (`off`, `monitor`, `full`; default `off`; operator-host-only;
restart to apply) controls Evals capture, projection, rollups and release
markers. In `off`, no ledger rows are written and only experiment MCP facts
for assigned sessions are captured; `evals.health` is available in every
mode and reports the mode, lane loss and projector progress.

- Verified-by: test:components/store/src/store/eval_facts/capture.rs::mode_off_captures_only_experiment_required_facts
- Verified-by: test:src/config/tests.rs::checked_in_examples_match_the_schema

### ADDED req-e0asqt: The SQLite evals ledger is a separate database included in store copy

On SQLite, Evals ledger tables live in a separate `evals.sqlite` with its
own migration ledger and connection pool; on PostgreSQL they live in the
operational database. Store copy transfers ledger tables into
`evals.sqlite`, and retained session ids include sessions referenced only by
ledger facts.

- Verified-by: test:components/store/src/store/storage_contract_tests/schema.rs::copy_contract_covers_the_complete_migrated_schema
- Verified-by: test:components/store/src/store/eval_facts/tests.rs::every_family_rejects_unknown_dimension_values

## Verification

- Verified-by: manual:After Controller deploy with mode monitor on Workshop, evals.health shows all E0a lanes with dropped = 0 and projector lag under 5 minutes after backfill; recorded in the close commit.
