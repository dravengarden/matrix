# Measured multi-browser capacity with session-protecting admission and reclaim

## Goal

Owner request (2026-12-12): OVH runs one browser at a time
(`browser.max_instances = 1`), which is too few now that standalone browsers
and the OVH-pinned Claude browsers of `chg-b11y68` share it. Run `n`
browsers on OVH, with `n` measured, without affecting OVH's other workloads
(agent sessions and workers, Zion, Machine and host services), and reclaim
browsers automatically.

Non-goals: new hardware, swap tuning, host networking, other Machines'
values (the same mechanism applies to them later).

## Measurements (OVH `vps-b5bef6a4`, 2026-12-12)

| Quantity | Value | Source |
|---|---|---|
| CPUs / RAM | 6 / 11.4 GiB, swap 8 GiB | `nproc`, `free -m` |
| `user-1000.slice` limits | `memory.max` 10.5 GiB, `memory.high` 9.5 GiB; peak 9.5 GiB (incl. page cache) | cgroup files |
| User slice now | anon 2.1 GiB, file 5.1 GiB (4.4 GiB inactive) | `memory.stat` |
| Host `MemAvailable` without a browser running, daily minimum, last 9 days | 3.2 / 4.5 / 5.1 / 5.5 / 6.2 / 6.5 / 8.2 / 8.4 / 8.5 GiB | `sar -r` |
| Browser unit memory peak, last 30 days (16 runs) | p50 1.0 GiB, p90 1.4 GiB, max 1.5 GiB | journald `memory peak` |
| CPU | 12 % user average; load < 3.5 on 6 CPUs | `sar -u`, `sar -q` |
| Memory pressure | PSI `some` avg300 0.00 | `memory.pressure` |

Estimate: with a session reserve `R` (below) of 2 GiB and a browser
working budget `B` of 1.5 GiB (p90 plus margin), the number of browsers the
headroom admits is `floor((MemAvailable − R) / B)`: 0 on the worst day seen
(3.2 GiB), 1–2 on a typical busy day (4.5–5.5 GiB), 3–4 on a quiet day.
CPU is not the limit (each unit is already capped at 200 % of one CPU).
Therefore `n` is a ceiling of **3**, and the effective number at any moment
is decided by memory admission, never by the ceiling alone.

## Decisions

1. **Ceiling.** Set OVH `browser.max_instances = 3` (schema bound 0–4).
2. **Session reserve (new Device setting).** `browser.session_reserve`
   (default 512 MiB, i.e. today's launch-ledger floor; bounds 512 MiB–8 GiB;
   reload `Live`) is the headroom that must remain after a browser's budget
   is reserved. Browser admission in `launch_ledger` uses
   `max(FLOOR_BYTES, browser.session_reserve)` as its floor; worker admission
   keeps `FLOOR_BYTES`, so sessions can still start in memory a browser may
   not take. OVH sets 2 GiB. With fewer than `memory_reserve + session_reserve`
   available, the open is refused (`Reason::Memory`), as today.
3. **Budget sizing.** OVH sets `browser.memory_max = 1536 MiB`,
   `browser.memory_high = 1280 MiB`, `browser.memory_reserve = 768 MiB`
   (measured p90 1.4 GiB, max 1.5 GiB; growth beyond is throttled and then
   OOM-killed inside the browser's own cgroup, never a session's).
4. **Automatic reclaim, existing.** Unchanged and relied on: a detached
   browser hibernates after `browser.hibernate_after` (120 s) with its
   snapshot; an open on a full Machine hibernates the longest-detached other
   instance after 5 s; the Controller's memory reclaim hibernates browsers
   detached for 120 s before it selects any session; `OOMScoreAdjust=1000`.
5. **Automatic reclaim, new: input-idle under pressure.** A browser that is
   `attached` but has had no input (pointer, key, navigation, resize) for
   `browser.input_idle_after` (new Device setting, default 15 min, bounds
   5 min–4 h, or off) counts as reclaimable by the Controller's memory reclaim
   and by capacity make-room, after detached ones and before any session, with
   its stop-time snapshot. The viewer shows "Hibernated to free memory —
   Reopen". A forgotten background tab therefore cannot hold a slot under
   pressure. `starting` instances are never taken.
6. **Run cap.** OVH raises `browser.max_runtime` from 30 min to 2 h so an
   actively used browser is not cut off mid-task; reclaim (4, 5) bounds idle
   use instead.
7. **Ordering guarantee.** Browsers are always reclaimed before sessions and
   never admitted into the session reserve; the reserve and the per-unit
   `MemoryMax` are the guarantee that OVH's other workloads are unaffected.
8. **Observation and rollback.** The Machine already reports running browser
   `memory_bytes` and `budget_bytes`; this change adds counters for
   `Reason::Memory` refusals, make-room and input-idle reclaims per Machine.
   After rollout, if OVH user-slice PSI `some` avg60 exceeds 5 % or a
   session start waits on memory while browsers run, the operator lowers
   `browser.max_instances` (live) and reports it; the settings are live and
   revert without restart.

### Rollout

1. Matrix release with `browser.session_reserve`, `browser.input_idle_after`
   and the counters (defaults keep today's behaviour everywhere).
2. OVH Device settings via `cowboy config` (owner-approved by this change):
   `browser.max_instances=3`, `browser.session_reserve=2GiB`,
   `browser.memory_max=1536MiB`, `browser.memory_high=1280MiB`,
   `browser.max_runtime=2h`, `browser.input_idle_after=15min`.
3. Acceptance on OVH with test accounts only: open three standalone
   browsers while sessions run; record admitted budgets, refusals,
   `MemAvailable`, PSI and session start latency for 30 min; verify input-idle
   reclaim of an untouched attached browser under induced pressure (a
   bounded memory hog in a test scope), and that no session was reclaimed.

## Delta

### ADDED req-brc4p1: Browser admission keeps a session reserve

In `specs/domains/standalone-browsers.md`: a browser open is admitted only if
the Device headroom, after every outstanding reservation and the browser's
budget, still holds `max(512 MiB, browser.session_reserve)`; worker admission
keeps the 512 MiB floor.

- Verified-by: manual:planned — test:components/machine/src/launch_ledger.rs::browser_admission_keeps_session_reserve_and_workers_keep_floor

### ADDED req-brc4p2: Input-idle attached browsers are reclaimable under pressure

In `specs/domains/standalone-browsers.md`: an attached browser without input
for `browser.input_idle_after` is reclaimable by memory reclaim and capacity
make-room after detached browsers and before sessions, with its snapshot;
`starting` browsers never are.

- Verified-by: manual:planned — test:components/machine/src/machine_browser/manager/lifecycle.rs::input_idle_attached_browser_is_reclaimed_after_detached_and_before_sessions

## Verification

- Verified-by: manual:OVH acceptance in Rollout step 3 recorded with this change
- Verified-by: check:check-compact
