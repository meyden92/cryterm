-- Whether the approver has approved the device. The messages stay until they
-- expire, so that the new device can still fetch the last one.
ALTER TABLE approvals ADD COLUMN finished BOOLEAN NOT NULL DEFAULT false;
