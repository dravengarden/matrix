# Option A passive API usage visibility

## Goal

Show what Matrix observed during real inference for Anthropic API · Personal,
OpenAI API · Personal and Google AI Ultra · Personal. Separate estimates and
response limits from account balances. Keep existing OVH-only placement for
matrix-pi-anthropic and claude-code. Add no migrations, probes, admin keys,
scheduled collection or live API calls.

## Delta

### ADDED req-p8v4km: Preserve passive turn observations by account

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

### ADDED req-d4t7wk: Estimate observed API usage from recorded facts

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

### ADDED req-z9n3ka: Display passive evidence in Usage & Quotas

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

## Verification

Exercise the matrix-pi chg-meq0kq wire contract with synthetic ACP fixtures,
store and service tests, and Web unit tests. Run vasco spec check, cargo fmt,
just check-compact and just test-postgres. Confirm the structure and failure
signal checks pass without baseline increases or signal reductions.
