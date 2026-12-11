-- The empty folder holds account-wide defaults. A named rule overrides them.
CREATE TABLE imap_download_policy (
 account TEXT NOT NULL, folder TEXT NOT NULL, days INTEGER NOT NULL, prefetch INTEGER NOT NULL,
 body_budget INTEGER, attachment_budget INTEGER, pin INTEGER NOT NULL,
 PRIMARY KEY(account,folder)
) WITHOUT ROWID;
-- Keep measurements after eviction, until the UID vanishes from the remote folder.
CREATE TABLE imap_download_cost (
 account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, uid INTEGER NOT NULL,
 body INTEGER NOT NULL, attachment INTEGER NOT NULL, evicted INTEGER NOT NULL DEFAULT 0,
 PRIMARY KEY(account,folder,uid_validity,uid),
 FOREIGN KEY(account,folder,uid_validity,uid) REFERENCES imap_headers ON DELETE CASCADE
) WITHOUT ROWID;
CREATE TRIGGER imap_download_invalidate AFTER UPDATE OF raw ON imap_messages
 WHEN OLD.raw <> NEW.raw BEGIN
 DELETE FROM imap_download_cost WHERE account=NEW.account AND folder=NEW.folder
 AND uid_validity=NEW.uid_validity AND uid=NEW.uid;
END;
-- A completed time-window/pin scan only revisits later UIDs on the next refresh.
CREATE TABLE imap_download_scans (
 account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, through_uid INTEGER NOT NULL,
 PRIMARY KEY(account,folder,uid_validity),
 FOREIGN KEY(account,folder,uid_validity) REFERENCES imap_folders(account,folder,uid_validity) ON DELETE CASCADE
) WITHOUT ROWID;
