---
description: Read before changing frontend lab workload, capture, production cohorts, budget verdicts or verification policy.
---

# Frontend measurement and acceptance budgets

### req-0nj8ry: Reference workload and five independent acceptance tracks

Lab defaults to 500 retained active non-trashed sessions, a multi-folder
120/80/80/220-unfoldered tree and tool-heavy transcripts. Preserve the
separate 250-session A/B overhead fixture via explicit session-count
parameter, not a changed baseline. Sidebar ordinary navigation uses DOM
order with paint isolation/content visibility; do not JS-virtualize the
SessionList in a way that loses keyboard/drag ownership.

Every budget has one track: ci-count (deterministic Bun), ci-static (AST),
lab (quiet, unprofiled real browser receipt), device (physical WebKit
experience) or prod (approved aggregate). Use
`contracts/frontend-performance-budgets.json` for machine-readable
numeric thresholds; the normative interpretation here must agree with
those values. Do not turn noisy lab results or physical-device timings
into host-CPU-flaky CI assertions.

Source: `web/src/desktopPerfBrowserFixture.tsx`,
`tools/desktop-performance-ab.ts`, `tools/desktop-perf-profile.ts`.

- Verified-by: `test:tools/frontend-performance-contract_test.ts::shared production threshold edges are admitted histogram bounds and Lab IDs are complete`
- Verified-by: `test:web/src/desktop/sidebar/DesktopNavigator.test.ts::desktop sidebar skips offscreen row work except during drag and preserves clickability`

### req-msws1v: Quiet unprofiled Lab verdicts measure the required scenarios

Use a profiler-off verdict pass, separate 250us CPU profile attribution
pass. Record at least five repeated trials per scenario on the 500-session
fixture. Sample loadavg1m and CPU PSI some avg10 before and after every
scenario; >=4 load or pressure beyond the configured 5 threshold invalidates
the verdict. Single-trial smoke and profiled runs are not acceptance.
Directly measure PerformanceMonitor shell/first_screen; separate prewarmed
memory/replica from network-delayed switches net of the artificial delay.
Prefer p95 frame gaps/missed vsync counts to single max-frame outliers.
Calibrate hard fails from a clean baseline median plus max(off/off 95th
paired noise bound, one frame); retain the explicit initial bounds until
accepted calibration. Measurements live in revisioned receipts.

| ID / scenario | Target | Initial hard-fail boundary |
| --- | --- | --- |
| PERF-LAB-01 idle/churn/stream/type | median 0 long tasks (>50ms), p95 gap <=16.8ms | >1 median long task or p95 >33.4ms |
| PERF-LAB-02 switch, warm | shell <=33ms, first_screen <=75ms | warm first_screen >150ms |
| PERF-LAB-03 new-from, net of synthetic delay | open <=200ms, menu <=33ms | open >400ms |
| PERF-LAB-04 type, trusted keydown | 0% >=50ms; dispatch delay <=16ms | >=1% slow keys (>=50ms) |
| PERF-LAB-05 sidebar-nav, 30 consecutive motions | p50 gap <=16ms, p95 <=25ms, 0 long tasks | p95 >33ms or >0 long tasks |
| PERF-LAB-06 sidebar-menu, five open/closes | median open <=33ms, 0 long tasks | >80ms |
| PERF-LAB-07 sidebar-drag across 15 rows | p95 gap <=16.8ms | >33.4ms |
| PERF-LAB-08 restore-deadlock with no scroll | mask <=800ms | mask visible at 1,500ms |
| PERF-LAB-09 transcript geometry | abs drift <=2px; blank gap <=16px; 0 streaming collapses | any violation on fixed viewport/DPR/font matrix |
| PERF-LAB-10 boot/reconnect/growth | boot-ready, non-increasing entry gzip ceiling, DOM growth <=5% after GC across 20 switches; report heap/catch-up | tracked gap; calibrate with workload |

A receipt uses `cowboy.desktop-perf-budget/v1`, revision, host noise
pre/post, workload, trials and per-ID pass/warn/fail/invalid. Current
interactive runner covers 01–08; 09/10 are explicitly unmeasured there,
not passes. An invalid measured scenario needs a rerun on a quiet host.

- Verified-by: `manual:Run just desktop-perf-profile on a quiet isolated browser (parameterized recipe); require a valid receipt for its measured scenarios.`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::shared production threshold edges are admitted histogram bounds and Lab IDs are complete`

### req-3hc0rg: Physical-device track has its own criteria

Device budgets (not claims of completed acceptance):

| ID / flow | Target / hard fail |
| --- | --- |
| PERF-DEV-01 mobile drawer/pager on iPhone/iPad | zero missed vsyncs at actual refresh (16.67ms at 60Hz, 8.33ms at 120Hz); state write or style invalidation before first tracking frame fails (read-only clean-layout guard allowed) |
| PERF-DEV-02 mobile long-session scroll, restore and OS IME | no stuck mask or WKWebView reload under 500-session pressure; blank deadlock/content crash fails |
| PERF-DEV-03 Desktop WebKit scrollback and switch | separate engine cohort; no uncompensated prepend jump >2px or stuck restore mask |

Use actual supported device flow evidence (XCUITest/Instruments for physical
iOS/iPadOS, Safari/WebKit Desktop). Shared logic and isolated Chromium
CDP, WebKitGTK or Simulator cannot certify physical compositing/IME.
The owner still requires smooth swipe/scroll without interrupted input.

- Verified-by: `test:web/src/mobileSpatialDrawer.test.ts::mobile drawer keeps clipping and shadows off the heavy surface`
- Verified-by: `manual:Physical iOS/iPadOS and Desktop WebKit flow/geometry acceptance for PERF-DEV-01 through 03; isolated browser tests cover logic only.`

### req-9f6aka: Only eligible aggregate cohorts produce field verdicts

Closed cohorts are desktop-blink, desktop-webkit, mobile-webkit (tablet
included) and all as their union, with live principal-bound admission.
WebKit expansion requires same-build overhead acceptance first. Legacy
01–06 are the Desktop Blink budgets. Desktop, Mobile and Tablet WebKit each
have their own (`production.webkit_cohorts`, IDs with the suffix `-WEBKIT`);
no verdict pools an engine or a surface with another one, and a cohort
without budgets is `observed`. None is a physical-device smoothness assertion.

Percentiles are fixed histogram bucket upper bounds (5,10,16,33,50,75,
100,150,200,250,300,400,500,750,1000 ms), only if samples >=20, observed
delivery coverage >=80% and complete/non-conflicting evidence supports the
estimate. Missing/invalid/overflow-only populations are not pass.
Low delivery stays `incomplete`, with one exception: a breach that the
delivered samples already prove is a `breach` with `certain_breach`, its
coverage still `incomplete` and its percentiles still absent. That is a
recurring stall count, or a p95 that stays over the limit even if every
undelivered sample was fast. Conflicting retries prove nothing.
Deduplicate retried histogram points within a page/operation/sequence by
the complete admitted label tuple, including stall context and UI-response
kind/trigger. Different contexts within a coalesced batch remain distinct;
conflicting repetitions of the same point or delivery snapshot still make
coverage incomplete.

| ID | Target / escalation |
| --- | --- |
| PERF-PROD-01 warm memory/replica switch | shell p95 <=33ms, first_screen <=100ms (75ms target after optimization); >150ms escalates |
| PERF-PROD-02 scrollback | end p95 <=400ms, mount_wait <=100ms; >750ms or >300ms escalates; source split only when admitted |
| PERF-PROD-03 long input >=50ms | compare count per active typing hour; baseline advisory until denominator available |
| PERF-PROD-04 cached viewport restore | p95 <=150ms, timeout rate <0.5%; timeout spike or >1,500ms escalates |
| PERF-PROD-05 active main-thread stall (Blink) | recurring >500ms outside cold boot = P0 triage; legacy long-task export stays advisory without correct population/denominator |
| PERF-PROD-06 shared ui.response paint | overlay/view p95 <=100ms; >250ms escalates, action observed only |

WebKit budgets keep the product target as the pass bound, so reality slower
than the target reads `warn`, never `pass`. The breach bound is what ordinary
builds stayed within when it was chosen, at most 500 ms for a paint:

| ID | Target p95 | Breach p95 above: Desktop / Mobile / Tablet |
| --- | --- | --- |
| PERF-PROD-01-WEBKIT shell, memory / replica | 33ms | 250 / 200 / 200ms; 150 / 75 / 75ms |
| PERF-PROD-01-WEBKIT first_screen, memory / replica | 100ms | 150 / 150 / 150ms; 500 / 200 / 200ms |
| PERF-PROD-02-WEBKIT end; mount_wait | 400ms; 100ms | 500 / 500 / 500ms; 400 / 200 / 200ms |
| PERF-PROD-05-WEBKIT active main-thread stall | 50ms | 300 / 200 / 200ms |
| PERF-PROD-06-WEBKIT ui.response paint, overlay; view | 50ms | 500 / 400 / 400ms; 500 / 300 / 300ms |

Two or more active stalls over 500ms outside boot are a breach on every
judged surface, whatever the sample count or the delivery. Tighten a breach
bound when reality improves; do not raise one to silence a slow build.

Keep production receipts and changing measurements outside specs.

- Verified-by: `test:src/observability_overview/tests.rs::webkit_surfaces_have_their_own_budgets_and_recurring_stalls_breach_on_each`
- Verified-by: `test:src/observability_overview/tests.rs::low_delivery_keeps_a_breach_that_the_missing_samples_cannot_undo`
- Verified-by: `test:tools/frontend-performance-report_test.ts::suppresses percentiles for losses, conflicts, incomplete, tiny or overflow-only data`
- Verified-by: `test:src/observability_overview/tests.rs::frontend_performance_coalesced_context_batches_keep_distinct_histograms`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::shared production threshold edges are admitted histogram bounds and Lab IDs are complete`
- Verified-by: `test:web/src/frontendPerformancePolicy.test.ts::the performance pilot requires a matching live authenticated status`
- Verified-by: `test:web/src/frontendPerformancePolicy.test.ts::closed WebKit cohorts recognize native-shell UA without a version token`

### req-7vk3hd: Each build is compared with the earlier builds of its cohort

An absolute limit misses a regression that stays under it. For the same
operation, milestone, platform, surface, engine, source, outcome and
UI-response kind/trigger, compare each build seen on the reported day with
the pooled earlier builds of the last seven days, by the share of samples
over 200, 250 and 500 ms. `production.build_comparison` holds the rule:

- Fewer than 20 samples, 100 earlier samples or 3 earlier builds is
  `insufficient_evidence`, not a result.
- `regression` needs, at one bound, at least 5 slow samples, a share at least
  3 percentage points higher and at least twice the earlier one, and a
  one-sided Fisher exact p-value of at most 0.0001.
- A regressed build does not join the baseline of the builds after it.
- Low delivery or an incomplete query marks the evidence `incomplete`; it
  does not hide a regression.
- A milestone that this version does not know is compared like any other.
  Milestones that repeat another one's samples are listed and skipped.

The daily report and `diagnostics.observability_overview` apply the same rule
to the evidence each of them has. Neither adds a store, a timer or capture.

- Verified-by: `test:tools/frontend-performance-report_test.ts::flags the 24 December builds and keeps ordinary neighbouring builds quiet`
- Verified-by: `test:tools/frontend-performance-report_test.ts::small samples and thin baselines are insufficient evidence`
- Verified-by: `test:tools/frontend-performance-report_test.ts::the daily report compares its day with the archived ones and keeps low delivery visible`
- Verified-by: `test:src/observability_overview/tests.rs::build_comparison_flags_the_24_december_builds_and_no_ordinary_one`
- Verified-by: `test:src/observability_overview/tests.rs::overview_exposes_bounded_build_regressions_within_the_filters`

### req-qqtn73: Zero hot-path cost and bounded local aggregate evidence

Capture uses in-memory bounds (MAX_ACTIVE=32, MAX_PENDING_PER_OPERATION=32),
no DOM/storage reads in the interaction path. Drain at five-minute cadence
in idle slices <=16 samples and <=4 callbacks, or one sample per quiet
on-time timer turn on WebKit without native idle scheduling. Yield to
scroll, composition, hidden/offline state. Same-build paired A/B before
enabling or widening `telemetry.frontend_performance_pilot/scope`: zero
added long tasks and latency within the agreed paired-median bounds,
live toggle for rollback. Do not infer field admission from the isolated
WebKit microbenchmark alone.

Use only Workshop-local PerformanceMonitor histograms and closed Clio aggregate
reports or bounded UI anomaly queries; no raw per-page OTLP/principal hashes
for agent triage and no histogram export to VictoriaMetrics. Owner-ratified
dual-cap rotation (host-owned archive/timer policy distinct from code):

| Store | Retention and bounds |
| --- | --- |
| Local frontend histograms | 30 days, one-day rotation, 1MiB segment, 16MiB total (128MiB host ceiling), no runtime forwarding |
| Daily Clio aggregates | 90 days, 32MiB total, 2MiB max/report |
| UI diagnostic logs | 14 days, one-day rotation, 8MiB segment, 64MiB total, zstd level 3 |

Do not widen capture or retain raw/private content to improve measurements.

Source: `web/src/services/performanceMonitor.ts`,
`web/src/performanceCapture.ts`, `web/src/performanceIdle.ts`,
`docs/client-opentelemetry.md`.

- Verified-by: `check:desktop-performance-ab`
- Verified-by: `check:logs-conformance`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::each frontend operation is documented, admitted, reported and exercised by a browser fixture`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::the optional stall capability is live and principal-bound, and observed durations keep their phase`
- Verified-by: `manual:Inspect aggregate retention and A/B receipts for the exact admitted host/build before expanding field scope.`

### req-z419ae: In-memory aggregation of performance evidence

When the Controller admits `performance_aggregation_v1`, a collector merges
its samples in memory. This replaces the queue and drain figures of
req-qqtn73 for that collector; its other rules still apply.

- Per operation it holds 16 end and 96 total label sets. A sample over a
  bound is dropped whole and counted.
- It checks every two minutes, or after 30 seconds when busy or retrying.
  Each check allows <=4 idle turns, each with one request of <=24 label sets
  (<=16 on a WebKit quiet turn). Every turn delivers all completed ends.
- Without the capability, or after a Controller withdraws it, the collector
  queues samples as before and sends no new milestone.

- Verified-by: `test:web/src/performanceAggregation.test.ts::the hard label-set bounds drop whole samples and count each one`
- Verified-by: `test:web/src/performanceAggregation.test.ts::aggregated checks wait four periods, but a busy page is asked again after one`
- Verified-by: `test:web/src/performanceAggregation.test.ts::an older Controller receives every operation without a new milestone or a larger point`
- Verified-by: `test:web/src/performanceAggregation.test.ts::a refused aggregated interaction request withdraws the capability from its owner`

### req-cwqqab: Performance policy separates deterministic gates, release evidence and triage

CI count/static contracts block the complete gate. PERF-ST-01/02
apply the AST policy over all web/src with one-for-one expiring waivers
only for the allowed static rule (never waive sort layout reads, never
carry expired or unused waivers). PERF-ST-03 keeps every PERF-CI-* ID
mapped to active not skipped/todo test title(s), with no orphan tests;
PERF-ST-04 matches each operation to docs, Controller admission,
report support and exercising fixture. New emission requires Controller
admission first or gated capability, no silent drops at old Controllers.

For hot-path changes (SessionList, Transcript, DesktopCockpitShell,
desktop/commands, SessionDestinationTree or store fan-out) require the
appropriate unprofiled lab receipt before release; invalid measured
receipts must be rerun, not marked passing. Physical device flows retain
their separate track. Production anomalies trigger aggregate triage;
when root-caused add a deterministic count or lab regression guard.

- Verified-by: `test:tools/frontend-performance-contracts.test.ts::PERF-ST-03: every documented count contract has active tests and no orphan IDs`
- Verified-by: `test:components/store/src/store/transcript_anchors.rs::completed_backfill_is_readable_while_sqlite_writer_is_held`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::each frontend operation is documented, admitted, reported and exercised by a browser fixture`
- Verified-by: `test:tools/check-perf-antipatterns_test.ts::waivers are consumed one-for-one, expire, and cannot waive layout reads`
