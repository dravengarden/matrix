CREATE TABLE IF NOT EXISTS automation_proposals(
 owner TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,
 PRIMARY KEY(owner,id),
 FOREIGN KEY(owner,id,revision) REFERENCES automation_revisions(owner,id,revision)
) STRICT;
