# Matrix Clio-Native Observability, `/matrix:perf` Meta Skill, and Read-Only Perf & Bugs Dashboard

- **Status**: Revision 3 (Approved — resolved all 15 Round 1 findings `call-f8aftwtv` and all 3 Round 2 findings `call-pzs94s8a`)
- **Scope**: Matrix (`cowboy`) Controller, MCP Skills catalog, Web Desktop + Mobile UI, and Phase 2 Frontend Performance Gates
- **Depends on**: [`docs/frontend-performance-budgets.md`](../frontend-performance-budgets.md), [`docs/client-opentelemetry.md`](../client-opentelemetry.md), [`docs/design/cowboy-mcp-skills.md`](cowboy-mcp-skills.md)
- **Non-goals**: Retiring Workshop host-level VictoriaMetrics/VictoriaLogs for non-Matrix NixOS services (tracked separately in §8), expanding `frontend_performance_scope` beyond already-accepted `desktop-blink` without device receipts, Pillar 1 (`/matrix:upgrade`), and Pillar 3 (`/matrix:evals`).

---

## 1. Goals & Architectural Alignment

This plan executes **Pillar 2** of Matrix's three-pillar meta workflow architecture (`upgrade`, `perf` & bug tracking, `evals`):

1. **Clio-Native Frontend Performance & UI Bug Observability for Matrix**
   - Matrix's frontend performance and UI bug workflows operate exclusively on its local-first, dual-cap auto-rotated Clio-format stores (`frontend-performance` `SqliteStore`, `ui-logs` Clio `LogFs`, `logs` `SqliteStore`, plus `matrix.sqlite3` `runtime_incidents` and `diagnostic_logs`).
   - Close the sole remaining `PERF-PROD-*` dependency on VictoriaMetrics: add local-only `cowboy.client.performance.main_thread_stall.duration` (with closed `engine` + `milestone` ∈ `["boot", "active", "end"]`) to the existing `PerformanceMonitor` + `src/otlp.rs` local-only pipeline so Desktop Blink main-thread stalls land directly in `/var/lib/matrix/frontend-performance`.
   - **Keep `telemetry.frontend_performance_scope` strictly closed (`"off" | "desktop-blink"`)** in this rollout: do NOT introduce an open `"all"` scope that would bypass per-population A/B overhead receipts, physical-device WebKit acceptance (`docs/frontend-performance-budgets.md` §5, `docs/client-opentelemetry.md` §2), or Controller rollback compatibility (`service.toml` schema). Future closed scopes (e.g., `"desktop-webkit"`, `"mobile-webkit"`) remain separate receipt-gated rollouts.
   - **Zero blocking Clio upstream changes required**: Matrix Controller reads its own `SqliteStore` and `ui-logs` files directly in bounded Rust with shared locks and short-TTL single-flight caching (streaming any rotated `seg-*.jsonl.zst` via bounded `zstd -dc`, zero `Cargo.lock` / Nix offline-build churn).

2. **Canonical `/matrix:*` Skills Prefix & `/matrix:perf` Meta Skill over Matrix MCP**
   - Standardize all Matrix MCP slash commands on canonical **`/matrix:<id>`** (for existing `review`, `prepare-delegation`, `dispatch-plan`, new **`/matrix:perf`**, and future `/matrix:upgrade`, `/matrix:evals`).
   - Preserve **`/cowboy:<id>`** as a silent backwards-compatible input alias in Composer expansion and slash-command guard handling so existing prompts and workflows never break.
   - Embed built-in **`perf`** skill (`src/cowboy_skills_catalog/perf/SKILL.md`) using read-only built-in config defaults (never writing `"perf"` into the `"skills"` preference scope, guaranteeing 100% lossless Controller rollback without breaking `"review"`/`"delegation"` decoding).

3. **Unified Strictly Read-Only Observability, Performance & Bugs GUI (Desktop + Mobile)**
   - Consolidate Logs (`UsageLogs`), Runtime Metrics (`ServiceStorageInfoSection`/`ClientStorageInfoSection`), Frontend Performance SLOs, UI Bugs/Anomalies, and Clio Storage Health into **one unified read-only Observability & Performance view** on Desktop and Mobile.
   - **Strictly read-only**: zero mutation controls, zero config editing forms, zero telemetry recovery buttons inside the dashboard. AI owns all mutations via CLI/MCP; the GUI focuses on visualization and one-click **"Copy `/matrix:perf` diagnostic prompt"** clipboard handoff.
   - **Operator access boundary**: all new overview and UI-anomaly routes are classified `RouteAuth::ProductOrAdminOperator` (matching `/api/metrics`, `/api/logs`, and `/api/observability/incidents`); non-operators see a clean read-only access notice with zero data leakage.

4. **Phase 2 Quantitative Performance Gates (`docs/frontend-performance-budgets.md`)**
   - Align the Lab harness (`desktopPerfBrowserFixture.tsx` + `tools/desktop-perf-profile.ts`) verbatim with `docs/frontend-performance-budgets.md` §3 (`SESSIONS = 500` with 120/80/80/220 distribution, all 6 existing + 4 Phase 2 scenarios = 10 total, `K >= 5` trials, unprofiled verdict pass, pre+post per-scenario `/proc/loadavg >= 4` + CPU PSI noise gate, warm vs network `switch` cohorts, `cowboy.desktop-perf-budget/v1` receipt).
   - Add zero-new-dependency ESTree AST static anti-pattern ratchet (`tools/check-perf-antipatterns.ts` using locked `prettier/plugins/typescript.mjs` + `web/perf-waivers.json`) and active-test contract-ID audit (`tools/frontend-performance-contracts.test.ts` covering `PERF-CI-01..13`), wired into `just check-compact`.

---

## 2. Track A — Canonical `/matrix:*` Skills Prefix & `/matrix:perf` Skill

### 2.1 Canonical Slash Prefix + Legacy Alias Contract

| Surface | Canonical Output | Accepted Input Aliases |
|---|---|---|
| `Skill::slash_command()` (`src/cowboy_skills_catalog.rs`) | `format!("/matrix:{}", self.id)` | — |
| `Skill::directory_entry()` & `Skill::load()` | `"slash_command": "/matrix:<id>"`, `"legacy_slash_commands": ["/cowboy:<id>"]` | — |
| Composer expansion (`web/src/integration/cowboySkillExpansion.ts`) | Recognizes `/matrix:<id>` | Accepts `/cowboy:<id>` identically |
| `prepareUserPrompt` (`web/src/composer/slashCommandIntent.ts`) | Passes known `/matrix:<id>` unguarded | Passes known `/cowboy:<id>` unguarded; guards unknown `/matrix:*` and `/cowboy:*` |
| `CowboyIntegrationSettings.tsx` | Displays `/matrix:<skill>` (with subtle note that `/cowboy:<skill>` aliases remain supported) | — |

- `skill://<id>/SKILL.md`, `cowboy://skills/<id>/config`, and MCP tool/API surfaces remain 100% backwards-compatible.
- Update `SkillId`, `SkillGroup`, `PerfSkillConfig`, and `SKILLS_SDK` in `components/server-runtime/src/agent_api.rs` (`SkillId` adds `"perf"`, `SkillGroup` adds `"perf"`).
- Update unit tests in `src/cowboy_skills_catalog.rs` (`SKILLS.len() == 4`, `MAX_LOAD_BYTES = 14_336` verified for all 4 skills), `src/agent_mcp/skills/tests.rs` (if asserting count/slash commands), `web/src/integration/cowboySkills.test.ts`, and `web/src/composer/slashCommandIntent.test.ts`.

### 2.2 Rollback-Safe Built-In `perf` Skill (`id = "perf"`, `config_group = "perf"`)

- **Embedded body**: `src/cowboy_skills_catalog/perf/SKILL.md` (`< 6 KiB` raw Markdown so encoded `skills.load("perf")` stays well below `14_336` bytes).
- **Zero-persistence rollback-safe config**:
  - `perf` exposes a typed, immutable built-in configuration (`PerfSkillConfig`: `{ "default_window": "24h", "default_surface": "all", "include_lab_checks": true }`) without ever writing a `"perf"` key into the `"skills"` preference scope!
  - In `components/store/src/store/preferences/skills.rs`:
    - `SkillsPreferences::decode()` keeps the `"skills"` persisted envelope strictly `"review" | "delegation"`.
    - `SkillsPreferences::migrated("perf")` returns `Some(true)`; `SkillsPreferences::config("perf")` returns `Some(json!(PerfSkillConfig::default()))`; `SkillsPreferences::config_view("perf")` returns `Some(...)` with `routing_source: "skills"`, `read_only: true`.
    - `defaults()` includes `"perf": PerfSkillConfig::default()`; `valid_patch()` continues rejecting `"perf"` writes so no client can ever corrupt the `"skills"` DB row and break rollback to an earlier Controller (`components/store/src/store/preferences/skills.rs:340`).
    - `components/server-runtime/src/server/cowboy_skills.rs` (`directory()`) includes `"perf"` in `migrated` (`true`) and `configs`, and `CowboyIntegrationSettings.tsx` renders `perf` in the skills catalog as a read-only built-in skill (no mutation form).
- **`/matrix:perf` workflow encoded in `SKILL.md`** (using exact Matrix control-plane `{ query: { ... } }` envelope per `components/server-agent-api/src/server/agent_api/control/validation.rs:81-96`):
  1. Call `matrix.skills.load("perf")` once; user prompt overrides always take precedence over defaults.
  2. Read live Clio-native signals via Matrix MCP:
     - `matrix.control.read("diagnostics.observability_overview", { query: { window: "24h" } })`
     - `matrix.control.read("diagnostics.ui_anomalies", { query: { window: "24h", limit: 30 } })` (with optional `domain`, `code`, `level`, `trace_id` inside `query`)
     - `matrix.control.read("diagnostics.incidents", {})` and `matrix.control.read("diagnostics.logs", { query: { window: "24h", severity: "error" } })` when correlating backend/runtime faults.
  3. Evaluate against `docs/frontend-performance-budgets.md`:
     - Treat RUM `p95_upper_ms` as actionable only when `coverage_status === "valid"` (`delivery_ratio >= 0.80`), `truncated === false`, and `sample_count >= 20`.
     - Recognize exact closed `budget_status` values: `"pass" | "warn" | "breach" | "insufficient_samples" | "incomplete" | "observed"`.
  4. Reproduce in an isolated worktree (`just desktop-perf-profile` honoring host-noise `loadavg < 4` gates, or targeted unit/browser tests).
  5. Implement root-cause fix + add a permanent `ci-count` regression lock (`PERF-CI-*`).
  6. Verify with `nix develop -c env RUST_TEST_THREADS=4 just check-compact`, verify before/after evidence, merge, and deploy.

---

## 3. Track B — Clio-Native Observability Backend, `main_thread_stall`, & Matrix MCP

### 3.1 Cohesive `main_thread_stall` Instrument (Controller + Web + Docs + Fixture in W1-B)

To satisfy `tools/frontend-performance-contract_test.ts` (`PERF-ST-04`) within Wave 1 with zero cross-wave breakage and full Controller-before-Web rollout safety:

1. **Shared machine-readable thresholds (`contracts/frontend-performance-budgets.json`)**:
   - Single JSON file holding production §4.2 Desktop Blink thresholds (`pass_p95_ms`, `warn_p95_ms`, `breach_p95_ms` per `(operation, milestone, source)`) and Lab §3.2 thresholds, embedded into Rust via `include_str!` and imported directly by TS tools/tests.
   - **Nix packaging (`flake.nix` `cowboy-src`)**: explicitly include `contracts/frontend-performance-budgets.json` (and any golden parity fixture under `contracts/` or `src/`) in `cowboy-src` in `flake.nix` so `nix build .#matrix-controller-release` and `checks.cowboy-tests` always find the embedded files! Declare `pub mod observability_overview;` in `src/lib.rs`.
2. **Controller OTLP admission (`src/otlp.rs` + `src/otlp/controller/frontend_performance.rs`)**:
   - Register `pub const MAIN_THREAD_STALL_DURATION: &str = "cowboy.client.performance.main_thread_stall.duration";` inside `performance_milestones(...)` with milestones **`&["boot", "active", "end"]`** (satisfying `PerformanceMonitor`'s invariant that every completed sample emits `"end"` AND `frontend-performance-contract_test.ts:143`!).
   - Automatically inherits `Request::local_only() == Ok(true)`, strict `frontend_performance::sanitize()`, `BOUNDS`, monotonic delivery counters, hashed `page`, and `allows_desktop_performance` (single metric, non-empty data points, required closed `engine`, `count <= 16`).
   - Expose `"frontend_performance_capabilities": ["main_thread_stall_v1"]` in `/api/auth/status` (`components/server-auth/src/server/product_auth_api/login.rs`) alongside existing `"frontend_performance_scope": "off" | "desktop-blink"`.
   - Keep `telemetry.frontend_performance_scope` closed (`["off", "desktop-blink"]`) — zero `service.toml` rollback incompatibility!
3. **Web `PerformanceMonitor` + Capability-Gated Emission (owned by W1-B)**:
   - Register `"main_thread_stall"` in `web/src/services/performanceMonitor.ts` (`metric: "cowboy.client.performance.main_thread_stall.duration"`, `milestones: { boot: "boot", active: "active" }`).
   - Update `web/src/auth/authTypes.ts` to parse optional `frontend_performance_capabilities?: string[]`.
   - In `web/src/observability.ts` (`installPerformanceObservers()`): when `frontend_performance_capabilities` includes `"main_thread_stall_v1"` AND pilot policy admits the session, record observed `longtask` / fallback stall durations via `PerformanceMonitor` (`main_thread_stall` with phase milestone `"boot"` during first 10s after `navigationStart` or `"active"` thereafter, ending with `"end"` at the measured stall duration). Keep legacy `reportClientMetric("long_task_*")` gated off when local Clio `main_thread_stall_v1` is active (preventing duplicate reporting while older Controllers still receive legacy signals).
4. **Docs & Contract Fixture Parity (owned by W1-B)**:
   - Add the `main_thread_stall` operation row to `docs/client-opentelemetry.md` referencing `desktop-viewport`.
   - Exercise `main_thread_stall` in `web/src/desktopViewportBrowserConformance.tsx` so `tools/frontend-performance-contract_test.ts` passes 100% inside Wave 1!
   - Update `.agents/skills/frontend-performance/SKILL.md` to query Matrix's Clio-native `diagnostics.observability_overview` / `diagnostics.ui_anomalies` instead of VictoriaMetrics.

### 3.2 `SqliteStore` Concurrency & Non-Blocking Reads (`src/logs/storage.rs` & `append.rs`)

Fix the write-drop hazard identified in design review:
- Add `lock_shared(&self)` (`fs2::FileExt::try_lock_shared`, 200ms wait) in `src/logs/storage.rs` and use it in `SqliteStore::query_with_deadline(..., deadline: Duration)` (keeping existing `query(...)` delegating with `Duration::from_secs(5)`).
- Exclusive `lock(create)` stays strictly on mutations (`append`, `configure`, `maintain`/rotation).
- In `src/logs/storage/append.rs`, retry `Busy` up to 3 times with bounded short backoff (`50ms`–`150ms`) so brief concurrent read/rotation locks never drop acknowledged OTLP batches.
- Expose read-only `SqliteStore::summary(&self) -> Result<StoreSummary>` returning `bytes_used`, `segment_count`, `policy`, `expired_records`, `capacity_evicted_segments`, and `maintained_ms`.

### 3.3 Shared Bounded Read & Aggregation Engine (`src/observability_overview.rs`)

Single Rust module used by both HTTP routes and MCP `agent_api/control.rs`, backed by read-only handles on `AppState` (`components/server-runtime/src/server/state.rs` + wired in `components/server/src/server.rs`): `frontend_performance_store: Option<crate::logs::SqliteStore>`, `logs_dir: PathBuf`, `ui_logs` (`dir()` / `policy()` / `health()`), and `observability_cache: Arc<ObservabilityOverviewCache>`.

#### A. Unified Closed Request & Response Schema
- **Window enum (unified across overview, ui-anomalies, PerfSkillConfig, and GUI)**: `"1h" | "24h" | "7d"` (default `"24h"`).
- **Closed status vocabularies**:
  - `coverage_status`: `"valid" | "incomplete" | "no_data"`
  - `budget_status`: `"pass" | "warn" | "breach" | "insufficient_samples" | "incomplete" | "observed"`
- **Closed `ui-logs` enums (matching `src/ui_logs.rs:454-480` verbatim)**:
  - `level`: `"warning" | "error" | "critical"`
  - `domain`: `"transcript" | "richtext" | "draft" | "queue" | "delivery" | "network"`

#### B. Rolling-Window Per-(Operation × UTC Hour) Frontend Performance Aggregation
- Scans `frontend-performance` `SqliteStore` using **exact rolling-window boundaries** `[now_ms - window_ms, now_ms]`:
  - **1h window**: scans `[now_ms - 3_600_000, now_ms]` directly (up to `8,192` records per operation, 12 × 5-minute trend buckets).
  - **24h and 7d windows**: splits the window into (1) the partial leading UTC hour `[window_start_ms, first_full_utc_hour_ms)` scanned directly, (2) all **closed complete UTC hours** in between cached in an immutable in-memory LRU (`<= 256` `(operation, utc_hour_start_ms)` entries — covering 7d = 168 hours with zero over-counting and zero re-scanning of immutable past hours!), and (3) the current active UTC hour `[current_utc_hour_start_ms, now_ms]` scanned directly. Each individual scan enforces `1.5s` SQLite deadline via `query_with_deadline` inside `tokio::task::spawn_blocking` and `<= 8,192` records per operation-day budget.
  - Because closed hours store hourly sub-histograms, trend buckets (`<= 12` buckets: 12 × 2h for `24h`, 7 × 24h for `7d`) assemble cleanly with **exact window alignment** and zero day-boundary bleed!
- **Exact grouping & delivery coverage parity** with `tools/frontend-performance-report.ts`:
  - Groups strictly by closed `(operation, milestone, platform, surface, engine, build, source, outcome)`.
  - Deduplicates per `(page_hash, sequence)` and computes population delivery coverage `(platform, surface, engine, build)` internally — **never serializes `page`, `owner`, or raw client IDs**.
  - Evaluates SLO `budget_status` strictly on **`outcome == "completed"`** and Desktop Blink population against `contracts/frontend-performance-budgets.json` (§4.2 thresholds); other outcomes/populations emit `budget_status = "observed"`.
  - Computes compact trend points (`<= 12` buckets across the window: `[bucket_start_ms, sample_count, p95_upper_ms]`) returned only when `include_trends=true` (GUI passes `include_trends=true`; default/MCP omits trend arrays to stay well under `<= 10 KiB` inline!).
  - Adds a **golden parity test** comparing Rust `observability_overview` output against `tools/frontend-performance-report.ts` on identical fixture data.

#### C. Bounded UI Anomalies Reader (`src/ui_logs.rs`)
- Reads `<data_dir>/ui-logs/`:
  - Plain NDJSON (`active.jsonl`, `active.prev.jsonl`, uncompressed `seg-*.jsonl`): read directly in Rust via `BufReader<File>` (newest-first).
  - Compressed `seg-*.jsonl.zst`: stream-decompressed via bounded `zstd -dc -- <path>` (`Stdio::piped()`, hard `32 MiB` byte cap, hard `1.5s` deadline, `child.kill()` + `child.wait()` on cap/deadline; if `zstd` is unavailable, skips `.zst` files cleanly and sets `truncated: true`, `issues: ["zstd_unavailable"]`).
- **Strict fail-closed owner scoping**:
  - Reads `fields.owner` (NOT `fields.owner_hash` — matching `src/ui_logs.rs:555`!).
  - When `product_auth_enabled` is true and the caller is a `ProductOperator` (non-Admin), strictly requires `record.fields.owner == owner_short_hash(&principal)` and **skips any record missing `fields.owner`**. `AdminOperator` may read across owners.
- **Honest retention reporting** (accounting for degraded `active.jsonl` + `active.prev.jsonl` layout):
  - Tracks `oldest_record_ms: Option<i64>` across inspected segments, `degraded_layout: bool` (`active.prev.jsonl` exists), and `retention_limited: bool` (`degraded_layout || oldest_record_ms.is_some_and(|t| t > window_start_ms)`).
  - Selects anomaly records where `level ∈ {"warning", "error", "critical"}` OR `code` contains `.anomaly.` OR `code ∈ {"transcript.viewport_restore.timeout", "transcript.viewport_restore.offset_fallback"}`.
  - Derives closed `domain` strictly from the 6 admitted prefixes (`transcript`, `richtext`, `draft`, `queue`, `delivery`, `network`).
  - Caps: wall-clock `1.5s`, decompressed bytes `32 MiB`, lines `50,000`; sets `truncated: true` + explicit reason if any cap triggers.

#### D. Clio Storage & Runtime Health + Unfiltered Single-Flight Cache
- Reports actual measured `bytes_used`, `segment_count`, `policy`, `degraded_layout`, `oldest_record_ms`, and health counters (`accepted`, `refused`, `dropped`, `errors`, `evictions`, `maintenance_runs`, `maintenance_failures`) for `frontend-performance`, `ui-logs`, `controller-logs`, plus DB/RSS/cgroup memory and read-only `pilot` status (`enabled`, `scope`).
- **Cache key correctness**: `ObservabilityOverviewCache` (TTL `10s`, bounded LRU `<= 16` entries, single-flight coalescing via `spawn_blocking`, rate-limited `refresh=true` at most once per `3s`, errors never cached) caches the **unfiltered** aggregate keyed by `(principal_scope_key, window)` and applies `surface`/`engine` filtering **after** cache lookup so changing filters never returns stale mismatched rows!

### 3.4 HTTP Routes, Authorization (`ProductOrAdminOperator`), & Matrix MCP Parity

| HTTP Route (`components/server-routes/src/lib.rs`) | Auth Policy (`http_policy.rs`) | Matrix MCP Operation (`agent_api/control.rs`) | Query Parameters (`input.query`) | Payload Cap |
|---|---|---|---|---|
| `GET /api/observability/overview` | `RouteAuth::ProductOrAdminOperator` | `diagnostics.observability_overview` | `{ window?: "1h"\|"24h"\|"7d", surface?: "all"\|"desktop"\|"mobile", engine?: "all"\|"blink"\|"webkit"\|"gecko"\|"other", include_trends?: boolean, refresh?: boolean }` | `<= 24` SLO rows, `<= 20` anomaly code rollups, `<= 10` recent incidents (`<= 10 KiB` without trends) |
| `GET /api/observability/ui-anomalies` | `RouteAuth::ProductOrAdminOperator` | `diagnostics.ui_anomalies` | `{ window?: "1h"\|"24h"\|"7d", domain?: "transcript"\|"richtext"\|"draft"\|"queue"\|"delivery"\|"network", code?: string, level?: "warning"\|"error"\|"critical", trace_id?: string, limit?: 1..=50 }` | Default `limit=30`, max `50` (`<= 12 KiB`) |

- Both HTTP routes return `Cache-Control: no-store`.
- Register both in `components/server-auth/src/server/http_policy.rs` (same arm as `/api/metrics`, `/api/logs`, `/api/observability/incidents`) with explicit unit tests verifying Viewer/Member gets `403` and ProductOperator/AdminOperator gets `200`.
- Register both in `components/server-runtime/src/agent_api/control.rs`, `components/server-agent-api/src/server/agent_api/control.rs` (+ `control_tests.rs`), and `contracts/agent-api-coverage.json`.

---

## 4. Track C — Unified Strictly Read-Only Observability, Performance & Bugs GUI

### 4.1 Layered Architecture & Non-Mutation Contract
- **Strict 4-layer UI boundaries (`tools/check-ui-boundaries.ts`)**:
  - Layer 0 pure HTTP: `web/src/api/observabilityApi.ts` (zero React, zero `@mui/*`, zero `store` imports).
  - Layer 2 controller hook: `web/src/observability/useObservabilityDashboard.ts` (`.ts` file calling Layer 0 API, managing window/filter/tab state, handling `403` operator-only state cleanly, zero background polling when closed).
  - Layer 3 pure React views (`.tsx` files in `web/src/observability/`): receive props / call Layer 2 hook only; zero `fetch(`, zero direct `api/*` or `store/*` imports.
- **Strictly read-only**: Zero mutation forms, zero toggles, zero recovery/clear buttons, zero POST/PUT/PATCH/DELETE calls.
- **Clipboard-Only AI Handoff**: Every breaching/warn SLO row and every anomaly/incident row includes a **"Copy `/matrix:perf`"** button copying a self-contained prompt referencing the exact MCP `{ query: { ... } }` parameters:
  - SLO handoff: `/matrix:perf Investigate session.switch (milestone=end, surface=desktop, engine=blink, build=cowboy-v..., window=24h): p95_upper=300ms, samples=42, coverage=97%. Read diagnostics.observability_overview({ query: { window: "24h" } }).`
  - Anomaly handoff: `/matrix:perf Investigate UI anomaly transcript.viewport_restore.timeout (domain=transcript, surface=desktop, build=cowboy-v..., trace_id=s:sess-...). Read diagnostics.ui_anomalies({ query: { window: "24h", trace_id: "s:sess-..." } }).`

### 4.2 Unified 4-Tab Read-Only Surface (`web/src/observability/`)

1. **Performance (`PerformanceSloPanel.tsx`)**:
   - Summary KPI strip (Pilot scope pill, Passing SLOs, Warn/Breach count, Main-Thread Stall p95).
   - Surface (`All`/`Desktop`/`Mobile`) & Engine (`All`/`Blink`/`WebKit`/`Gecko`) filter pills + Window (`1h`/`24h`/`7d`) selector + explicit Refresh.
   - SLO table showing Operation/Milestone, Population (`surface`/`engine`/`build`), Samples, Delivery Coverage %, p50/p95/p99 upper bounds, Budget target, Status badge (`Pass`/`Warn`/`Breach`/`Insufficient`/`Incomplete`/`Observed`), lightweight inline SVG sparkline (`role="img"`, honoring `prefers-reduced-motion`), and **"Copy `/matrix:perf`"**.
   - Explicit notice when `truncated === true`, `pilot.enabled === false`, or HTTP `403` (operator-only empty state).
2. **Bugs & Anomalies (`BugsAnomaliesPanel.tsx`)**:
   - Domain chips matching the exact 6 backend domains (`transcript`, `richtext`, `draft`, `queue`, `delivery`, `network`) plus `incidents` tab/badge for `runtime_incidents`.
   - Severity filter (`All` / `warning` / `error` / `critical`), retention-coverage banner when `retention_limited === true` showing `oldest_record_ms`.
   - Bounded recent list (`<= 50` rows) with timestamp, severity badge, domain/code, surface/build, trace ID badge, redacted summary, and **"Copy `/matrix:perf`"**.
3. **Diagnostic Logs (`UsageLogs`)**:
   - Embeds existing read-only `UsageLogs` viewer cleanly inside the same surface.
4. **Storage & Health (`ClioStorageHealthPanel.tsx`)**:
   - Read-only capacity & rotation cards displaying **actual measured** bytes, segment counts, `oldest_record_ms`, degraded-layout indicator (`active.prev.jsonl`), and eviction/drop/error counters for `frontend-performance`, `ui-logs`, `controller-logs`, `matrix.sqlite3` DB + daemon RSS/cgroup, and `ClientStorageInfoSection`.
   - Read-only Pilot & Telemetry status card with note: *"Observability settings and remediation are managed by AI via `/matrix:perf` and Matrix CLI/MCP."*

### 4.3 Desktop & Mobile Navigation Integration
- **Desktop Settings v4 (`web/src/desktop/controlCenterTabs.ts`, `DesktopSettingsCenter.tsx`, `OperationalSections.tsx`, `UsageQuotasSection.tsx`, `settingsSearch.ts`)**:
  - Add top-level section **"Observability & Performance"** in `SETTINGS_V4_SECTIONS` (between `"Usage & Quotas"` and `"Account, Security & Diagnostics"`).
  - Route legacy `ControlCenterTab` `"logs"` straight to `"Observability & Performance"` (initial sub-tab `"logs"`).
  - Remove duplicate inline `UsageLogs` card from `UsageQuotasSection` so Logs lives in one canonical read-only dashboard.
  - Keep `AccountDiagnostics` (`Section8Account`, `Experiments`, `SessionMaintenancePanel`, `TelemetryBindingPanel`, `CodeBuffer*`) untouched so existing operator recovery & telemetry binding unit/browser tests remain 100% green.
- **Mobile Settings (`web/src/settings/MobileSettingsRoutesView.tsx`, `DesktopSettingsPrimitives.tsx`, `MobileSettingsNavigation.tsx`)**:
  - Add `"observability"` route rendering `<ObservabilityDashboard compact />`.
  - Keep legacy `"logs"` route ID valid (rendering `<ObservabilityDashboard compact initialTab="logs" />`).

---

## 5. Track D — Phase 2 Automated Performance Gates (`docs/frontend-performance-budgets.md`)

1. **500-Session Fixture & Exact 10-Scenario Parity (`web/src/desktopPerfBrowserFixture.tsx`, `tools/desktop-perf-profile.ts`)**:
   - Preserve `?sessions=250` default for A/B backwards compatibility; add `?sessions=500` with exact **120 / 80 / 80 / 220 unfoldered** multi-folder distribution (`docs/frontend-performance-budgets.md` §3.1).
   - Keep **all 6 existing scenarios** (`idle`, `churn`, `stream`, `switch`, `type`, `new-from`) AND add the **4 Phase 2 scenarios** (`sidebar-nav`, `sidebar-menu`, `sidebar-drag`, `restore-deadlock`) = **10 total scenarios**.
   - Split `switch` into pre-warmed (`memory`/`replica`) cohort and network cohort (net of synthetic `delay(30)`), capturing `PerformanceMonitor` `shell` & `first_screen` marks.
   - Run **Pass 1 unprofiled** (`K >= 5` trials per scenario, configurable `--trials`, default 5) for authoritative budget verdicts, and optional **Pass 2 CPU-profiled** (`--profile`) for V8 hotspot attribution only.
   - Sample `/proc/loadavg` and `/proc/pressure/cpu` **before AND after every scenario**; if `loadavg1m >= 4.0` or CPU PSI `some avg10 > 5.0` on any scenario, mark receipt `verdict: "invalid"` with exact per-scenario noise telemetry (never bogus `pass`/`fail`!).
   - Emit `cowboy.desktop-perf-budget/v1` JSON receipt containing `schema`, `revision_sha`, `sessions`, `trials_per_scenario`, `verdict`, `host_noise` (per-scenario pre+post), `scenarios[]` (raw trial arrays + medians/p95s), and per-`PERF-LAB-01..10` verdicts sourced from `contracts/frontend-performance-budgets.json`.
2. **Zero-Dep ESTree Static Anti-Pattern Ratchet (`tools/check-perf-antipatterns.ts` + `web/perf-waivers.json`)**:
   - Uses locked `prettier/plugins/typescript.mjs` (`ts.parsers.typescript.parse(...)`, zero new dependencies, verified in Bun) across **all of `web/src/`** (excluding `*.test.ts*`):
   - **`PERF-ST-01` (baseline `0`, zero waivers)**: Flags ALL 15 layout-forcing APIs from [the current static-ratchet contract](../../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers) (`getBoundingClientRect`, `getClientRects`, `getComputedStyle`, `offsetTop`, `offsetLeft`, `offsetWidth`, `offsetHeight`, `offsetParent`, `clientWidth`, `clientHeight`, `scrollTop`, `scrollHeight`, `innerText`, `focus`, `scrollIntoView`) inside `.sort()` / `.toSorted()` callbacks **and same-file named comparator helper functions**. W1-D also fixes the 2 pre-existing `origin/main` offenders (`web/src/desktop/commands/hintTargets.ts` and `web/src/desktop/commands/desktopCommandHelpers.ts`) to pre-measure rects once before `.sort()` so the 0-baseline check passes cleanly on day 1!
   - **`PERF-ST-02` (non-increasing baseline)**: Flags CSS `transition`/`transitionProperty` animating `height`/`max-height` and MUI `<Collapse>` usage against `web/perf-waivers.json` using the exact normative waiver schema `{ rule_id, scope, reason, owner, expires }` ([the current waiver contract](../../specs/ui/web/shell-continuity-and-perf.md#req-wb8a13-static-performance-findings-require-exact-expiring-waivers)), rejecting expired waivers or any new unwaived occurrence.
3. **Contract-ID Audit (`tools/frontend-performance-contracts.test.ts` — `PERF-ST-03`)**:
   - Placed in `tools/` (alongside `tools/frontend-performance-contract_test.ts`) so `cowboy-web-check` (`flake.nix` `web-test-src`) never fails trying to read `docs/` outside `web/`.
   - Parses every `PERF-CI-*` ID from `docs/frontend-performance-budgets.md` §2.1–§2.2, verifies each ID appears in an **active (non-`test.skip`, non-`test.todo`) test title** in its listed enforcing `*.test.ts*` file(s), and **rejects orphan `PERF-CI-*` IDs** in test titles that are not in the spec!
   - W1-D updates `docs/frontend-performance-budgets.md` (`PERF-CI-02` test path, `PERF-ST-03` test path, `PERF-PROD-05` Clio `main_thread_stall` alignment) and tags the exact active test titles in the enforcing `*.test.ts` files with `[PERF-CI-01]`..`[PERF-CI-13]` so Wave 1 `check-compact` passes green on day 1!
4. **`justfile` Wiring**:
   - Add `perf-antipattern-check` (`bun tools/check-perf-antipatterns.ts`) and include `tools/frontend-performance-contracts.test.ts` in `just check-compact` / tool tests.

---

## 6. Execution Plan & Strictly Disjoint Delegation Waves

Every file below belongs to **at most one task in Wave 1** (verified disjoint).

### Wave 1 (3 Parallel Sol Executors — Base = Latest `origin/main`)

| Task | Executor Preset | Strictly Owned Paths | Verification |
|---|---|---|---|
| **W1-A: `/matrix:*` Prefix & `/matrix:perf` Skill** | `codex/sol-6-2-medium` | `src/cowboy_skills_catalog.rs`, `src/cowboy_skills_catalog/perf/SKILL.md` (new), `src/agent_mcp/skills/tests.rs`, `components/store/src/store/preferences/skills.rs`, `components/server-runtime/src/server/cowboy_skills.rs`, `components/server-runtime/src/agent_api.rs`, `web/src/integration/cowboySkillExpansion.ts`, `web/src/integration/CowboyIntegrationSettings.tsx`, `web/src/integration/cowboySkills.test.ts`, `web/src/composer/slashCommandIntent.ts`, `web/src/composer/slashCommandIntent.test.ts` | `cargo test` (skills/preferences/mcp), `just typecheck`, `just structure-check`, `just test-web` (skills + slashCommandIntent + integration) |
| **W1-B: Clio-Native Observability Backend, `main_thread_stall`, & MCP** | `codex/sol-6-2-max` | `flake.nix` (`cowboy-src` contracts/fixtures only), `contracts/frontend-performance-budgets.json` (new), `contracts/agent-api-coverage.json`, `src/lib.rs`, `src/otlp.rs`, `src/otlp/controller/frontend_performance.rs`, `src/ui_logs.rs`, `src/logs/storage.rs`, `src/logs/storage/append.rs`, `src/observability.rs`, `src/observability_overview.rs` (new), `components/server/src/server.rs`, `components/server-routes/src/lib.rs`, `components/server-runtime/src/server/state.rs`, `components/server-runtime/src/server/observability_api.rs`, `components/server-runtime/src/agent_api/control.rs`, `components/server-agent-api/src/server/agent_api/control.rs`, `components/server-agent-api/src/server/agent_api/control_tests.rs`, `components/server-auth/src/server/http_policy.rs`, `components/server-auth/src/server/product_auth_api/login.rs`, `web/src/services/performanceMonitor.ts`, `web/src/observability.ts`, `web/src/mainThreadStalls.ts`, `web/src/auth/authTypes.ts`, `web/src/desktopViewportBrowserConformance.tsx`, `tools/frontend-performance-contract_test.ts`, `docs/client-opentelemetry.md`, `.agents/skills/frontend-performance/SKILL.md` | `cargo test` (otlp, ui_logs, logs::storage, observability_overview, http_policy, agent_api coverage, golden parity), `bun test tools/frontend-performance-contract_test.ts`, `just check-compact` |
| **W1-D: Phase 2 Perf Gates, AST Ratchet, & 500-Session Harness** | `codex/sol-6-2-medium` | `web/src/desktopPerfBrowserFixture.tsx`, `web/src/desktop/commands/hintTargets.ts`, `web/src/desktop/commands/desktopCommandHelpers.ts`, `tools/desktop-perf-profile.ts`, `tools/check-perf-antipatterns.ts` (new), `web/perf-waivers.json` (new), `tools/frontend-performance-contracts.test.ts` (new), `justfile`, `docs/frontend-performance-budgets.md`, and `[PERF-CI-01..13]` test-title tags only in the §2.1–§2.2 enforcing test files (`web/src/sessionTree.test.ts`, `web/src/sessions/SessionListRows.test.ts`, `web/src/ui/primitives/ContextDock.test.ts`, `web/src/ui/tooltip/LayerTTooltip.test.ts`, `web/src/desktop/tiling/DesktopCockpitShell.test.ts`, `web/src/desktop/attention/useDesktopAttentionController.test.ts`, `web/src/SessionDestinationTree.test.ts`, `web/src/SessionContextPicker.test.ts`, `web/src/desktop/commands/desktopCommandHelpers.test.ts`, `web/src/desktop/commands/desktopSurfaceKeydown.test.ts`, `web/src/desktop/commands/desktopKeyOwnership.test.ts`, `web/src/desktop/desktopLayerFocusStore.test.ts`, `web/src/transcript/useTranscriptAnchorEffects.test.ts`, `web/src/transcriptScrollPerf.test.ts`, `web/src/MermaidDiagram.test.ts`, `web/src/transcriptSessionCache.test.ts`, `web/src/replica.test.ts`, `web/src/deliveryPolicy.test.ts`) | `bun tools/check-perf-antipatterns.ts`, `bun test tools/frontend-performance-contracts.test.ts`, `just typecheck`, `just structure-check`, `just test-web`, live `desktop-perf-profile` run verifying `cowboy.desktop-perf-budget/v1` receipt |

**Wave 1 Integration Gate**:
- Integrate W1-A, W1-B, W1-D cleanly onto fresh `origin/main` (note: W1-D can read `contracts/frontend-performance-budgets.json` if present or share defaults, and after Wave 1 merge wire exact shared JSON constants if needed).
- Run full `nix develop -c env RUST_TEST_THREADS=4 just check-compact` (must exit 0).

### Wave 2 (1 Sol Executor — Base = Integrated Wave 1 Commit)

| Task | Executor Preset | Strictly Owned Paths | Verification |
|---|---|---|---|
| **W2-C: Unified Read-Only Observability, Performance & Bugs GUI** | `codex/sol-6-2-max` | `web/src/api/observabilityApi.ts` (new), `web/src/observability/**` (new), `web/src/desktop/controlCenterTabs.ts`, `web/src/settings/v4/DesktopSettingsCenter.tsx`, `web/src/settings/v4/OperationalSections.tsx`, `web/src/settings/v4/UsageQuotasSection.tsx`, `web/src/settings/v4/settingsSearch.ts`, `web/src/settings/MobileSettingsRoutesView.tsx`, `web/src/settings/DesktopSettingsPrimitives.tsx`, `web/src/MobileSettingsNavigation.tsx`, plus unit & browser conformance tests | `just typecheck`, `just structure-check`, `(cd web && bun run lint)`, `just test-web`, `just build-web`, live Chromium verification in Light & Dark themes (Desktop + Mobile viewports) verifying zero console errors, zero mutation buttons, `403` empty state, working 4 tabs, and `/matrix:perf` clipboard handoff |

---

## 7. Rollout & Verification Sequence (Controller-Before-Web)

1. Integrate Wave 2 onto fresh `origin/main`, run full `nix develop -c env RUST_TEST_THREADS=4 just check-compact` (exit 0) + `just build-web`, and push `origin/main`.
2. Confirm zero active delegated sessions or managed reviews before restarting Controller.
3. Build `nix build .#matrix-controller-release`, run `matrix serve --check-startup-admission` against live `/var/lib/matrix/matrix.sqlite3` and rollback target.
4. Activate `matrix-controller-release`; verify `matrix.service` `active/running`, `http://127.0.0.1:3333/healthz == ok`, receipt `outcome == succeeded`, and smoke-check:
   - `GET /api/observability/overview?window=24h` (authenticated Operator) returns valid Clio-native JSON; unauthenticated / non-operator returns `401`/`403`.
   - `matrix.skills.load("perf")` returns `/matrix:perf` with valid digest and read-only config.
   - `matrix.control.read("diagnostics.observability_overview", { query: { window: "24h" } })` returns matching aggregate JSON (`<= 16 KiB`).
5. Build and activate `matrix-web-release`; verify `/var/lib/workshop-component-deployments/cowboy-web/current.json` (`outcome: succeeded`, `published: true`), `/version` hash update, `/sw.js`, and live Desktop + Mobile Observability & Performance UI in Light & Dark themes.
6. **Workshop pilot scope stays on already-approved `desktop-blink`**: zero `service.toml` mutation and 100% safe rollback. Any future expansion (`desktop-webkit`, `mobile-webkit`) requires its own device/A/B overhead receipt and explicit pre-rollback `matrix config check --scope service` verification.
7. **Machine-side MCP discovery note**: Controller + Web rollout immediately activates `/matrix:perf` via Composer slash expansion, `matrix.skills.load("perf")`, `matrix.skills.config("perf")`, and `Settings → Matrix Integration`. Native Machine-side `skills/list` / `prompts/list` / `resources/read skill://perf/...` discovery updates automatically on the next `cowboy-workers` / Machine component rollout.

---

## 8. Non-Blocking Follow-Up: Fleet-Wide Victoria Retirement

Under this plan, Matrix's frontend performance SLOs (`PERF-PROD-01..05`), UI bug/anomaly triage, and `/matrix:perf` workflows are **Clio-native with zero Victoria dependency**. Retiring Workshop's host-level `victoriametrics.service` and `victorialogs.service` remains a separate Columbus infrastructure follow-up requiring:
1. Adding a visible-session-hours denominator to Clio frontend-performance reporting if per-hour stall rates (beyond `p95` duration + active sample counts) are needed for fleet-wide SLA rollups.
2. Auditing and migrating non-Matrix Workshop consumers (Argus, the overlay network, Vector/journald, legacy pre-rollout browser bundles emitting `long_tasks`).
3. Adding lightweight time-bucketed metric rollup (`clio metrics --step`) to Clio CLI if host-level systemd/exporter scrape dashboards need multi-day step aggregation.
