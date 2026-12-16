---
name: cache-heartbeat-audit
description: Audit Matrix's weekly shadow planner wake and prompt-cache retention evidence by owner, provider, account, and route.
---

Run weekly through Matrix Automations when scheduled, or on request in a cheap
analysis preset, outside the planner's own turn.

1. Discover `cache.heartbeat_report` through Matrix MCP. Read it with the
   default seven-day window and select the totals and account routes. Use
   `sessions.cache_metrics` for a scoped follow-up when investigating one planner.
2. Report the cold-wake numerator and denominator, ambiguous wakes, native
   attempt and aggregate sample counts, and estimated net savings in base-input
   token equivalents. Include the evaluated and unknown shadow chains. Treat
   truncated and sparse samples as incomplete.
3. For each account route, list the observed retention tiers, longest warm gap,
   shortest cold gap and invalidation counts. Flag contradictory bounds,
   observed short retention, gaps below 50 minutes, frequent invalidations and
   negative estimates. Where the data permits, compare with the preceding
   weekly report to spot a change.
4. Recommend a margin and chain cap only for account routes with enough
   evidence to justify a change. For unknown retention or progress, describe
   the evidence still needed. Keep the report advisory and leave Phase B
   disabled.
