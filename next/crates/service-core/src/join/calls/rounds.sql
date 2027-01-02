-- What the children of managed calls read, among the receipts of their callers.
-- The copies that one Machine still has to remove, and the reviews of one input.
CREATE INDEX IF NOT EXISTS agent_reads_left ON agent_operations(caller)
 WHERE operation='reads/ended' AND json_extract(receipt,'$.removed')=0;
CREATE INDEX IF NOT EXISTS agent_round_identity ON agent_operations(json_extract(receipt,'$.identity'))
 WHERE operation GLOB 'round/*';
