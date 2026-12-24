---
description: Run bounded Vela performance plans and deterministic Layer-1 checks against Matrix UI evidence.
---

# Vela UI performance and Layer-1 checks

Use these [templates](../observability/vela/) as a host operator on Workshop.
They read the shared UI stream across owners. Keep the stream, raw records
and IDs local. Use [scoped diagnostics](client-opentelemetry.md#operator-diagnostics)
for product requests. These checks produce aggregate observations without
writing scores to the Evals ledger.

## Reproduce the checks

From the repository root, the
[fixture check](../observability/vela/check.sh) sends synthetic records to a
private collector on a free loopback port. It needs `vela`, curl and jq. It
validates every PlanV1 and the action-free RuleV1, then asserts exact counts,
ID matching and deadline behavior. It requires complete coverage.

```bash
bash observability/vela/check.sh
```

For a read-only live scan, pin both bounds and replace the offline Track
clock in a scratch copy. The checked-in clock is for the fixture. Vela
returns exit 3 for partial evidence. Preserve the reasons and inspect
selection, field validity, overflow, Track loss and reducer populations
before interpreting a count. Keep the constrained profile. Narrow the
window if replay exceeds its sort or output budget.

```bash
set -eu
plans=observability/vela
logs=/var/lib/vela/logs/matrix-web-ui
until_ms=$(date +%s000)
from_ms=$((until_ms - 7200000))
scratch=$(bash tools/gate-tmpdir.sh)
work=$(mktemp -d -p "$scratch")
trap 'unlink "$work/delivery.toml"; rmdir "$work"' EXIT
sed "s/^evaluation_ms = .*/evaluation_ms = $until_ms/" \
  "$plans/delivery.toml" > "$work/delivery.toml"
vela schema --dir "$logs" --json || test "$?" = 3
for file in "$plans"/{events,http,failures,admission}.toml "$work/delivery.toml"; do
  vela plan check --file "$file" --json
  vela plan run --file "$file" --dir "$logs" --from "$from_ms" --to "$until_ms" --json ||
    test "$?" = 3
done
vela rule check --config "$plans/replay.toml" --json
vela replay --config "$plans/replay.toml" --dir "$logs" --rule foreground-http \
  --since "$from_ms" --until "$until_ms" --mode recompute --json || test "$?" = 3
```

Plans go by the time of the event. A replay goes by the time at which the
record arrived, so records that a browser held back count when they came in.

## Interpret the evidence

- **Events** groups by code and surface. Subtract `breadcrumbs` from `rows`
  to exclude either context marker. Compare primary counts with `correlated`
  (nonempty cmid) and `operations` (nonempty op_id) where applicable.
  A loss marker reports previous domain throttling. Its carrier need not
  be the dropped event. Draft persistence and send attempts normally stay
  in memory until an anomaly flushes the ring.
- **HTTP** counts terminal outcomes including failures. Foreground requires
  both a visible start and no hide during the request. A hidden start can
  have a false hide flag. Missing group keys stay unknown. The histogram
  uses milliseconds and `slow` counts durations of at least one second.
  **Failures** separates foreground status and kind. Info includes expected
  statuses and intentional aborts. **Replay** flags two or more non-info
  foreground failures per surface in one UTC minute and clears on a
  populated clean minute. Empty windows freeze state. Keep this config
  offline and use recompute only.
- **Delivery** uses Track without settlement by capture ID. A match means
  no observed settle strictly before 60 seconds. Captures near the right
  edge remain pending. Check skipped settlements, cancellations, send
  errors and missing IDs before inferring failure. **Admission** uses
  Track sequence from capture to successful queue mutation. Direct sends
  mint a separate durable ID. New queue evidence links `cmid` (capture)
  to `op_id` (outbox), which is the ID on persist and echo. Old builds
  cannot supply this link. Neither check proves server delivery.

## Workshop pilot observations

Through 2026-12-13 10:06 UTC, the retained scan reported **partial**
coverage of the file store that Matrix had then, with one unreadable or
damaged file. The counts below are observations, unsuitable for percentiles or release decisions.

- Of 3,567 primary HTTP rows, 1,919 lacked usable visibility grouping.
  No grouped request recorded a hide transition. Desktop had 109 hidden
  starts and 1,296 foreground requests. Foreground provider calls reached
  one second in 79 of 87 cases. On mobile, 38 of 243 foreground requests
  reached one second, including 14 of 68 review and 7 of 94 session calls.
  Review had six HTTP 502s and nine info aborts. Counting context copies
  would double the 502 count. Investigate review upstream failures and
  provider latency separately.
- All 22 captures and 21 settlements had IDs. One desktop send had no
  settlement within the deadline. No Track keys were lost. All 23 queue
  mutations had operation IDs but lacked capture IDs. No draft rows were
  visible. This leaves draft coverage unknown.
- Of 31 mobile stalled swipes, two had both target and hit outside the
  transcript with a button hit. The other 29 were inside. Investigate
  those on device alongside 14 history render pauses and nine unexpected
  mobile jumps. Two desktop anchor rows carried rate-loss markers.
  Richtext showed three mobile caret-zero events after swap, six unexpected
  desktop caret-zero events and five desktop IME anomalies ending on blur
  or destroy. None of these caret or swipe counts establishes a cause.
