-- What the actor of a new session gets, written before the session is registered and
-- gone when its actor has it (chg-n24pzc). For that time its mark in `settings` is
-- "held", so a release that does not know this table leaves the session alone. There
-- is no reference to `sessions`: that row comes later.
CREATE TABLE session_births (
    session_id TEXT PRIMARY KEY,
    plan TEXT NOT NULL,
    planned_at_ms INTEGER NOT NULL
);
