-- Proof consumption belongs to the mutation even when Git capture is off.
CREATE TABLE portolan_approvals (
    proof_id TEXT PRIMARY KEY NOT NULL,
    owner_id TEXT NOT NULL,
    operation_id TEXT NOT NULL,
    digest TEXT NOT NULL,
    UNIQUE(owner_id, operation_id)
);
INSERT INTO portolan_approvals (proof_id,owner_id,operation_id,digest)
SELECT proof_id,owner_id,operation_id,digest FROM portolan_audit WHERE proof_id IS NOT NULL;
