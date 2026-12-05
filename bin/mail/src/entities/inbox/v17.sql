-- Object mailboxes keep a stable UID even when the provider changes the message.
CREATE TABLE imap_object_versions (
    account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, uid INTEGER NOT NULL,
    revision TEXT NOT NULL,
    PRIMARY KEY(account,folder,uid_validity,uid),
    FOREIGN KEY(account,folder,uid_validity,uid) REFERENCES imap_headers ON DELETE CASCADE
) WITHOUT ROWID;
