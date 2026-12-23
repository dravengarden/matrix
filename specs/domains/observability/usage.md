---
description: Read before changing Provider usage observation, collector refresh admission, cached snapshots or usage recovery UI.
---

# Provider usage observations

### req-y20001: Collection distinct from cached reads

Account quota observations and ACP session context/cost telemetry are
different facts. Cached views neither run collectors nor rewrite observation
timestamps. A manual refresh returns promptly and shares one in-flight
collection per account; the Controller owns progress and publishes snapshot
changes to clients.

Source: `src/usage.rs`, `components/server-runtime/src/server/usage_api.rs`.

- Verified-by: `test:src/usage.rs::cached_views_neither_start_collectors_nor_rewrite_observations`
- Verified-by: `test:src/usage.rs::manual_refresh_returns_at_once_and_coalesces_one_collection`
- Verified-by: `test:src/usage.rs::detached_refresh_observer_still_publishes_and_reuses_its_result`

### req-y20002: Shared refresh admission survives failure and restart

All Service collector refresh entry points share the five-minute attempt
cooldown, including failures. With a persistent cache, reserve the attempt
before dispatch; unwritable reservation blocks collection, and a restart
must not reset the budget. An account removed from the current binding
list does not thereby erase admission history.

Source: `src/usage.rs`, `src/usage/limiter.rs`.

- Verified-by: `test:src/usage.rs::failed_collection_cannot_be_retried_through_other_entry_points`
- Verified-by: `test:src/usage.rs::unwritable_reservation_never_starts_a_collection`
- Verified-by: `test:src/usage.rs::claimed_attempt_survives_restart_and_blocks_every_refresh_path`
- Verified-by: `test:src/usage/limiter.rs::restart_and_lost_dispatch_keep_reservations_and_corrupt_journal_fails_closed`

### req-y20003: Preserve scope and freshness of usage observations

Transient collection failure retains the previous successful Service
value with its original observation time and stale/error metadata.
Authentication failure does not reuse Service cached limits. Named
native snapshots are keyed by owner/account and bound to the same login
scope; a superseded query cannot populate a new login. Persist successful
native observations only for their matching scope, not another account.

Source: `src/usage.rs`, `src/usage/native.rs`.

- Verified-by: `test:src/usage.rs::transient_failure_retains_last_good_provider_value`
- Verified-by: `test:src/usage.rs::authentication_failure_never_reuses_cached_limits`
- Verified-by: `test:src/usage/native.rs::a_successful_observation_survives_restart_only_for_its_login`
- Verified-by: `test:src/usage/native.rs::superseded_query_cannot_fill_a_new_login_and_failure_retains_only_its_own_snapshot`
- Verified-by: `test:src/usage/native.rs::cache_is_owner_and_account_scoped_and_attempts_are_coalesced`

### req-y20004: Usage UI recovery is read-only

About resume/reconnect retries the shared usage snapshot and executor
reads, not Provider collection. A failed read leaves the prior observation
with its age and stale presentation; it cannot revive an old refreshing
flag. Show active Controller progress or a future schedule only; overdue
time is delayed, missing time is unknown, and network failure is distinct
from collection failure.

Source: `web/src/usage/usageRecovery.ts`.

- Verified-by: `test:web/src/usageRecovery.test.ts::the header uses Controller progress or a future schedule, never a perpetual 0m`
- Verified-by: `test:web/src/usageRecovery.test.ts::a historical observation retains its age and data, not a stale refreshing flag`
- Verified-by: `test:web/src/usageRecovery.test.ts::About resumes by GETting the shared snapshot and executors, retains data on failure and clears on recovery`

### req-p8v4km: Preserve passive turn observations by account

Use the session's bound provider and provider_account_id for attribution.
For matrix-pi-anthropic, matrix-pi-openai and matrix-pi-gemini, project ACP
`_meta.quota.model_usage[].token_count` into existing turn_cache_facts.
Retain optional cache_write_5m_tokens and cache_write_1h_tokens as write_5m
and write_1h per model, including explicit zeros. Keep absent values unknown.
The adapter already assigns aggregate-only Anthropic writes to its configured
TTL. Never add the split to aggregate writes or inclusive input.

On completion or model error, accept `_meta.quota.rate_limit` only for matching
Anthropic or OpenAI API bindings. Keep the newest valid UTC observed_at and
HTTP status per binding in the shared usage service, including 429 and 5xx.
Allow only validated anthropic-ratelimit-* or x-ratelimit-* request and token
limit, remaining and reset values (including input and output), and retry-after.
Preserve reset durations or timestamps with their observation time. Retain
the last observed 429 retry-after and its time separately across later successes.
Ignore malformed or out-of-order updates. In-memory snapshots may disappear
on restart. Missing headers convey no budget information.

- Verified-by: manual:Replay split, zero and missing TTLs and out-of-order success and error fixtures across two accounts on SQLite and PostgreSQL.

### req-d4t7wk: Estimate observed API usage from recorded facts

For each binding above, return passive_observed totals for UTC today and
trailing 7 and 30 days by turn completion time. Count distinct turns across
model rows. Sum inclusive input I, cached reads R, aggregate writes W, both
write tiers, uncached input U = I − R − W and output O. Use the complete
split for W when aggregate writes are absent. Cache share is 100 × sum(R)
divided by sum(I), unavailable at zero input. Never infer missing usage from
a rate-limit observation or include another account's turns.

For Anthropic and OpenAI API accounts, use models/prices.toml by effective
date and matching model under claude-code and codex respectively. Apply any
catalog-defined long-context tier above its threshold using request context,
never window totals. The current catalog supplies standard rates only.
For each priced model row sum U × input rate, R × cache-read rate, 5m writes
× 1.25 × input rate, 1h writes × 2 × input rate for Anthropic, and O × output
rate, then divide by 1,000,000 for USD. Use catalog write rates for any
reported OpenAI tiers. Count reasoning included in output once. Sum before
display rounding. Mark USD as estimated. Omit the estimate for an incomplete
or inconsistent cost breakdown, unknown price or Gemini subscription.
Keep observed token metrics available independently.

- Verified-by: manual:Check mixed-model and boundary-time fixtures against hand-calculated totals, including unpriced models, unknown write splits and Gemini.

### req-z9n3ka: Display passive evidence in Usage & Quotas

For these bindings show 30-day observed tokens, cache share when known and
estimated USD when available in account rows. Show window breakdowns and
turn counts in details. Surface observed request and token headroom when
available, with status, observation time, reset values and last 429 retry
information in details. Label historical observations clearly. Never present
them as a live balance, subscription quota or invoice. Show “No turns observed”
for an empty window while keeping independent error snapshots visible.
A failed read must remain distinguishable from an empty window. Opening or
refreshing these views only reads local observations.

- Verified-by: manual:Render priced API, Gemini, empty, failed read and throttled account fixtures in rows and details without network collection.

### req-v2p602: Attribute usage once per observed turn and pool

Target ``specs/domains/observability/usage.md``. In Usage & Quotas offer all Agents
for the Account and a filter by immutable Agent ID across revisions, including
archived IDs. Aggregate the current group's authorized Credential set at read
time. Explain that changing membership regroups history. Match owner, provider
and provider_account_id on turn_cache_facts. Deduplicate by session_id,
session_created_at_ms and turn_end_seq before counting turns. Preserve each
model contribution exactly once. Persist nullable Agent ID and revision on
new facts in both stores and copier from the exact session_agents binding.
Backfill only on proven session incarnation, agent_no and Credential match.
Keep unknowns in account totals as unattributed and outside Agent filters.
Never join against the current Agent head or lose attribution on purge.

Reuse req-p8v4km, req-d4t7wk and req-z9n3ka for UTC today, trailing 7/30 days,
tokens, cache share from summed counts and estimated USD. Withhold incomplete
estimates. Display independent anthropic-ratelimit-* and x-ratelimit-* evidence
and last 429 at Credential scope. Never allocate that headroom to an Agent.
Deduplicate windows through an authoritative observation-to-pool mapping
(preserving P1 provenance on `entitlements` and `quota_pools` while allowing
multiple linked Credential observations to reference one verified upstream
pool key) by owner, verified pool key, meter and window using newest valid
observations. Only explicit verified common pool identity permits coalescing;
keep unverified or unknown-meter pools separate even when labels and reset
times match. Never sum percentages or infer a subscription window from passive
spend. Filtering turns leaves shared pool labels and values intact.

- Verified-by: manual:Reconcile two Agents sharing one Credential plus an API sibling, unknown turns, purged sessions, shared and independent windows with identical labels/resets, missing prices and a historical 429 before and after unlink.

### req-v2p603: Show preferred quota windows in the compact Status Bar

Target ``specs/domains/observability/usage.md``. Extend `web/src/desktop/DesktopTopBarUsage.tsx`
and `web/src/aboutPreferences.ts` with owner-scoped visibility, meter and window
order per Identity in owner preferences. Register the display settings as
neutral under req-v2c010 with scoped discovery and preference writes. Migrate existing choices without enabling hidden rows.
Show current session's visible Identity first, then saved order. Render Vendor
badge and handle once. Without a saved choice show the 5h window first, then W,
without a group label. An owner preference may put W first for an Identity. W
means weekly. Match by window semantics.
Show remaining percentage and emphasize the lowest fresh remaining value.
When space permits only one window show that tightest value with its label,
breaking ties by saved order. Reserve widths and expose overflow by keyboard
and touch with full meter, reset time, freshness and Credential detail.
Mark stale values, distinguish unknown from zero and omit unsupported windows.
Use cached reads only. Preserve explicit refresh admission under req-y20002.

- Verified-by: manual:Render three Identities with different saved window orders at wide and narrow widths, reorder and reload, then replay missing, stale and zero windows without starting collectors.

### req-b7n3qd: One refused usage event neither blocks nor loses others

A shared gateway may report for the agent its consumer's signed package names
in the sidecar's `--agent`, or for the consumer's adapter slot when none is
named. The Controller settles each event of a batch on its own:

- An event it may count is stored, whatever stands before it.
- An event that is broken for every Controller is kept whole, once, as a
  runtime incident `provider_usage_invalid`, and then leaves the Machine.
- An event of an unknown source or a newer format stays on the Machine, and so
  does everything after it, because an acknowledgement covers all before it.
  Storing the later events again when the batch repeats counts nothing twice.
  The log names the event and the reason once per connection.

A batch whose sequence envelope contradicts its events is not judged and stays
on the Machine.

Source: `components/server-runtime/src/server/machine_events/usage_batch.rs`.

- Verified-by: `test:components/server-runtime/src/server/provider_usage_source_tests.rs::a_shared_gateway_reports_for_the_agent_its_package_names`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::unknown_usage_waits_without_blocking_or_losing_other_usage`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::broken_usage_is_kept_once_as_an_incident_and_leaves_the_queue`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::a_newer_format_waits_for_a_newer_controller`
- Verified-by: `test:components/server-runtime/src/server/machine_events/usage_batch/tests.rs::a_batch_that_contradicts_its_envelope_is_not_judged`
