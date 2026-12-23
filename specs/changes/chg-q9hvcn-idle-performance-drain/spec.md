# Bounded idle delivery for frontend performance evidence

## Symptom & Reproduction

Workshop Clio, exact observed-time range 2026-12-11 04:35–05:36 UTC:
desktop macOS WebKit / `cowboy-v1796966009` main_thread_stall had 317
begun, 4 delivered ends, 283 buffer drops, 30 pending (ratio 0.0126).
iOS WebKit / `cowboy-v1796955896` ui.response had 32 begun, 1 delivered,
31 pending (ratio 0.03125). These are delivery failures, not valid latency
distributions. The Controller reported zero refused, dropped or errored
frontend-performance writes. The full unobserved page tail is unknown.
Keep separate engine/build/platform cohorts.

Reproduce with a fake clock and no requestIdleCallback: offer recurring
completed samples at approximately the observed 5.3/minute rate. The
old five-minute check drains at most four per successful check; after
busy/late/hidden checks even fewer. Fill a 32-sample operation buffer,
then vary idle deadlines, interaction and connection availability. Verify
coverage and actual serialized end counts, not a claimed delivery ratio
derived only from local queue removal.

## Root Cause

`web/src/services/performanceMonitor.ts` keeps 32 completed samples per
operation, dropping further completions with an honest counter. Both
`web/src/mainThreadStalls.ts` and `web/src/performanceCapture.ts` replenish
four drain turns every five minutes. `web/src/performanceIdle.ts` limits
the fallback to one sample per quiet timer. Thus even the ideal fallback
service rate is 0.8/min (48/hour), less than the observed 5.3/min.
A short deadline or change to busy before collection also abandons the
remaining opportunities until the next check. Retaining the oldest raw
samples biases what reaches the server when the queue is saturated.
Increasing the buffer alone only postpones the loss; sending every
observation on the hot path creates new work exactly when the UI is slow.

## Fix & Regression Guard

One shared implementation of the idle drain policy, instantiated separately
for the existing stall and interaction collectors: check every 30 seconds
while admitted; no work on an empty
unchanged collector. Keep the 32/32 caps, existing OTLP endpoint, immutable
retry identity, 15-minute local transport age and 24 KiB body limit.
Process one operation at a time, with fair round-robin movement across
operations that have completed samples or changed counters; drain at most
eight samples per native idle slice and four per fallback slice. At most
four turns per check, even if they produce no sample. Serialize a single
bounded coalesced operation batch per slice, using its stable sequence and
previous/current cumulative snapshot. Four fallback samples × four turns
× two checks/minute provides a ceiling of 32 samples/minute without
creating a timer/request per sample. These are **per-collector** quotas:
at most two collectors per page, hence at most eight idle callbacks per
30-second check period, 64 fallback/128 native completed samples per minute,
and two independent queued/ongoing flushes per page. Keep these bounds in
the deterministic tests and exercise both collectors in the same WebKit
A/B arm. All capture operations keep their
existing labels and thresholds. A late timer or short native budget gets
another opportunity within the bound, and the next periodic check retries
after busy/hidden/offline intervals. Recheck gates immediately before
serialization and before uploads, including WebKit recent activity. Use
the same pending transport envelope before draining more data; do not
spin/replenish the budget to retry a blocked network. No page-hide flush,
no persistence or new capture on sign-out, no change to principal binding. Transport maximum age is an independent
15-minute constant, not a multiple of the shortened check interval.
The existing transport owns retries (do not edit `otelTransport.ts` or
`uiTelemetry.ts`, the separate chg-jjpyt5 work). Keep actual end delivery,
loss, sequence gaps, pending and unknown tails honest.

Deterministic failing-before/passing-after tests exercise both capture
owners with fake checks/idle/network and decode emitted end/coverage
snapshots. No native idle API: 317 completed stalls distributed across
60 fake minutes with quiet, on-time fallback turns and successful HTTP
receipts, then one final quiet check, must deliver all 317 ends (100% for
this controlled population), with droppedActive=droppedBuffer=0, final
pending=0, contiguous per-operation sequences and zero missing samples
under the Controller's delivery formula. Old collectors must fail these
same assertions. Exercise a concurrent dirty interaction collector and
mixed-operation fairness (all dirty operations get a turn within two
successful check windows absent transport backpressure), worst-case body
sizes (<=24 KiB), late/short or busy idle attempts, hidden/offline/wake and
cancellation. A queued request must not drain newer samples before retry,
keeps identical bytes/identity, and retains the 15-minute expiry
independent of the new check period (subject to the existing five-attempt
limit). Check the per-collector and page-wide turn quotas and count
serialization/requests; no hot-path timers, larger buffers or disabled
collector work. For a deliberately saturated busy/hidden/offline case,
check exact reported drops against begun minus delivered/pending; no
forced work or claim of full coverage.

Release is Web-only (no new wire or Controller admission). Same-build
quiet host acceptance on both the existing Chromium full product A/B and
WebKitGTK isolated A/B is mandatory even with the existing scope.
Do not ship an invalid/noisy or out-of-bounds attempt; no scope widening
and no changes to session workers or other active work. After activation
compare delivery ratios, dropped buffer, pending and retention/health at
the new build on both WebKit surfaces. Target >=80% observed end delivery
for eligible >=20-observation cohorts with complete local evidence; if
insufficient, wait for ordinary use, and if lower, retain the failure as
open and attribute the remaining loss. Physical device acceptance and
unobserved page tails remain separate.

## Delta

### MODIFIED req-qqtn73 @ sha256:249387ee300b: Zero hot-path cost and bounded local aggregate evidence

Capture uses unchanged in-memory bounds (MAX_ACTIVE=32,
MAX_PENDING_PER_OPERATION=32), no DOM/storage reads, timers, serialization
or network work on the measurement path. An admitted collector offers an
idle drain check every 30 seconds, only consuming callbacks for pending
samples, changed coverage or queued transport work. At most four idle
callbacks per check, one outstanding callback and one collection/flush at a
time **per collector** (two collectors maximum per page: at most eight
callbacks per thirty-second check period and two independent flushes).
Each idle slice processes one fairly selected dirty operation, at
most eight completed samples with a native deadline of at least 8 ms, or
four with a quiet, on-time one-second timer on WebKit without native idle
scheduling. No forced idle deadline. A missed/short deadline may try
another bounded turn; the next periodic check replenishes missed work.
Yield to scroll, composition, hidden/offline state and WebKit's recent
interaction/stream gate. Cancel scheduled work when hidden/stopped; on
visibility/reconnect a still-eligible turn can resume without a new quota.
No page-exit transmission. An immutable queued request is retried before
draining another slice; observe sequence gaps and loss rather than
pretending transport acceptance, eviction or a killed page proves delivery.
Keep the existing OTLP wire, admission, count, byte, independent
15-minute queue age, five-attempt retry and store bounds. Same-build paired A/B for changed capture/scheduling or before
enabling or widening `telemetry.frontend_performance_pilot/scope`: zero
added long tasks and latency within the agreed paired-median bounds, live
toggle for rollback. Require separate quiet Chromium and WebKitGTK runs;
do not infer field admission or physical-device acceptance from the
isolated WebKit microbenchmark alone.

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
`web/src/performanceCapture.ts`, `web/src/mainThreadStalls.ts`,
`web/src/performanceIdle.ts`, `docs/client-opentelemetry.md`.

- Verified-by: `check:desktop-performance-ab`
- Verified-by: `check:logs-conformance`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::each frontend operation is documented, admitted, reported and exercised by a browser fixture`
- Verified-by: `test:tools/frontend-performance-contract_test.ts::the optional stall capability is live and principal-bound, and observed durations keep their phase`
- Verified-by: `manual:Inspect aggregate retention and A/B receipts for the exact admitted host/build before changing capture scheduling or expanding field scope.`
- Verified-by: manual:planned deterministic collector regressions for sustained WebKit backlog, insufficient idle budget, busy/hidden/offline, operation fairness, bounded wire payload and retry-before-drain; replace with test anchors before close.


## Verification

- Verified-by: `check:check-compact`
- Verified-by: `check:desktop-performance-ab`
- Verified-by: manual:Same-build WebKitGTK A/B via tools/webkit-stall-ab.ts and complete quiet-window trace; both runs must remain within the accepted bounds.
- Verified-by: manual:After Web activation, compare exact build/engine/surface delivery cohorts and report the unobserved tails honestly.
