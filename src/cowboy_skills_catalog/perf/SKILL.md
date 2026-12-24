---
name: perf
description: Diagnose and fix Matrix performance regressions with measured evidence.
---

# Matrix performance

Load `matrix.skills.load("perf")` once. Use its immutable defaults (24h, all
surfaces, Lab checks enabled) unless the owner supplies other constraints.

Discover `matrix.control.describe("diagnostics.perf")` and start with the catalog.
Trace/Perf in Web uses the same read service. Keep scalar fields in `query`.

```js
await matrix.control.read("diagnostics.perf", {query:{kind:"catalog"}}, {describe:false})
```

| Read | Parameters and evidence |
| --- | --- |
| find | Pick `signal_class` from anomaly, incident, slo or resource_budget. Retain the exact reference and source coverage. |
| trace | Pass exact W3C `trace_id` and window, or a returned span `ref`. Include verified `session_id` where relevant. Check scope and parent links before assigning causality. |
| around | Pass `ref` or `anchor_ms` with a bounded interval. Identify measured relationships and temporal coincidences. |
| series | Pick `metric_ids` from the catalog, step and exact cohort. Read explicit gaps and sample counts. |
| top | Rank a catalogued population. SQLite fingerprint example uses `population:"sqlite"`, `metric_ids:"sqlite.lock.hold.duration"`, `group_by:"pool,fingerprint"`, `stat:"sum"`. |
| compare | Use equal-duration absolute windows, or an exact `build` and `baseline_build` in one range. Match units, revision, cohort and population. |

Use `{kind,cursor}` under the same caller to continue the pinned read. Narrow a
truncated result, retry busy reads after 2s and stop on unavailable evidence.
Check target availability, scan, population and clock separately. Preserve
source duration and uncertainty for unaligned clocks. Offline, absent,
disabled and incomplete data withhold a pass. The catalog describes current
capabilities. Scope private details to the verified owner or operator.

Use `diagnostics.observability_overview`, `diagnostics.ui_anomalies` and
`diagnostics.incidents` for existing reports and older Controllers. Inspect
resolved bounds and source coverage. Require complete frontend evidence,
valid coverage, at least 20 samples and 80% delivery for p95. Preserve
overflow and incompatible cohorts as unavailable comparisons. Read
`specs/ui/web/performance-budgets.md` for exact verdict rules.

## Triage

- Reconnects. Start with the typed close cause and delivery outcome. Follow the
  verified connection or trace and inspect Controller and Machine liveness.
- UI jank. Find the affected build and responsiveness cohort. Reproduce the
  same interaction with the repository's frontend-performance skill.
- Memory growth. Compare the same build, platform, process owner and repeated
  workload. Attribute footprint with admitted Provider evidence and a
  disposable profile.
- SQLite contention. Check complete per-pool markers, lock hold and wait,
  pool use, pump phases and fingerprint rankings in the same interval.
  See `docs/design/sqlite-lock-observability.md`.
- Tunnel stall. Follow dispatch and backpressure at the actual execution
  placement. Check heartbeat coverage and clocks before assigning hop delay.

Use Vela for generic offline reads and the Victoria tools
for exported series. Keep raw local storage for confirmed reader bugs inside
host authority. Cite exact queries or references, bounds, build, coverage
and the evidence that supports each cause.

## Reproduce and verify

Use isolated data and disposable profiles. Record a fail-before/pass-after
CI count or Lab regression lock. Run quiet, unprofiled
`just desktop-perf-profile` in the pinned shell when applicable (loadavg < 4).
Keep physical iOS/macOS WebKit evidence separate. Run
`nix develop -c just check-compact` on the exact integrated commit. Follow
AGENTS.md for release authority and component boundaries. Report results,
coverage gaps and verified receipts.
