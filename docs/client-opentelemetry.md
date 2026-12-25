# Client OpenTelemetry

Client integration on top of the local-first telemetry Plugin pipeline.
This is not a publication, activation, or physical-device acceptance receipt.

## Frontend performance monitor

Product interaction measurements use the shared `PerformanceMonitor` Services
port. Define the operation's start, terminal outcomes and milestones before
instrumenting it. Use the same semantics on Desktop and Mobile.

| Operation | Boundary and milestones | Browser fixture |
| --- | --- | --- |
| `main_thread_stall` | Observed Blink long task or WebKit visible heartbeat/frame gap; duration in `boot` (first 10s since navigation) or `active`, and `end`. WebKit adds closed `context` and >=500 ms `observed` histogram rows. Uses the local-only pilot only with the live `main_thread_stall_v1` capability. | `desktop-viewport` |
| `ui.response` | Trusted key/pointer/touch timestamp to a presented UI response; paint opportunity after the committed result (two rAF callbacks), optional ready when the primitive confirms target focus. Closed kind (overlay/view/action) and trigger (key/pointer/touch). | `desktop-performance-ab` |
| `session.switch` | Accepted selection through transcript shell and first usable history commit. Records `shell`, `first_screen` when rows commit, `history` and `end`. `paint` is the second animation frame after the completing commit, recorded after `end` and only with `performance_aggregation_v1`. | `desktop-viewport`, `mobile-session-switch` |
| `transcript.scrollback` | Accepted older-page load through existing DOM-progress wait. Records fetch/decode/apply as `page`, DOM progress after application as `mount_wait`, and total as `end`. | `desktop-viewport`, `mobile-session-switch` |
| `prompt.input` | A sampled trusted edit until the next animation-frame callback. Marks `typing_frame` or `ime_frame` and retains total `end`. | `desktop-performance-ab` |
| `prompt.long_input` | Browser Event Timing keydown events of at least 50 ms inside the Prompt. Records `event_timing` and `end`, plus `input_delay` (processingStart minus startTime) when available with the new capability. With `performance_aggregation_v1`: `handlers`, `presentation`, `input_delay_blocked` or `input_delay_unblocked` (observed stalls of at least 50 ms cover at least half of the delay, or not), and `keydown`, whose count is all trusted Prompt keydowns. iPhone software keyboards dispatch almost no keydown, so their typing is not covered. | `desktop-performance-ab` |
| `transcript.stream` | Four-second windows opened by active live text chunks. Records Blink `peak_long_animation_frame` and `peak_attributed_script`, or `peak_webkit_frame_gap` on admitted WebKit, and window duration `end`. | `desktop-performance-ab` |

Session switches distinguish history already in memory at selection, the
first IndexedDB replica restore and a network snapshot. Unresolved operations
keep the `unknown` source. Nothing in a sample identifies a session or prompt.
React commit markers describe application work. Composited frames and native
gestures require separate lab measurements.

Prompt sampling uses one in twenty trusted edits with a minimum one-second
interval. Event Timing thresholded events have their own operation, so slow
examples cannot skew the uniformly sampled distribution. A render opportunity
is a browser timing observation. Use device instrumentation for physical key-to-display latency.
Transcript stream observations belong to the active session's live output;
they contain no text, script names, source URLs or stack traces. Browser
engines have distinct peak measurements, and their results are not merged.

### Admission and rollback

The Service starts with the switch off and the scope `off`.
`telemetry.frontend_performance_pilot = true` and
`telemetry.frontend_performance_scope = "desktop-blink"` enable Desktop
Chromium. The owner decision of 2026-12-10 expands the closed scope to
`desktop-webkit` (including macOS WKWebView), `mobile-webkit` (phone and
tablet, native or PWA), and `all` (the union of those three populations).
Other engines remain off. The live authenticated status grants the scope;
the Controller independently checks every histogram point against it and
rejects payloads without the delivery schema. The browser stops capture on
a 403. Older cached bundles stay inert for the new scopes. Admission of
WebKit is conditional on overhead acceptance, not a claim of device smoothness.

The UI response collector additionally requires the live `ui_response_v1` capability.
The authenticated status advertises
`frontend_performance_capabilities: ["main_thread_stall_v1"]`. A new Web
bundle requires both that capability and verified live population
pilot admission before recording stalls locally. When the capability is
absent (including a Controller rollback), the existing legacy long-task
counter/duration export stays enabled. A refusal of the stall request
restores legacy reporting without disabling the other pilot operations.
The phase is the observed task's start time, not the observer callback time.
Boot stalls before live admission are not retroactively assigned to a
principal. The stall collector uses the same memory, idle and delta
contracts with an independent transport; it never adds another long-task
observer or sends local evidence in the ordinary telemetry beacon.

WebKit replaces the legacy 100 ms timer with one visible-only heartbeat;
a frame callback is armed only for a bounded 750 ms tail of recent tracked
input, scrolling, swipe, switch or stream activity. Overlapping observations
count once; scheduling delay and frame gap are observations, not proof of
CPU work. The `context` series uses closed interaction, mounted transcript
count bucket, WebSocket message and Transcript React commit count buckets,
recent stream activity, visible state and detector (including `ui_response` during a pending response). Counts are approximate
checkpoint-window counts, not causal analysis. The `observed` series is the
same context for samples >=500 ms, not an additional stall in delivery
coverage. No frame loop runs when idle. The sampled composer keydown-to-frame
fallback (input-to-frame for IME/software keyboard without keydown) is not
Event Timing and is separate by engine.

Disable the master switch in the Service configuration to stop new
admission without a restart. If reverting to a release that predates a key,
remove that key with the current Controller's configuration writer, then
run the exact predecessor's `matrix config check --scope service` before
component activation. Keep the master switch off when rolling back to a
Controller that predates scoped admission. Before reverting to a Controller that only knows Desktop Blink, restore scope `desktop-blink` or `off` and validate with its config checker. See [binary rollback](configuration.md#rolling-back-a-binary).

Shared overlay focus-layer registration, the MUI Dialog/Popover/Drawer transition
defaults, DetentSheet opening, shared tab and workspace changes, spatial drawer
settling and the desktop dispatch boundary claim the latest trusted input.
Only one input candidate and response are live; unclaimed input allocates no
monitor handle, timer or frame. A newer input supersedes; a hidden page cancels;
a claimed but unpresented response times out after five seconds. No target,
shortcut ID or component name is retained. A generic action measures the
handled-dispatch paint opportunity, not confirmation of an asynchronous
side effect. Custom overlays that do not register a layer or use these
transitions are not automatically measured. `ready` is reserved for explicit
target-focus confirmation, not inferred from arbitrary focus events.

The Tool Details and Prompt confirmation desktop modals already register
through the shared ModalLayer. The composer image toolbar retains its non-modal
Popper and reports its Paper commit via the same port. The scheduled Passkey
reauthentication lock is intentionally not a UI response: it is not triggered
by trusted input, so attributing it to a recent unrelated event would be wrong.

### Capture, retention and authorized aggregates

With `performance_aggregation_v1`, completed samples with the same labels
share one in-memory histogram: at most 16 end and 96 total label sets per
operation, beyond which a sample is dropped whole and counted. Collectors
check every two minutes, or after 30 seconds when busy or retrying, and each
turn delivers all completed ends in one request of at most 24 label sets (16
on a WebKit quiet turn). Without the capability the queue below applies; the
idle, yielding, retry and request-size rules hold for both forms.

The stall and interaction collectors each use a memory-only buffer
(32 active operations, 32 completed samples per operation). While admitted,
each checks every 30 seconds and arms idle work only for buffered samples,
changed coverage or a queued request. Each check allows at most four idle
turns per collector, one callback and one collection/flush outstanding at a
time. An idle slice coalesces a single fairly selected operation, with up to
eight samples when a native idle deadline has at least 8 ms remaining
(seven for the session-switch operation's maximum histogram fanout).
Without native idle callbacks, WebKit uses an on-time one-second quiet timer
and up to four samples per turn; this is not a browser-provided idle deadline.
Both collectors yield to scrolling, IME, hidden/offline state and WebKit's
recent activity gate. A short or late turn can use another bounded opportunity;
visibility/reconnect can resume unused turns but cannot grant more. Across
both collectors the page maximum is eight idle turns per check period, 64
fallback or 128 native completed samples per minute and two queued/ongoing
flushes. There is no page-exit send. Retry the same immutable bytes and
transport identity before draining more data; the 15-minute transport age,
five-attempt limit and 24 KiB request cap are independent of the check period.
No DOM or storage reads, timer scheduling, serialization or network work are
added to the measurement path.

The Controller admits a single operation per OTLP request. Closed labels
include surface, platform, engine, milestone, outcome and session-switch
source. The Web build stamp in the loaded HTML carries the same generation
as the shipped worker. Missing or invalid build labels become `unknown`.
Page and sequence metadata are private implementation details used only
to merge retries and detect gaps. The Controller stores performance
histograms in its dedicated `frontend-performance` SQLite log directory
and keeps them out of Plugin/OTLP export. A request mixing the two families
is rejected. The separate store defaults to 30 days, 1 MiB segments and
16 MiB, so its rotation cannot evict core incident evidence. Use
`matrix logs --directory /var/lib/cowboy/frontend-performance configure`
to set the retention and byte budget, with 128 MiB as the host ceiling
for this pilot.

The only performance data approved for manual AI analysis are the
closed-label aggregate report and observation receipts documented here.
They contain time windows, build and other closed dimensions, bucket and
sample counts, percentile bounds, coverage, limits, and aggregate store
and Controller health. Keep raw log results, page identities, sequences,
principal hashes and OTLP payloads on Workshop. Loopback
`/metrics` carries only three allow-listed unlabeled health counters for
the pilot (accepted, refused, error).

### Operator diagnostics

`GET /api/observability/overview` and
`GET /api/observability/ui-anomalies` (both no-store, authenticated
ProductOperator or AdminOperator) read bounded projections instead of
exporter series. The corresponding Matrix MCP read operations are
`diagnostics.observability_overview` and `diagnostics.ui_anomalies`,
with parameters under `{ query: { window: "24h" } }`. Windows are
`1h`, `24h` (default), and `7d`, rolling on the observed-time clock.
The overview accepts `surface`, `engine`, `include_trends`, and
rate-limited `refresh`. Cache keys include the principal scope and window;
surface/engine filters are applied to the same unfiltered snapshot. Closed
hours cache compact per-sequence sub-histograms. Partial leading and
active UTC hours are read live, and rolling trend buckets merge without
counting entire days outside the window. Retries across hours are counted
once. The response omits trend arrays unless requested and reports omitted
rows, truncation, retention and query issues.

The `cowboy.observability.overview/v1` projection has these bounded fields:

- `slo_rows` (max 24): closed labels, `sample_count`, `delivery_ratio`,
  observed delivery counters, `coverage_status`, `budget_status`,
  `p50_upper_ms`, `p95_upper_ms`, `p99_upper_ms`, optional
  `budget_target_ms` / `budget_breach_ms`, and optional `trend` tuples
  `[bucket_start_ms, sample_count, p95_upper_ms]` (max 12). Trend
  percentiles use the window population's coverage, not a separate
  per-bucket coverage claim.
  `certain_breach: true` marks a breach that the delivered samples prove
  although `coverage_status` is `incomplete`.
- `build_comparison`: `from_ms` and the number of cohorts per result
  (`regression`, `no_change_detected`, `insufficient_evidence`), and
  `build_regressions` (max 6, newest build first) with
  `omitted_build_regressions`. A regression has the closed labels,
  `sample_count`, `previous_builds`, `previous_sample_count`,
  `delivery_ratio`, `coverage_status` and `slower`: for each bound that got
  worse `over_ms`, `samples`, `previous_samples` and `p_value`. The surface,
  engine, operation, milestone and build filters apply; `budget_status` does
  not.
- `anomaly_rollups` (max 20), `ui_anomalies` (coverage/retention),
  `runtime_incidents` (max 10), `pilot: { enabled, scope }`, and
  `storage: { frontend_performance, ui_logs, controller_logs, runtime }`.
- `window`, `from_ms`, `to_ms`, `local_query_complete`,
  `coverage_status`, `issues`, `truncated`, and omission counts.
  Without trends the complete JSON projection is capped at 10 KiB.
  The separate `cowboy.observability.ui-anomalies/v1` projection
  returns `items`, `oldest_record_ms`, `retention_limited`,
  `issues`, `truncated` and `omitted_items`
  in at most 12 KiB.

Performance and store health are service-wide closed-label aggregates,
not per-user records. UI anomaly records and rollups require an exact
server-written owner in product-auth mode (including product Owners);
admin-cookie operators can read across owners. Incident summaries in the
overview are limited to owned sessions for product principals. The UI
reader accepts the six diagnostic domains and warning/error/critical,
with optional code, trace ID and limit (default 30, max 50). It never
returns arbitrary fields, page hashes or owner hashes. Records that Vela
could not read and exhausted read budgets are explicit in coverage. Vela
maintains the UI log store, so the overview has its size, policy and
segments but no eviction or maintenance counts.

`contracts/frontend-performance-budgets.json` is the shared production/Lab
threshold contract. Production `duration_slos` match operation, milestone
and source; pass bounds are inclusive, warning is above the pass bound,
and escalation is strictly above the finite breach bound. A null
warning/breach ceiling means the spec does not establish numerical
escalation there. Lab initial hard-fail values remain subject to the
documented clean-host calibration. Duration verdicts apply only to completed
operations of a cohort with budgets: Desktop Blink (`duration_slos`) and
Desktop, Mobile and Tablet WebKit (`webkit_cohorts`), each judged alone, with
>=20 samples, a complete local query, and >=80% observed delivery.
A percentile above all finite bounds is not a pass.
Stall SLOs apply to `active` only; recurring observed >500ms stalls also
escalate, but a visible-session-hours denominator is still unavailable.
Below the coverage bar a row stays `incomplete` unless its breach is already
certain: two recurring stalls, or a p95 over the limit even when every
undelivered sample of the population counts as fast. The second needs a
finished read, though it accepts a window that starts before the retained
evidence and then speaks for the retained part only.
Prompt long-input counts and viewport restore remain separate advisory
signals, not invented duration SLOs.

### WebKit thresholds

The pass bounds are the product targets: the Blink ones for session switches
and scrollback, and 50 ms for a stall and a UI response. Reality is slower, so
ordinary WebKit rows read `warn`; the breach bound separates a bad build from
that known debt. The breach bounds come from the closed daily reports of
14–23 December 2026, before the 24 December regression, and are the p95
bucket of the pooled samples of each cohort:

- Desktop: 27,778 active stalls (300 ms), 3,347 memory switches (shell 250 ms,
  first screen 150 ms), 133 replica switches (150 and 500 ms), 286 scrollbacks
  (end 500 ms, mount wait 400 ms), 902 overlay paints (500 ms). The 3,353 view
  paints had a p95 of 750 ms. A paint is a breach above 500 ms whatever is
  usual, so that limit is 500 ms, and 10 of 26 ordinary build-days exceed it.
- Mobile: 6,590 active stalls (200 ms), 1,207 memory switches (200 and 150 ms),
  183 replica switches (75 and 200 ms), 274 overlay paints (400 ms) and 3,085
  view paints (300 ms). Only 76 scrollbacks were available (500 and 200 ms);
  treat those two as provisional.
- Tablet had at most three build-days with 20 samples in a cohort, too few for
  limits of its own. It starts with the Mobile numbers and is judged alone.

Of the ordinary build-days with 20 samples, 8 of 30 Desktop and 1 of 26 Mobile
ones were over their stall limit. Five Desktop build-days had recurring stalls
over 500 ms and are breaches; no Mobile or Tablet one had. Derive the bounds
again from the archive when a cohort has improved, and only downwards.

### Build comparison

The comparison catches a build that got slower without reaching a limit, and
one whose cohort has too few samples for a p95. The rule and its numbers are
in [the budget spec](../specs/ui/web/performance-budgets.md) and in
`production.build_comparison`. The fixture
`contracts/frontend-performance-report.fixture.json` has the daily bucket
counts of 14–24 December for four cohorts, without any page or account data,
and the expected result of every day from 20 December on.

The rule separates a slow build from its neighbours, not a slow build from a
slow computer. A share describes samples, and one page on a busy Mac can
produce many. Look at the other surfaces and at the next builds before
blaming the code. For example, the Mac app was slow with build
`cowboy-v1797948139` on 23 December (session switches over 200 ms: 156 of 481,
22 of 1,708 before), while the same build was ordinary on iPhone. The
comparison flags it, and should.

The overview compares only what the local store still has. A store that
rotates within a day by its byte budget leaves too few earlier samples, and
the result is `insufficient_evidence`. The daily report uses the archive.

### Local report

`cowboy-frontend-performance-report --directory /var/lib/cowboy/frontend-performance --all`
emits one closed UTC day. The report is also available from the source
checkout using `bun tools/frontend-performance-report.ts`. Use
`--operation transcript.scrollback` or a closed Unix-millisecond range
with `--from-ms` and `--to-ms` to narrow the query. An operation reads
at most 8,192 records or spends 20 seconds on queries. It exposes exhausted
budgets, incompatible input and omitted groups. Output includes up to
eight recent build groups.

A report sums available delta buckets, ignoring repeats of the same
scoped page sequence and phase. It uses cumulative begun, ended, dropped
and pending counts for the observed intervals and identifies sequence
gaps. A page can be killed before its final batch, so the unobserved tail
remains unknown even when observed coverage is 100%. A percentile is the
upper bound of its containing bucket. Percentiles require a complete local
query, at least 20 samples per group and at least 80% observed delivery.
Compare like-for-like stable operation, milestone, build, engine, platform,
surface, outcome and source cohorts. Keep changes in workload, measurement
semantics and sample coverage separate in the analysis.

With `--history <directory>` a report also compares the builds of its window
with the closed daily reports of the six days before it. The default is
`STATE_DIRECTORY`, which systemd sets for a unit with a `StateDirectory`; the
Workshop daily unit keeps its archive there, so it needs no new argument. For
every operation one `*.build_comparison_summary` row has the number of cohorts
per result, `history_days` and `history_issues`, and at most 64
`*.build_comparison` rows follow, regressions first with level `warn`. Each has
`status`, `evidence`, `client_coverage`, the sample counts, and per bound in
`over_ms` the slow samples of the build (`samples_over`) and of the earlier
builds (`previous_samples_over`) with `p_values`. A missing, incomplete or
unreadable day makes the evidence `incomplete`. To find regressions:

```sh
jq -c 'select(.fields.status == "regression")' /var/lib/cowboy-frontend-performance/YYYY-MM-DD.jsonl
```

The Workshop daily timer writes closed days to
`/var/lib/cowboy-frontend-performance/YYYY-MM-DD.jsonl`. The archive limits
are 90 days and 32 MiB. Every line is one JSON object. Use the instrument's
`local_query_complete`, `issues` and `client_coverage` fields.
The observation timer stores fixed-offset checkpoint receipts alongside the
daily reports. AI triage is launched manually.

### Same-build desktop acceptance

Run the 250-session trusted-input fixture through Workshop Chrome in the
anonymous disposable context:

```sh
nix develop -c bun tools/desktop-performance-ab.ts http://127.0.0.1:9222 /var/tmp/frontend-performance-ab.json
```

The fixture enables or disables the real collector through simulated live
status and exercises real idle flushes against an intercepted same-origin
endpoint. The Rust intake and evidence tests independently verify real
Controller validation and storage without a production account. Let
compiles and other browser tests finish before timing. Use sixteen off/off
pairs to measure the noise of the paired median estimator and twenty-four
alternating off/on pairs. Each arm switches eight times. Use no CPU
profiler. Each enabled run needs a real idle upload, and at least half of
the enabled runs must upload during the switch measurement. Each arm also
types in the Prompt while a visible session streams for 4.4 seconds.
Compare the median of paired trial differences and its 95% bootstrap interval.
Take the larger absolute off/off interval bound as the noise estimate.
Keep the same fixed limits in both comparisons.

| Measurement | Maximum off/off noise and upper bound on added latency |
| --- | --- |
| Session switch median | 12 ms |
| Frame gap p95 | 17 ms |
| Long tasks per trial | 1 task |
| Trusted Prompt input dispatch delay median | 4 ms |
| Streaming frame gap p95 | 17 ms |
| Long tasks per streaming trial | 1 task |

The receipt retains trial data, the observed noise and uncertainty. Keep
the flag off if the baseline is too noisy or the added cost crosses a
limit. The input metric measures dispatch delay, and frame timing in
Workshop Chrome is browser lab evidence.

The Desktop pilot at `11fbd3845` passed in Chrome 151 with 22 of 24
enabled arms uploading within the switch measurement. The upper bounds of
the paired 95% intervals were 3.25 ms for switch median, 3.14 ms for
frame gap p95, 0 additional long tasks, and 0.075 ms for input delay.

### Isolated Linux WebKit measurement

With a disposable Xvfb display and a loopback WebKitWebDriver/MiniBrowser
(webkitgtk), run:

```sh
nix develop -c bun tools/webkit-stall-ab.ts http://127.0.0.1:4444 /var/tmp/webkit-stall-ab.json
```

The same fixture toggles the real probe and idle transport, sends a trusted
WebDriver key to a presented overlay, and introduces one known 80 ms task
per arm. Five alternating pairs report frame-gap and timer p95, gaps of
at least 50 ms, and both successful local transport observations. The
receipt marks loadavg >= 4 or CPU some avg10 > 5 invalid. These frame gaps
are not Long Tasks API entries, and this microbenchmark is not the product
or physical Apple-device acceptance suite.

### 2026-12-10 WebKit and UI response rollout receipt

**Lab overhead accepted; shipped; field verification pending.** The accepted
same-build A/B revision was `74356dfb49706898fec89136886cfa982f34bc1f`.
On Workshop, after six quiet minutes, both runs stayed inside load1 < 4 and
CPU some avg10 <= 5 throughout (16:50–17:02 UTC; two earlier noisy attempts
were discarded). Chrome 151 passed all bounds: 24/24 overlapping switch
uploads, +0.625 ms paired switch median (95% upper bound +2.7 ms against
12 ms), zero added long tasks, zero median input-delay and p95 frame-gap
delta. WebKitGTK 2.54.2 passed the isolated microbenchmark with zero paired
median delta for timer p95, frame p95 and gaps >= 50 ms, and successful
enabled-arm stall and trusted-input response uploads. Workshop receipts and
noise trace: `/tmp/webkit-reserved-window-20261210T115819Z/attempt-3/`
and the parent `trace.jsonl`.

The rebased release `07063ffabc28cf15562f1fb81e5aa162dccc3cc9` passed the
full gate and was published to main. Workshop committed Controller activation
`1796923166241655752-07063ffabc28` before Web activation
`1796923212447061887-07063ffabc28`; health, version and Machine presence
passed. The validated live pilot remains enabled with scope `all`.

At 17:52 UTC, the overview reported zero accepted, refused, dropped or
errored records and zero WebKit SLO rows. The owner decision is to defer
field acceptance to ordinary device use, without forcing a reload or
continuing to poll. Desktop and mobile WebKit collection and `ui.response`
coverage remain unverified. On later use, confirm accepted > 0 and nonempty
`main_thread_stall` and `ui.response` cohorts by engine and surface in
`diagnostics.observability_overview`; apply the existing coverage verdicts
before interpreting percentiles. Physical Apple-device smoothness acceptance
also remains separate and pending.

### Physical iPhone acceptance

Mobile field collection and physical smoothness acceptance are distinct. The latter remains gated pending real device evidence. Use an isolated
Controller and one Web build for both arms of the PWA and native shell
tests. Record iPhone model, iOS version, Web build stamp, shell version,
`typeof requestIdleCallback`, `PerformanceObserver.supportedEntryTypes`
and the availability/result of `navigator.storage.estimate()` through Mac
Web Inspector. The native shell bundles the connection loader and loads
the product SPA from the Controller. A web-only release changes neither
native code nor the App Store build.

Repeat the same XCUITest sequence for both arms after warm-up: switch into
a long session, scroll and page back, open and close the drawer, swipe
Agent to Review and back, then type and commit an IME composition in the
Prompt. Record Instruments hitches and compositor timings alongside
keyboard, focus and scroll continuity. If idle scheduling is unavailable,
validate the bounded quiet-timer fallback in this same sequence. Field
admission may expand under the owner decision and an accepted overhead
receipt; it does not certify physical-device acceptance. A Chromium mobile fixture gives coverage of shared
logic while leaving native WKWebView acceptance pending.

## Design

- Use pinned OpenTelemetry JavaScript APIs/SDKs and official OTLP serializers.
  No automatic DOM/console/interaction capture, Zone patching, external browser
  endpoints, or ambient exporter configuration. Business wrappers stay local
  to Matrix. Request bodies, prompt text and credentials are never span data.
- Browser OTLP/HTTP requests go to authenticated same-origin Controller routes.
  The Controller treats all resource/context/attribute fields as untrusted;
  it validates and redacts them before local recording or Plugin export.
- Files remain the default, bounded rotating diagnostic destination under
  `/tmp`. Durable incidents/accounting/conversations retain their existing
  ownership. A Collector service is not required.
- Browser counters and histograms use delta temporality. Controller admission
  deduplicates stable request identities before bounded, low-cardinality
  aggregation into single-writer cumulative streams. Client/session/trace
  identities must not become remote metric labels.
- Explicit traces cover connection/reconnection and command dispatch/response.
  Standard W3C context crosses owned boundaries only. Sampling never suppresses
  the independent durable incident path. A traced operation has bounded
  lifetime and attribute count; it is not a span per keystroke or token.
- Extend the signed telemetry payload to schema 2, Plugin SDK 1.8 and Machine
  protocol 9 for OTLP export. Victoria 1.1 declares protobuf logs/metrics/traces
  routes; private policy enables each lane independently. Schema-1 retained
  packages stay readable. OTLP partial success and permanent errors are not
  retried as whole successful batches.
- Browser queues, SDK aggregations, in-flight exports, retry bodies, flush
  deadlines and Controller aggregation state all need explicit limits.
  Sign-out clears account-associated diagnostic work. Only one layer owns
  network retries. OTLP does not promise exactly-once or page-exit delivery.

## Client baseline verification (d0ff0f56, 2026-09-08)

`nix develop -c just check-compact` passed after the final audit fixes: 716 Rust
library tests (8 environment-dependent tests ignored), 1186 frontend tests,
6 separately exercised isolated PostgreSQL tests, SDK and signed Plugin gates,
native-shell/site contracts, formatting, lint, dependency audits, typechecking,
feature slices and production Web/Rust/Zed-adapter builds.

Coverage includes official JS serializer -> real Controller decoder, redaction
and malformed inputs, full integer attribute precision, delta dedup and
multi-client aggregation, trace propagation and orphan cleanup, actual browser
deadline abort, permanent/partial-success export responses, local recording
without a backend, and signed installation/rollback/uninstall. Immutable Nix
release outputs are built only after committing the validated source; they
have separate source receipts and do not authorize activation. Actual
Safari/PWA/WebView performance and background restoration remain separate
acceptance until exercised.

## Implemented boundaries and limits

The client uses API 1.9.1, core/resources/metrics/trace SDK 2.11.0, and logs SDK /
official OTLP serializers 0.222.0. All pins are exact. Instance-owned
`TracerProvider` avoids the environment-reading compatibility wrapper and does
not register a global context manager. There is no Zone dependency. Traces
sample 10% of roots; counters, histograms, errors and durable incidents are
not trace-sampled.

Connections span attempt -> ready/failure. Commands span send -> matching
acknowledgement, with stable context across retries. First-output spans start
at the live user echo (dispatch), excluding time waiting in the queue, and end
at the first agent message chunk. Foreign echoes, disconnects, sign-out and
five-minute expiry cancel attribution. No snapshot/history replay produces a
measurement. Up to 32 operations are retained. A W3C `traceparent` on submit
creates a Controller child for synchronous WebSocket parsing/authorization/
dispatch. Authorized submits also propagate context through Controller queueing,
Machine routing and the worker's owned ACP execution boundary, as described
below. This does not instrument the agent/model internals.

## Owned runtime trace boundaries

The runtime extends a sampled client command with this parent chain. Every
duration uses the measuring process's monotonic clock; the wall clock supplies
only its start timestamp. No subtraction of clocks on different Machines is
used to infer latency. Asynchronous children may finish after their parent.

| Span suffix (under `cowboy.`) | Actual measured interval |
| --- | --- |
| `controller.dispatch` | WebSocket command parsing, authorization and synchronous admission |
| `controller.queue` | Authorized submit binding to dispatcher handoff |
| `controller.delivery` | Runtime enqueue through the worker command acknowledgement |
| `machine.dispatch` | Broker prompt receipt through worker-channel handoff, including drain/start wait |
| `worker.queue` | Worker admission through the ACP prompt lock and configuration fence |
| `worker.prompt` | Actual ACP prompt RPC through completion, including bounded upstream retries |
| `worker.first_output` | Actual ACP prompt RPC through the first live `agent_message_chunk` |

Configuration rejection and cancellation before the RPC end only the queue
span; they never invent execution or first-output measurements. A turn with no
agent message emits no first-output span. Cancellation/error/normal completion
use a closed outcome enum; error details, prompts, replies, tools and Provider
configuration are not attributes. Untagged live output follows the serialized
active ACP turn; explicitly foreign turn tags and pre-start/history output
cannot complete its first-output timer.

The Controller binds a new private correlation nonce to the authenticated owner,
exact session, client command ID and Machine after existing mutation fences.
Client-supplied session/user/Machine claims cannot replace this authority.
Runtime records are checked against it, then converted to official OTLP
protobuf with fixed component resources and a server-derived owner hash. Trace
IDs remain untrusted correlation hints, not visibility proofs. The private
nonce and command/session identifiers are not exported as attributes.

Context lives only in optional runtime-v1 command metadata. Completed records
return in the existing sequenced WorkerEvent envelope, **outside** its business
event. ACP requests, Provider environments, durable queue rows, transcripts and
worker snapshots do not gain trace metadata. The v1 wire contract already
permits additive optional fields: missing, malformed or unsupported diagnostics
are ignored without rejecting valid business commands. Plugin SDK versions,
telemetry payload schema and Machine control protocol are unchanged by this
runtime-only extension; there is no new SDK, Collector or outbound transport.

The Controller retains at most 512 correlations for at most 24 hours, with at
most 32 unique remote span IDs each. Under capacity pressure, the oldest
completed correlation with an acknowledged delivery yields to new work; active
entries are not evicted. Machine timers are capped at 512 and 24 hours. Each
worker has 32 queued timers, one active turn, four pending completion records
and at most 128 annotated outbox events (four records per frame). ACK releases
outbox capacity. Telemetry saturation drops diagnostics, not business events;
admitted records still use the existing independently bounded file/export
queues and their health counters.

Command/event replay keeps original context and does not emit duplicate spans.
Epoch/reset/high-water fences precede admission; the Controller separately
rejects wrong-Machine/session/nonce/trace records, duplicate span IDs and
implausible clocks. Restart or expiry discards correlation authority rather
than reconstructing it from conversation history. Delivery and dedup are
best-effort within these bounds, not a durable exactly-once guarantee.

Regression coverage uses real Controller pending commands, broker routing and
dedup, worker command handling, framed IPC and Controller projection, followed
by OTLP admission into the rotating file. It verifies all seven linked runtime
spans, command/event replay, no conversation content in telemetry and no trace
metadata in ACP or business events. The real ACP conformance peer additionally
checks configuration-before-prompt ordering, pre-RPC rejection/cancellation and
completion hooks. These fixtures do not constitute production or device
acceptance and do not invoke a real model.

## Runtime extension verification (2026-09-08)

`nix develop -c just check-compact` passed with 725 Rust library tests (8
environment-dependent tests ignored), 1186 frontend tests, 6 separately run
isolated PostgreSQL tests and the complete formatting/lint/dependency,
SDK/Plugin, native-shell/site, feature-slice and production-build gates.
The nine additional Rust tests cover the runtime boundaries above, including
bounded outbox recovery, forged/mismatched correlations and completion-aware
capacity reclamation. Existing ACP conformance tests now assert actual timing
hook placement as well. Clean-commit Nix release receipts are verified
separately; this is not authorization to publish or activate either component.

## Signal and export bounds

Two monotonic counters (`websocket.reconnects`, `long_tasks`) use `{event}`;
six histograms (`websocket.connect`, `websocket.reconnect`, `long_task`,
`navigation`, `command`, `first_output`, all suffixed `.duration`) use seconds
under `cowboy.client.`. Histograms have fixed explicit buckets from 5 ms to
120 s plus the overflow bucket. Each SDK instrument has a 32-series limit;
the Controller has 512 aggregate streams and rejects unsupported types,
temporality, non-finite/negative values or changed boundaries before mutation.
Queue reservation and dedup precede cumulative-state commitment. Controller
restart resets its single-writer cumulative epoch. Multiple Controllers must
not export the same aggregate resource without distinct writer identity or a
shared aggregation design.

OTLP requests use `application/x-protobuf`, a stable `batch_id` query parameter,
and existing same-origin product authentication. HTTP 200 acknowledges bounded
admission, not fsync or external delivery. SDK queues cap at 64 logs / 64 spans,
16 per export; one transport owns retries with a combined 200-item / 256-KiB
budget, 24-KiB requests, five attempts / five minutes, and an 8-second flush
deadline. Page-exit beacons spend at most 48 KiB per pass. All responses are
bounded to 64 KiB. The Controller accepts at most 200 items / 256 KiB per
request and accounts for protobuf-to-JSON expansion in its 8-MiB pending budget
(1 MiB per retained batch, 32 KiB per local record).

Browser session/Machine/user identity claims and arbitrary resource attributes
are removed at ingestion. Only finite platform/surface attributes survive on
the client resource. Logs/spans carry a Controller-derived owner hash; metrics
carry no owner, client, build, session or trace identity labels. Explicit
client trace IDs are correlation hints, never authentication or visibility
proof. Incident associations keep their separate existing authorization.

`web/src/otelFixture.ts` produces `tests/fixtures/otel-client.json` using the
real SDK/serializer. Rust tests decode this fixture and verify redaction, trace
correlation, delta aggregation, dedup and full-queue retry behavior. Signed
temporary Machine tests exercise all three routes, 503 retry, partial success,
exact policy, upgrade/uninstall/rollback and no Provider credential state.
No real Victoria service or physical iOS device was exercised by these tests.

The export fixture also checks HTTP 200 with an empty body and absent response
Content-Type, as used by the upstream
[VictoriaMetrics response handler](https://github.com/VictoriaMetrics/VictoriaMetrics/blob/master/lib/protoparser/opentelemetry/firehose/http.go)
and [VictoriaTraces HTTP handler](https://github.com/VictoriaMetrics/VictoriaTraces/blob/master/app/vtinsert/opentelemetry/otlphttp.go).
An empty protobuf message is a full-success receipt; this does not relax the
protobuf request type or allow redirects and arbitrary successful HTML bodies.

The complete gate exposed a local-writer teardown race: `flock` can remain on
an inherited/duplicated open-file description after the owner's descriptor is
closed. The acquired lock now explicitly unlocks on all teardown/error paths;
a deterministic duplicate-descriptor test covers this without retrying or
weakening writer exclusion. See the [Linux lock semantics](https://man7.org/linux/man-pages/man2/flock.2.html).

Initial production-build comparison against the local-first baseline 30734017:
all 323 JavaScript assets total 9,813,221 bytes versus 9,693,560; independently
gzipped total 2,996,351 versus 2,963,809 (+32,542 bytes, about 31.8 KiB). This is
an all-chunks transfer-size comparison, not a cold-start CPU or iPhone latency
measurement. Subsequent small fixes and final immutable builds are checked
separately; no physical-device performance acceptance is inferred from size.

Protocol references: [OTLP](https://opentelemetry.io/docs/specs/otlp/),
[JavaScript status](https://opentelemetry.io/docs/languages/js/),
[metric single-writer semantics](https://opentelemetry.io/docs/specs/otel/metrics/data-model/#single-writer),
[Victoria OTLP support](https://docs.victoriametrics.com/opentelemetry/).
