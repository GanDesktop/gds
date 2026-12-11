CREATE TABLE IF NOT EXISTS imap_folders (
    account TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid_validity INTEGER NOT NULL CHECK (uid_validity BETWEEN 1 AND 4294967295),
    server_count INTEGER NOT NULL CHECK (server_count BETWEEN 0 AND 4294967295),
    PRIMARY KEY (account, folder),
    UNIQUE (account, folder, uid_validity)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS imap_messages (
    account TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    uid INTEGER NOT NULL CHECK (uid BETWEEN 1 AND 4294967295),
    raw BLOB NOT NULL,
    PRIMARY KEY (account, folder, uid_validity, uid),
    FOREIGN KEY (account, folder, uid_validity)
        REFERENCES imap_folders (account, folder, uid_validity) ON DELETE CASCADE
) WITHOUT ROWID;
