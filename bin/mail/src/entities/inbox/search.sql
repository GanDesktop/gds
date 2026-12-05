CREATE TABLE mail_search_keys (
    id INTEGER PRIMARY KEY,
    account TEXT NOT NULL,
    folder TEXT NOT NULL,
    uid_validity INTEGER NOT NULL,
    uid INTEGER NOT NULL,
    indexed INTEGER NOT NULL DEFAULT 0,
    sent_at INTEGER,
    UNIQUE(account, folder, uid_validity, uid),
    FOREIGN KEY(account, folder, uid_validity)
        REFERENCES imap_folders(account, folder, uid_validity) ON DELETE CASCADE
);
CREATE INDEX mail_search_pending ON mail_search_keys(account, id) WHERE indexed = 0;
CREATE VIRTUAL TABLE mail_search_text USING fts5(sender, subject, body, tokenize='trigram');
CREATE TRIGGER mail_search_header_insert AFTER INSERT ON imap_headers BEGIN
    INSERT INTO mail_search_keys(account, folder, uid_validity, uid)
        VALUES (new.account, new.folder, new.uid_validity, new.uid)
        ON CONFLICT(account, folder, uid_validity, uid) DO NOTHING;
END;
CREATE TRIGGER mail_search_body_insert AFTER INSERT ON imap_messages BEGIN
    INSERT INTO mail_search_keys(account, folder, uid_validity, uid)
        VALUES (new.account, new.folder, new.uid_validity, new.uid)
        ON CONFLICT(account, folder, uid_validity, uid) DO UPDATE SET indexed = 0;
END;
CREATE TRIGGER mail_search_body_update AFTER UPDATE OF raw ON imap_messages
WHEN old.raw <> new.raw BEGIN
    UPDATE mail_search_keys SET indexed = 0 WHERE
        (account, folder, uid_validity, uid) = (new.account, new.folder, new.uid_validity, new.uid);
END;
CREATE TRIGGER mail_search_header_update AFTER UPDATE OF header ON imap_headers
WHEN old.header <> new.header AND NOT EXISTS (
    SELECT 1 FROM imap_messages WHERE (account, folder, uid_validity, uid) =
        (new.account, new.folder, new.uid_validity, new.uid)
) BEGIN
    UPDATE mail_search_keys SET indexed = 0 WHERE
        (account, folder, uid_validity, uid) = (new.account, new.folder, new.uid_validity, new.uid);
END;
-- Either source can outlive the other. Dropping cached bytes restores the header-only
-- projection; expunging the UID removes both sources and the result.
CREATE TRIGGER mail_search_body_delete AFTER DELETE ON imap_messages BEGIN
    UPDATE mail_search_keys SET indexed = 0 WHERE
        (account, folder, uid_validity, uid) = (old.account, old.folder, old.uid_validity, old.uid);
    DELETE FROM mail_search_keys WHERE
        (account, folder, uid_validity, uid) = (old.account, old.folder, old.uid_validity, old.uid)
        AND NOT EXISTS (SELECT 1 FROM imap_headers WHERE
            (account, folder, uid_validity, uid) = (old.account, old.folder, old.uid_validity, old.uid));
END;
CREATE TRIGGER mail_search_header_delete AFTER DELETE ON imap_headers BEGIN
    DELETE FROM mail_search_keys WHERE
        (account, folder, uid_validity, uid) = (old.account, old.folder, old.uid_validity, old.uid)
        AND NOT EXISTS (SELECT 1 FROM imap_messages WHERE
            (account, folder, uid_validity, uid) = (old.account, old.folder, old.uid_validity, old.uid));
END;
CREATE TRIGGER mail_search_unindex AFTER UPDATE OF indexed ON mail_search_keys
WHEN old.indexed = 1 AND new.indexed = 0 BEGIN
    DELETE FROM mail_search_text WHERE rowid = old.id;
END;
CREATE TRIGGER mail_search_delete AFTER DELETE ON mail_search_keys
WHEN old.indexed = 1 BEGIN
    DELETE FROM mail_search_text WHERE rowid = old.id;
END;
INSERT INTO mail_search_keys(account, folder, uid_validity, uid)
    SELECT account, folder, uid_validity, uid FROM imap_messages
    UNION SELECT account, folder, uid_validity, uid FROM imap_headers;
