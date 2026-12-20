ALTER TABLE bindings ADD COLUMN released INTEGER NOT NULL DEFAULT 0 CHECK(released IN (0,1));
ALTER TABLE effects ADD COLUMN sent_generation INTEGER;
ALTER TABLE effects ADD COLUMN evidence_ref TEXT;

-- The old retry transition cleared may_have_sent and recorded NotApplied
-- for both classes. Only Class 2 had authoritative negative evidence.
UPDATE effects SET sent_generation=attempt_generation WHERE may_have_sent;
UPDATE effects SET may_have_sent=1,
    outcome=CASE WHEN class=1 THEN 'Unknown' ELSE outcome END
    WHERE charged IS NULL AND outcome='NotApplied';
PRAGMA user_version=1;
