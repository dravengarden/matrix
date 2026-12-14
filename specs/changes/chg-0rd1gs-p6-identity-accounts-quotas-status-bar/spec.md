# P6 Identity grouping, usage and Status Bar

## Goal

Give one person a single Account view across Runtimes without sharing
authentication or guessing which limits are shared. Use P5 stable Agent IDs
(chg-9p9rhz), P1 req-v2e001 and the existing Option A observations.

At dfa9616ce, `components/store/src/store/provider_accounts/identities/mod.rs`
validates source_account_id on both Entitlement and Identity. Reparenting an
Entitlement would break that check. Keep the provenance graph intact.
`components/server-accounts/src/server/provider_accounts/metadata.rs` retains
method and initiation authority. Grouping grants no access.

## Delta

### ADDED req-v2p601: Let a person group same-Vendor Identities reversibly

Target `specs/domains/accounts/preferences-and-controls.md`. Add an owner-only
link/unlink preview in Settings → Accounts. Show both handles, Vendor, affected
Credentials and post-change grouping. Require explicit confirmation of one
upstream identity and selected primary. Recheck person, owner, current signed
Vendor, registry membership, lifecycle, source lineage and expected revisions
inside the write. Refuse stale, incomplete, revoked, mixed-owner or cross-Vendor
inputs atomically. Expose at most ask_owner through MCP. Never infer consent
from matching labels, emails, fingerprints, models or quota observations.

Classify grouping as C under req-v2c010 and keep raw facts analytical.
Add identity_links as a presentation overlay in PostgreSQL and SQLite and
`components/store/src/store/copy.rs`. Key by owner_user_id and member Identity ID,
with same-owner and Vendor composite references to identities for member and
primary. Lock involved roots in ID order, compare group revisions, forbid
self-links, chains and cycles. Attach only independent leaves to a root.
Unlink a leaf by deleting its edge. Detach all leaves before changing root.
Advance affected Identity revisions and audit actor, operation ID, before/after
IDs and result in the transaction. Deduplicate retries by owner and operation.
Ignore invalid enrichment and render independent Credentials. Preserve
provider_accounts.entitlement_id, source IDs, Entitlements, quota_pools,
secret material, custody, generation, browser links and Agent slugs.

Group the Account Card by effective primary with distinct Entitlements and
Credential rows, including subscription and API key for one upstream account.
Keep each action keyed to its original Credential. Use confirmed Vendor
badges G for Google, O for OpenAI and A for Anthropic with accessible full
names. Fall back to Vendor text for unmapped values. Keep P4 account refs
stable and expose authorized grouping via Identity links.

- Verified-by: manual:Race link against unlink and revocation on both stores, copy and restart, verify independent sign-in and exact restoration, and deny agent and foreign-owner writes.

### ADDED req-v2p602: Attribute usage once per observed turn and pool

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

### ADDED req-v2p603: Show preferred quota windows in the compact Status Bar

Target ``specs/domains/observability/usage.md``. Extend `web/src/desktop/DesktopTopBarUsage.tsx`
and `web/src/aboutPreferences.ts` with owner-scoped visibility, meter and window
order per Identity in owner preferences. Register the display settings as
neutral under req-v2c010 with scoped discovery and preference writes. Migrate existing choices without enabling hidden rows.
Show current session's visible Identity first, then saved order. Render Vendor
badge and handle once. Default Husky to Gemini 5h then W without a group label,
Lark and Pika to W then 5h. W means weekly. Match by window semantics.
Show remaining percentage and emphasize the lowest fresh remaining value.
When space permits only one window show that tightest value with its label,
breaking ties by saved order. Reserve widths and expose overflow by keyboard
and touch with full meter, reset time, freshness and Credential detail.
Mark stale values, distinguish unknown from zero and omit unsupported windows.
Use cached reads only. Preserve explicit refresh admission under req-y20002.

- Verified-by: manual:Render Husky, Lark and Pika at wide and narrow widths, reorder and reload, then replay missing, stale and zero windows without starting collectors.

## Verification

Compare `web/src/settings/v4/UsageQuotasSection.tsx` and the Status Bar with
`components/server-runtime/src/server/usage_api.rs` across two owners. Check
that grouping never changes login, placement or spend authority. Roll back
Web and Controller independently to ungrouped reads with new metadata intact.
Keep all active bindings, workers, MCP plans and in-flight operations unchanged.
