-- Owner policy for agent-initiated use of an Account. NULL means "use the
-- kind default" (deny for api_key, allow for subscriptions); resolved in code.
ALTER TABLE account_metadata ADD COLUMN agent_initiated_use TEXT CHECK (agent_initiated_use IN ('deny', 'allow'));
