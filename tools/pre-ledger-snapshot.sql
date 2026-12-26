-- A historical replay describes only its input, never a current Home. Limit
-- it to schemas with lineage (67) and before transcript and incident moves
-- (already possible at 124). An empty set of marks alone proves nothing.
SELECT max(version) BETWEEN 67 AND 123
   AND min(success) = 1
   AND NOT EXISTS (SELECT 1 FROM agent_api_operations WHERE owner_user_id = 'matrix.moved')
   AND NOT EXISTS (SELECT 1 FROM settings WHERE key GLOB 'transcript_ledger:*')
   AS historical
FROM _sqlx_migrations
