-- A Controller started without capture cannot attest to intervening writes.
ALTER TABLE portolan_watermark ADD COLUMN capture_gap BOOLEAN NOT NULL DEFAULT FALSE;
