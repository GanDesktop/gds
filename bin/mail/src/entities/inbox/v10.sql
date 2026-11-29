CREATE TABLE mail_label_colors (
    account TEXT NOT NULL, scope TEXT NOT NULL, name TEXT NOT NULL, color TEXT NOT NULL,
    PRIMARY KEY(account,scope,name)
) WITHOUT ROWID;
CREATE TABLE mail_local_labels (
    account TEXT NOT NULL, local_id TEXT NOT NULL, name TEXT NOT NULL,
    PRIMARY KEY(account,local_id,name)
) WITHOUT ROWID;
CREATE TABLE imap_label_policy (
    account TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL,
    gmail INTEGER NOT NULL, writable INTEGER NOT NULL, permanent TEXT NOT NULL,
    PRIMARY KEY(account,folder,epoch),
    FOREIGN KEY(account,folder,epoch) REFERENCES imap_folders(account,folder,uid_validity) ON DELETE CASCADE
) WITHOUT ROWID;
-- MSGID is an unsigned 64-bit decimal, beyond SQLite's signed INTEGER range.
CREATE TABLE gmail_letters (
    account TEXT NOT NULL, msgid TEXT NOT NULL, local_id TEXT NOT NULL, labels TEXT NOT NULL,
    PRIMARY KEY(account,msgid), UNIQUE(account,local_id)
) WITHOUT ROWID;
CREATE INDEX mail_pending_labels ON imap_actions(account,folder,epoch,uid,id)
    WHERE kind IN ('keyword','gmail-label') AND state IN ('pending','dispatching');
