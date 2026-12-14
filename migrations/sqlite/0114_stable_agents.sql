ALTER TABLE agents ADD COLUMN slug TEXT;
ALTER TABLE agents ADD COLUMN alias_of TEXT CHECK(alias_of IS NULL OR (archived AND alias_of<>id));
ALTER TABLE agents ADD COLUMN model_override TEXT;
CREATE UNIQUE INDEX agents_owner_slug ON agents(owner_user_id,slug) WHERE slug IS NOT NULL;
-- SQLite cannot add a composite FK to a populated table. Use a lossless
-- encoding of the two columns in virtual keys, invisible to table_info.
ALTER TABLE agents ADD COLUMN scoped_id TEXT GENERATED ALWAYS AS (hex(owner_user_id)||':'||hex(id)) VIRTUAL;
CREATE UNIQUE INDEX agents_scoped_id ON agents(scoped_id);
ALTER TABLE agents ADD COLUMN scoped_alias TEXT GENERATED ALWAYS AS (
 CASE WHEN alias_of IS NOT NULL THEN hex(owner_user_id)||':'||hex(alias_of) END
) VIRTUAL REFERENCES agents(scoped_id) DEFERRABLE INITIALLY DEFERRED;
UPDATE agents SET model_override=(SELECT json_extract(payload,'$.model') FROM agent_revisions r
 WHERE r.owner_user_id=agents.owner_user_id AND r.agent_id=agents.id AND r.revision=agents.current_revision AND r.schema_version=1);

-- Version 1 readers reject version 2 before consulting membership.
ALTER TABLE routes ADD COLUMN overlay TEXT CHECK(overlay IS NULL OR schema_version=2);
CREATE TABLE agent_replacements (
 owner_user_id TEXT NOT NULL, operation_id TEXT NOT NULL, digest TEXT NOT NULL, receipt TEXT NOT NULL,
 PRIMARY KEY(owner_user_id,operation_id)
);

ALTER TABLE session_folders ADD COLUMN folder_revision INTEGER NOT NULL DEFAULT 1;
CREATE TRIGGER session_folder_revision AFTER UPDATE ON session_folders
 WHEN NEW.folder_revision=OLD.folder_revision
 BEGIN
 UPDATE session_folders SET folder_revision=OLD.folder_revision+1 WHERE id=NEW.id;
 END;
