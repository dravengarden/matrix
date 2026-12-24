-- Every session that was purged. A missing session alone does not prove a purge:
-- this database can be an older copy. Rows of other databases that belong to a
-- session go only with this proof.
CREATE TABLE session_purges (
    session_id TEXT PRIMARY KEY,
    purged_at_ms BIGINT NOT NULL
);

CREATE FUNCTION note_purged_session() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 INSERT INTO session_purges (session_id, purged_at_ms)
 VALUES (OLD.id, (extract(epoch FROM now()) * 1000)::bigint)
 ON CONFLICT (session_id) DO NOTHING;
 RETURN NULL;
END $$;
CREATE TRIGGER sessions_purged AFTER DELETE ON sessions
 FOR EACH ROW EXECUTE FUNCTION note_purged_session();
