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

Design review round 1: Neon High `call-r2bqcrdm` (4 critical, 2 high) and
round 2 `call-pk4g47tr` (1 critical, 1 high on Decision 2) and round 3
`call-j4s5wnx4` (2 high on Decision 2), folded in below. Input-idle detection inside the stream was dropped: relays never
inspect RFB payloads (`docs/machine-browser.md`, stream relay), and noVNC sends
update requests continuously, so the Machine cannot tell input from display
traffic.

1. **Ceiling.** OVH `browser.max_instances = 3` (schema bound 0–4).
2. **Elastic browser budgets instead of up-front maximums.** The ledger's
   charging rule stays exactly as it is (a reservation equals the unit's
   granted budget; the used part is already deducted from headroom, the
   ledger counts only the unused remainder; exact refunds). What changes is
   how much is granted:
   - A new Device setting `browser.memory_initial` (bytes, static default
     `0` meaning "same as `browser.memory_max`", so other Machines keep
     today's behaviour; a nonzero value must lie within
     `memory_reserve`–`memory_max`, checked only when nonzero so existing
     configurations and `DEVICE_BYTE_ORDER` stay valid; `Live`) caps the budget
     granted at open. OVH sets 1 GiB (the measured median peak).
   - Supervision samples each running unit's `memory.current` net of
     `inactive_file`. When it comes within 128 MiB of the unit's `MemoryHigh`
     and the budget is below `browser.memory_max`, the Machine reserves a
     256 MiB step in the ledger under the same rule as an open (Decision 3's
     session reserve included). Under the instance's lifecycle lock it checks
     that the unit's current `InvocationID` equals the one recorded at launch,
     raises `MemoryMax`/`MemoryHigh` with `systemctl --user set-property
     --runtime`, reads the unit cgroup's `memory.max` back and re-checks the
     `InvocationID`. On success the reservation grows by exactly that step
     (refunded with the slot as today); on any mismatch, an inactive unit or a
     failed read-back it runs `systemctl --user revert` on the unit and
     refunds the step. Before every unit start the Machine also runs
     `systemctl --user revert` on the (reused) unit name and, after start,
     verifies the cgroup's `memory.max` equals the granted budget, stopping
     the unit otherwise, so a leftover runtime drop-in can never raise a later
     open's limit. If a step cannot be reserved the browser stays at its
     budget and is throttled inside its own cgroup. Budgets are never lowered
     while running. This replaces the invariant "a running unit's `MemoryMax`
     is never raised" with "raised only in ledger-reserved, invocation-bound
     steps".
   - Unused budget therefore stays small (at most one step plus the gap to
     `MemoryHigh`), so browsers neither block workers with large idle
     reservations nor take memory a worker was promised.
   - When a worker launch waits on memory, the Machine first hibernates
     detached browsers (longest-detached first, with snapshots, under the
     existing make-room locks and re-checks) before refusing the launch.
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
6. **Ceilings unchanged.** `browser.memory_max` 2 GiB, `memory_high` 1.5 GiB
   and `memory_reserve` 768 MiB stay at their defaults: the 896 MiB of tmpfs
   counts inside `MemoryMax`, so a browser that needs it can still grow there
   in steps (Decision 2).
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
   behaviour on every Machine: `memory_initial` defaults to `memory_max`).
2. OVH Device settings via `cowboy config` (owner-approved by this change):
   `browser.max_instances=3`, `browser.session_reserve=2GiB`,
   `browser.memory_initial=1GiB`, `browser.max_runtime=1h`.
3. Acceptance on OVH with test accounts only: three standalone browsers while
   sessions run; record admitted budgets, refusals, make-room events,
   `MemAvailable`, PSI and session start latency for 30 min; start a worker
   while all three run and verify it starts (detached browsers yield) and no
   session is reclaimed; load a heavy page in one browser and verify its
   budget grows in steps only while the session reserve holds.

## Delta

### ADDED req-brc4p1: Browser admission keeps a session reserve

In `specs/domains/standalone-browsers.md`: a browser open is admitted only if
the Device headroom, after every outstanding reservation and the browser's
budget, still holds `max(512 MiB, browser.session_reserve)`; worker admission
keeps the 512 MiB floor.

- Verified-by: manual:planned — test:components/machine/src/launch_ledger.rs::browser_admission_keeps_session_reserve_and_workers_keep_floor

### ADDED req-brc4p2: Browsers yield memory to workers

In `specs/domains/standalone-browsers.md`: a browser is granted at most
`browser.memory_initial` at open and grows in 256 MiB ledger-reserved steps up
to `browser.memory_max` only while the session reserve holds; a worker launch
short of memory first hibernates detached browsers before refusing; a browser open
short of memory runs make-room before refusing; the Web viewer detaches a view
hidden for 10 minutes.

- Verified-by: manual:planned — test:components/machine/src/machine_browser/manager/supervision.rs::budget_grows_in_reserved_steps_and_never_past_session_reserve
- Verified-by: manual:planned — test:components/machine/src/machine_browser/unit.rs::raise_is_invocation_bound_and_stale_dropins_are_reverted_before_start
- Verified-by: manual:planned — test:src/config/tests.rs::memory_initial_zero_keeps_existing_byte_order_valid
- Verified-by: manual:planned — test:components/machine/src/machine_browser/manager/eviction.rs::memory_short_open_and_worker_wait_hibernate_detached_browsers_first
- Verified-by: manual:planned — test:web/src/machineBrowser/viewerVisibility.test.ts::hidden_view_detaches_after_ten_minutes

## Verification

- Verified-by: manual:OVH acceptance in Rollout step 3 recorded with this change
- Verified-by: check:check-compact
