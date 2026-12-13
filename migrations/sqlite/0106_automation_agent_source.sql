-- The R2 evidence names the immutable placement-specific projection.
-- Keep the interactive source revision for change indicators and edit staging.
ALTER TABLE automation_revision_bindings ADD COLUMN source_agent_revision BIGINT CHECK (source_agent_revision > 0);
