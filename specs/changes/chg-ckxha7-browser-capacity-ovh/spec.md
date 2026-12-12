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

Estimate. Admission uses `memory_headroom_bytes()`, the tighter of host
`MemAvailable` and the user slice's `memory.high` less its usage net of
`inactive_file` (`components/machine/src/machine_cli/host_resources.rs:87-142`),
and grants each browser a budget between `browser.memory_reserve` (768 MiB)
and `browser.memory_max` (2 GiB, which includes up to 896 MiB of tmpfs). A
running browser actually uses 0.7–1.4 GiB. With a 2 GiB session reserve, the
headroom admits about one browser on the worst day seen, two on a typical busy
day and three or more on a quiet day. CPU is not the limit (each unit is
capped at 200 % of one CPU). So the ceiling is **3**, and memory admission
decides the effective number at any moment.

## Decisions

Design review round 1: Neon High `call-r2bqcrdm` (4 critical, 2 high), folded
in below. Input-idle detection inside the stream was dropped: relays never
inspect RFB payloads (`docs/machine-browser.md`, stream relay), and noVNC sends
update requests continuously, so the Machine cannot tell input from display
traffic.

1. **Ceiling.** OVH `browser.max_instances = 3` (schema bound 0–4).
2. **Browsers yield to workers.** A browser's reservation in the launch ledger
   counts against worker admission only for the part it already uses
   (`memory.current` net of `inactive_file`); its unused budget is
   opportunistic and never blocks a session or worker start. A browser that
   later grows into memory a worker took is throttled at its `MemoryHigh` and
   OOM-killed inside its own cgroup (`OOMScoreAdjust=1000`), never a session.
   When a worker launch still waits on memory, the Machine first hibernates
   detached browsers (longest-detached first, with their snapshots, under the
   existing make-room locks and re-checks) before it refuses the launch.
3. **Session reserve for browser admission.** New Device setting
   `browser.session_reserve` (bytes; default 512 MiB = today's floor; bounds
   512 MiB–8 GiB; `Live`): a browser open is admitted only if headroom, less
   every outstanding reservation and the new budget, still holds
   `max(FLOOR_BYTES, browser.session_reserve)`. OVH sets 2 GiB. Worker
   admission keeps `FLOOR_BYTES`.
4. **Make-room also on memory shortage.** An open that has a slot but not
   enough memory runs the existing make-room step (hibernate other accounts'
   detached instances, longest-detached first, after 5 s detached) and
   retries admission within the same 15 s bound, instead of only polling.
5. **Hidden views detach (Web).** The Web viewer closes its attachment when
   the browser view has been hidden (document hidden, or its Stage tab not
   visible) for 10 minutes and reattaches when shown again; the instance then
   follows the existing detached grace (`browser.hibernate_after`, 120 s) and
   reclaim. This uses only the attachment lifecycle, not stream contents,
   and needs no Machine or wire change.
6. **Sizing unchanged.** `browser.memory_max` 2 GiB, `memory_high` 1.5 GiB and
   `memory_reserve` 768 MiB stay at their defaults: the 896 MiB of tmpfs
   counts inside `MemoryMax`, so lowering them would OOM real profiles.
7. **Run cap.** OVH `browser.max_runtime` = 1 h (from 30 min); hidden-view
   detach (5) and reclaim bound idle holding.
8. **Rollback.** Settings apply to new opens only, so rollback is: lower
   `browser.max_instances`, then hibernate the excess running browsers with
   the existing owner hibernate (each with its snapshot), detached first.
   Triggers come from logs the Machine already writes or this change adds at
   INFO on OVH's journal: browser `Reason::Memory` refusals, worker
   memory-admission waits (`machine_broker.rs`), make-room hibernations, and
   a once-a-minute line with user-slice PSI `some` avg60 and the ledger's
   reserved bytes while any browser runs. No wire or schema change.

### Rollout

1. Matrix release with Decisions 2–5 and 8's log lines (defaults keep today's
   behaviour on every Machine; Decision 2 only changes accounting order).
2. OVH Device settings via `cowboy config` (owner-approved by this change):
   `browser.max_instances=3`, `browser.session_reserve=2GiB`,
   `browser.max_runtime=1h`.
3. Acceptance on OVH with test accounts only: three standalone browsers while
   sessions run; record admitted budgets, refusals, make-room events,
   `MemAvailable`, PSI and session start latency for 30 min; start a worker
   while all three run and verify it starts (detached browsers yield) and no
   session is reclaimed.

## Delta

### ADDED req-brc4p1: Browser admission keeps a session reserve

In `specs/domains/standalone-browsers.md`: a browser open is admitted only if
the Device headroom, after every outstanding reservation and the browser's
budget, still holds `max(512 MiB, browser.session_reserve)`; worker admission
keeps the 512 MiB floor.

- Verified-by: manual:planned — test:components/machine/src/launch_ledger.rs::browser_admission_keeps_session_reserve_and_workers_keep_floor

### ADDED req-brc4p2: Browsers yield memory to workers

In `specs/domains/standalone-browsers.md`: worker admission counts a running
browser's reservation only up to its used memory; a worker launch short of
memory first hibernates detached browsers before refusing; a browser open
short of memory runs make-room before refusing; the Web viewer detaches a view
hidden for 10 minutes.

- Verified-by: manual:planned — test:components/machine/src/launch_ledger.rs::worker_admission_ignores_unused_browser_budget
- Verified-by: manual:planned — test:components/machine/src/machine_browser/manager/eviction.rs::memory_short_open_and_worker_wait_hibernate_detached_browsers_first
- Verified-by: manual:planned — test:web/src/machineBrowser/viewerVisibility.test.ts::hidden_view_detaches_after_ten_minutes

## Verification

- Verified-by: manual:OVH acceptance in Rollout step 3 recorded with this change
- Verified-by: check:check-compact
