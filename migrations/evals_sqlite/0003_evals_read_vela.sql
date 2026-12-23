-- Evals reads its numbers from Vela. What must outlive a pruned fact gets a
-- table. The rollup tables stay for a rollback to the release before, which
-- marks them with each fact; a later migration drops them.

CREATE TABLE eval_fact_sessions (
    session_id TEXT NOT NULL PRIMARY KEY
);
INSERT INTO eval_fact_sessions (session_id)
SELECT DISTINCT session_id FROM eval_facts WHERE session_id IS NOT NULL;

CREATE TABLE eval_user_text_keys (
    session_id TEXT NOT NULL,
    session_created_at_ms INTEGER NOT NULL,
    text_key TEXT NOT NULL,
    PRIMARY KEY (session_id, session_created_at_ms, text_key)
);
INSERT INTO eval_user_text_keys (session_id, session_created_at_ms, text_key)
SELECT DISTINCT session_id, session_created_at_ms, json_extract(dims, '$.text_key')
FROM eval_facts
WHERE family = 'user_turn' AND session_id IS NOT NULL AND session_created_at_ms IS NOT NULL
    AND json_extract(dims, '$.text_key') IS NOT NULL;
