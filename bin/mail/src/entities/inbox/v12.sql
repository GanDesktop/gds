CREATE TABLE mail_reminders (
    account TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL, uid INTEGER NOT NULL,
    due INTEGER NOT NULL, kind TEXT NOT NULL CHECK(kind IN ('later','follow-up')),
    notified INTEGER NOT NULL DEFAULT 0 CHECK(notified IN (0,1)),
    subject TEXT NOT NULL, original_folder TEXT NOT NULL, revision TEXT NOT NULL,
    reply_to TEXT, inbox_epoch INTEGER, inbox_uid INTEGER NOT NULL DEFAULT 0, after_document INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(account,folder,epoch,uid),
    FOREIGN KEY(account,folder,epoch,uid) REFERENCES imap_headers(account,folder,uid_validity,uid) ON DELETE CASCADE
) WITHOUT ROWID;
CREATE INDEX mail_reminders_due ON mail_reminders(account,due) WHERE notified=0;
CREATE VIEW mail_snoozed AS SELECT account,folder,epoch,uid FROM mail_reminders
WHERE kind='later' AND notified=0 AND due>unixepoch();
