CREATE TABLE IF NOT EXISTS automations(
 owner TEXT NOT NULL,id TEXT NOT NULL,title TEXT NOT NULL,revision INTEGER NOT NULL,
 state TEXT NOT NULL,account TEXT NOT NULL,plan BLOB NOT NULL,every_ms INTEGER NOT NULL,
 window_ms INTEGER NOT NULL,binding TEXT NOT NULL,due INTEGER,challenge TEXT,expires INTEGER,operation TEXT,
 PRIMARY KEY(owner,id)
) STRICT;
CREATE INDEX IF NOT EXISTS automation_due ON automations(account,due);
CREATE TABLE IF NOT EXISTS automation_runs(
 owner TEXT NOT NULL,id TEXT NOT NULL,session TEXT PRIMARY KEY,title TEXT NOT NULL,
 account TEXT NOT NULL,revision INTEGER NOT NULL,created INTEGER NOT NULL,due INTEGER,
 state TEXT NOT NULL,seen INTEGER,plan BLOB NOT NULL,binding TEXT NOT NULL,
 UNIQUE(owner,id,due)
) STRICT;
CREATE INDEX IF NOT EXISTS automation_running ON automation_runs(account,state);
CREATE UNIQUE INDEX IF NOT EXISTS automation_single ON automation_runs(owner,id)
 WHERE state IN ('queued','starting','running','unknown');
CREATE TABLE IF NOT EXISTS automation_ops(
 owner TEXT NOT NULL,operation TEXT NOT NULL,digest TEXT NOT NULL,result BLOB NOT NULL,
 PRIMARY KEY(owner,operation)
) STRICT;
CREATE TABLE IF NOT EXISTS automation_revisions(
 owner TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,
 plan BLOB NOT NULL,binding TEXT NOT NULL,PRIMARY KEY(owner,id,revision)
) STRICT;
-- Purging a run must not refund a daily slot or make its due time reusable.
CREATE TABLE IF NOT EXISTS automation_spent(
 owner TEXT NOT NULL,id TEXT NOT NULL,created INTEGER NOT NULL,due INTEGER,
 UNIQUE(owner,id,due)
) STRICT;
CREATE INDEX IF NOT EXISTS automation_spent_day ON automation_spent(owner,id,created);
CREATE INDEX IF NOT EXISTS automation_run_day ON automation_runs(owner,id,created);
CREATE TRIGGER IF NOT EXISTS automation_forget BEFORE DELETE ON automation_runs BEGIN
 INSERT INTO automation_spent VALUES(OLD.owner,OLD.id,OLD.created,OLD.due);
 UPDATE automation_ops SET result=CAST(json_set(CAST(result AS TEXT),'$.runs',json('[]')) AS BLOB)
 WHERE owner=OLD.owner AND json_extract(CAST(result AS TEXT),'$.runs[0].session')=OLD.session;
END;
