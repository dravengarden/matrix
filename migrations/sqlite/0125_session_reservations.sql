-- Sessions that one operation of the library holds while it moves them into the
-- Trash or out of it (chg-n24pzc). A row ends with the operation.
CREATE TABLE session_reservations (
    session_id TEXT PRIMARY KEY REFERENCES sessions(id) ON DELETE CASCADE,
    operation_id TEXT NOT NULL CHECK (length(operation_id) > 0),
    direction TEXT NOT NULL CHECK (direction IN ('trash', 'restore')),
    reserved_at_ms INTEGER NOT NULL
);
CREATE INDEX session_reservations_operation_idx
    ON session_reservations (operation_id);
