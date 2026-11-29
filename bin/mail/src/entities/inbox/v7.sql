CREATE TABLE imap_sync_receipts (
 account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL,
 high INTEGER NOT NULL, succeeded INTEGER NOT NULL,
 PRIMARY KEY(account,folder)
) WITHOUT ROWID;
CREATE TABLE imap_sync_preferences (
 account TEXT PRIMARY KEY, push INTEGER NOT NULL, interval_seconds INTEGER NOT NULL CHECK(interval_seconds BETWEEN 1 AND 86400)
) WITHOUT ROWID;
