-- A successful challenge can authorize exactly one committed operation.
ALTER TABLE portolan_audit ADD COLUMN proof_id TEXT;
CREATE UNIQUE INDEX portolan_consumed_proof ON portolan_audit(proof_id);
