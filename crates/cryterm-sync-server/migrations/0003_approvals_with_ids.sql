-- Tells an approval from the next one of the same device. Those that are open last
-- 10 minutes at most, so the devices ask again.
DELETE FROM approvals;
ALTER TABLE approvals ADD COLUMN id BYTEA NOT NULL CHECK (octet_length(id) = 16);
