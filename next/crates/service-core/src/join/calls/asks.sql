-- Calls with a preset for the owner, among the receipts of their callers: the
-- one of an operation, those that wait, those that may start, and the answers
-- that the caller has not heard.
CREATE INDEX IF NOT EXISTS agent_ask_operation
 ON agent_operations(caller,json_extract(receipt,'$.operation')) WHERE operation GLOB 'ask/*';
CREATE INDEX IF NOT EXISTS agent_ask_open ON agent_operations(caller)
 WHERE operation GLOB 'ask/*' AND json_extract(receipt,'$.state')='waiting';
CREATE INDEX IF NOT EXISTS agent_ask_due ON agent_operations(operation)
 WHERE operation GLOB 'ask/*' AND json_extract(receipt,'$.state')='once' AND json_extract(receipt,'$.settled')=0;
CREATE INDEX IF NOT EXISTS agent_ask_notice ON agent_operations(json_extract(receipt,'$.notice'))
 WHERE operation GLOB 'ask/*';
