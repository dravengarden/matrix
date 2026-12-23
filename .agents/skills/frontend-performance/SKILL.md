---
name: frontend-performance
description: Continuously audit, reproduce, optimize, and guard Matrix frontend performance using the Controller host's auto-rotated Clio aggregate reports and UI anomalies, isolated Lab profiling, and deterministic CI count gates.
---

# Matrix continuous frontend performance optimization

Keep this skill canonical in the Matrix repository at
`.agents/skills/frontend-performance`. Follow the ratified normative specs:

- App budgets, verification tracks, and Clio auto-rotation contract:
  [Frontend measurement and acceptance budgets](../../../specs/ui/web/performance-budgets.md)
  and [deterministic shell performance](../../../specs/ui/web/shell-continuity-and-perf.md)
- Monitor operations, admission, and same-build A/B acceptance:
  [client-opentelemetry.md](../../../docs/client-opentelemetry.md#frontend-performance-monitor)
- Mobile swipe/compositor contract:
  [mobile-spatial-presentation.md](../../../docs/mobile-spatial-presentation.md)
- Cross-app charter & anti-patterns (`AP-01`–`AP-10`): Columbus
  `conventions/performance.md`

## Continuous optimization loop

Run this closed loop whenever investigating reported lag, auditing a release, or
executing a scheduled performance review:

### 1. Observe (aggregate-only, local-first Clio)
- Verify collection health first (never assume live telemetry is flowing):
  - `telemetry.frontend_performance_pilot` and `telemetry.frontend_performance_scope`
    in live service configuration.
  - Auto-rotation health in `/var/lib/matrix/frontend-performance/store.json`
    (30d / 1 MiB segment / 16 MiB cap) and `/var/lib/matrix/ui-logs/policy.json`
    (14d / 8 MiB segment / 64 MiB zstd).
  - Active timers: `matrix-frontend-performance-daily.timer` and
    `matrix-frontend-performance-observe.timer`.
- Read the bounded local diagnostics with Matrix MCP (operator only):
  - `matrix.control.read("diagnostics.observability_overview", { query: { window: "7d" } })`
  - `matrix.control.read("diagnostics.ui_anomalies", { query: { window: "24h", domain: "transcript", limit: 30 } })`
  - Narrow the overview by `surface` and `engine`, or request trends explicitly.
    Use the same query envelope for a code/level/trace-ID anomaly filter.
  - Check `diagnostics.incidents` and `diagnostics.logs` for related runtime faults.
  - Historical closed daily reports remain in
    `/var/lib/matrix-frontend-performance/YYYY-MM-DD.jsonl`.
    Never feed raw per-page OTLP records or principal hashes into model context.
- Compare identical `(operation, engine, platform, surface, milestone, build, source, outcome)`
  cohorts only. Require `coverage_status: "valid"`, `truncated: false`,
  `sample_count >= 20` and `delivery_ratio >= 0.8` before interpreting a percentile.
  Never merge Blink and WebKit series; record unknown tails separately from
  observed loss. Treat insufficient/incomplete/observed verdicts honestly.
- Cross-check UI anomaly coverage/retention and viewport restore timeout or
  offset fallback, scroll, delivery and network diagnostics. Use the local
  `main_thread_stall` active cohort for recurring >500 ms observed stalls;
  do not infer a per-session-hour rate without that denominator.


### 2. Isolate & attribute (clean Lab, never signed-in production)
- Never profile against a signed-in production browser profile.
- Check host noise (`/proc/loadavg < 4` and low `/proc/pressure/cpu`) before and
  after running `just desktop-perf-profile`. Treat noisy-host runs as `invalid`,
  never as pass or fail.
- Separate verdict runs (CPU profiler off) from attribution runs (250 µs V8 CPU
  profiler on). Rank hotspots by self-time and count of forced synchronous
  layouts, React context propagations, Emotion style serializations, and GC.
- Report up to three concrete, evidence-backed bottlenecks with exact file/line
  root causes before writing code.

### 3. Fix & lock in deterministic regressions
- Make the smallest orthogonal fix (delegate parallel disjoint slices to Astra 6.3
  when multiple independent hotspots exist).
- Preserve trusted input, focus restoration, keyboard grammar, scroll anchors,
  IME composition, and Mobile 1:1 swipe (`touchGestures.ts` / `mobile-spatial-presentation.md`).
- **Mandatory regression lock**: every production stall, blank screen, or
  render storm fixed MUST leave behind at least one zero-flake `ci-count` unit
  test (render counts, mounted DOM cap, layout-read spy count, observer rescan
  count, or fake-timer watchdog bound) and/or a `lab` scenario so it cannot
  regress.
- Check all 10 cross-app anti-patterns (`AP-01`–`AP-10`) before finishing.

### 4. Verify & verify zero telemetry overhead
- Run `just typecheck`, `just structure-check`, `(cd web && bun run lint)`,
  `just test-web`, and `just check-compact` inside `nix develop`.
- Compare before/after clean-host `just desktop-perf-profile` receipts.
- Whenever touching `FrontendPerformancePilot`, `performanceMonitor.ts`,
  `performanceCapture.ts`, or expanding admission scope, run same-build off/on
  `just desktop-performance-ab` to prove zero added long tasks and overhead
  within documented bounds.
- Desktop Chromium does not prove physical iOS/WebKit smoothness: keep Mobile
  and Desktop WebKit claims gated on physical-device acceptance (XCUITest +
  Instruments) per `client-opentelemetry.md`.

### 5. Ship, observe, and ratchet
- Ship following the repo's release procedure (web-only fixes activate
  `matrix-web-release` without restarting Controller; new `PerformanceMonitor`
  operations must ship Controller admission before Web emission).
- Verify matching post-deploy field cohorts in the Clio diagnostics and daily reports
  over the following 1–7 days.
- Ratchet `ci-count` / `ci-static` baselines downward once verified; tighten
  wall-clock `lab` budgets only from clean-host `K >= 5` trial distributions
  plus noise margin.
