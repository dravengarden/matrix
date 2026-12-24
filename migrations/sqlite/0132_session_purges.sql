-- Every session that was purged. A missing session alone does not prove a purge:
-- this database can be an older copy. Rows of other databases that belong to a
-- session go only with this proof.
CREATE TABLE session_purges (
    session_id TEXT PRIMARY KEY,
    purged_at_ms INTEGER NOT NULL
);

CREATE TRIGGER sessions_purged AFTER DELETE ON sessions
BEGIN
 INSERT INTO session_purges (session_id, purged_at_ms)
 SELECT OLD.id, CAST(strftime('%s', 'now') AS INTEGER) * 1000
 WHERE NOT EXISTS (SELECT 1 FROM session_purges WHERE session_id = OLD.id);
END;
