-- Keep the source key after an owner renames, edits or archives a generated Agent.
ALTER TABLE agents ADD COLUMN generation_key TEXT;
CREATE UNIQUE INDEX agents_owner_source ON agents(owner_user_id,generation_key);
CREATE UNIQUE INDEX agents_owner_name ON agents(owner_user_id,name);
