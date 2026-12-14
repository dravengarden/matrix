ALTER TABLE agents ADD COLUMN slug TEXT;
ALTER TABLE agents ADD COLUMN alias_of TEXT CHECK(alias_of IS NULL OR (archived AND alias_of<>id));
ALTER TABLE agents ADD COLUMN model_override TEXT;
CREATE UNIQUE INDEX agents_owner_slug ON agents(owner_user_id,slug) WHERE slug IS NOT NULL;
ALTER TABLE agents ADD FOREIGN KEY(owner_user_id,alias_of)
 REFERENCES agents(owner_user_id,id) DEFERRABLE INITIALLY DEFERRED;
UPDATE agents SET model_override=(SELECT payload::json->>'model' FROM agent_revisions r
 WHERE r.owner_user_id=agents.owner_user_id AND r.agent_id=agents.id AND r.revision=agents.current_revision AND r.schema_version=1);

-- Version 1 readers reject version 2 before consulting membership.
ALTER TABLE routes ADD COLUMN overlay TEXT CHECK(overlay IS NULL OR schema_version=2);
CREATE TABLE agent_replacements (
 owner_user_id TEXT NOT NULL, operation_id TEXT NOT NULL, digest TEXT NOT NULL, receipt TEXT NOT NULL,
 PRIMARY KEY(owner_user_id,operation_id)
);

ALTER TABLE session_folders ADD COLUMN folder_revision BIGINT NOT NULL DEFAULT 1;
CREATE FUNCTION advance_folder_revision() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 NEW.folder_revision := OLD.folder_revision + 1;
 RETURN NEW;
END $$;
CREATE TRIGGER session_folder_revision BEFORE UPDATE ON session_folders
 FOR EACH ROW EXECUTE FUNCTION advance_folder_revision();
