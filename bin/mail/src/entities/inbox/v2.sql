ALTER TABLE imap_folders ADD COLUMN earliest_uid INTEGER;
CREATE TABLE imap_headers (
    account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL,
    uid INTEGER NOT NULL CHECK (uid BETWEEN 1 AND 4294967295), header BLOB NOT NULL,
    size INTEGER NOT NULL, flags TEXT NOT NULL,
    PRIMARY KEY (account, folder, uid_validity, uid),
    FOREIGN KEY (account, folder, uid_validity)
        REFERENCES imap_folders (account, folder, uid_validity) ON DELETE CASCADE
) WITHOUT ROWID;
-- Version 1 stores the full MIME. Avoid copying it into the new header table.
INSERT INTO imap_headers
    SELECT account, folder, uid_validity, uid, X'', length(raw), '[]' FROM imap_messages;
CREATE TABLE imap_mailboxes (
    account TEXT NOT NULL, folder TEXT NOT NULL, delimiter TEXT, selectable INTEGER NOT NULL,
    flags TEXT NOT NULL,
    PRIMARY KEY(account, folder)
) WITHOUT ROWID;
INSERT INTO imap_mailboxes SELECT account, folder, NULL, 1, '[]' FROM imap_folders;
