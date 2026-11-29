CREATE TABLE mail_desktop_pending (
    account TEXT PRIMARY KEY, folder TEXT NOT NULL, epoch INTEGER NOT NULL, uid INTEGER NOT NULL,
    pending INTEGER NOT NULL CHECK(pending >= 0),
    FOREIGN KEY(account, folder, epoch, uid)
      REFERENCES imap_headers(account, folder, uid_validity, uid) ON DELETE CASCADE
);
CREATE TABLE mail_desktop_targets (
    token TEXT PRIMARY KEY, account TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL,
    uid INTEGER NOT NULL, in_flight INTEGER NOT NULL CHECK(in_flight >= 0), created INTEGER NOT NULL DEFAULT (unixepoch()),
    FOREIGN KEY(account, folder, epoch, uid)
      REFERENCES imap_headers(account, folder, uid_validity, uid) ON DELETE CASCADE
);
CREATE INDEX mail_desktop_target_expiry ON mail_desktop_targets(created);
