-- When the owner cleared the session of a native conversation. Only then, or
-- when the session is gone for good, may the conversation be deleted: one that
-- was merely replaced is kept. Rows from before this column count as kept.
ALTER TABLE session_native_conversations ADD COLUMN cleared_at_ms INTEGER;
