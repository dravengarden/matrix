-- Minimal placement proof survives hard purge while a Machine is offline.
CREATE TABLE worktree_deletions (
    session_id TEXT PRIMARY KEY,
    runtime TEXT NOT NULL,
    execution TEXT NOT NULL,
    incarnation TEXT NOT NULL
);
