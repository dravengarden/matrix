-- The signed receipt expiry, journaled before consumption, so recovery after a
-- lost response accepts only the deadline the owner approved.
ALTER TABLE cardea_v4_intents ADD COLUMN receipt_exp BIGINT
    CHECK (receipt_exp IS NULL OR receipt_jti IS NOT NULL);
