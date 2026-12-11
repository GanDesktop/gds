-- NULL means a database last opened before LSUB was supported, or a folder only
-- visited directly. A successful LIST/LSUB discovery resolves the state.
ALTER TABLE imap_mailboxes ADD COLUMN subscribed INTEGER CHECK(subscribed IN (0,1));
