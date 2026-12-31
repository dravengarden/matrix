CREATE TABLE IF NOT EXISTS service_image_cleanup(
 child TEXT PRIMARY KEY, machine TEXT NOT NULL, parent TEXT, retired INTEGER NOT NULL,
 CHECK((retired=0 AND parent IS NOT NULL) OR (retired=1 AND parent IS NULL))) STRICT;
CREATE INDEX IF NOT EXISTS service_image_parent ON service_image_cleanup(parent);
