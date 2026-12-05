CREATE TABLE mail_junk_settings(account TEXT PRIMARY KEY, enabled INTEGER NOT NULL);
CREATE TABLE mail_junk_allow(account TEXT NOT NULL,address TEXT NOT NULL,PRIMARY KEY(account,address)) WITHOUT ROWID;
CREATE TABLE mail_junk_training(account TEXT NOT NULL,local_id TEXT NOT NULL,verdict INTEGER NOT NULL CHECK(verdict IN(-1,1)),PRIMARY KEY(account,local_id)) WITHOUT ROWID;
CREATE TABLE mail_junk_features(account TEXT NOT NULL,local_id TEXT NOT NULL,term TEXT NOT NULL,
 PRIMARY KEY(account,local_id,term), FOREIGN KEY(account,local_id) REFERENCES mail_junk_training ON DELETE CASCADE) WITHOUT ROWID;
CREATE INDEX mail_junk_evidence ON mail_junk_features(account,term,local_id);
CREATE TABLE mail_junk_arrivals(account TEXT NOT NULL,folder TEXT NOT NULL,epoch INTEGER NOT NULL,uid INTEGER NOT NULL,
 PRIMARY KEY(account,folder,epoch,uid),FOREIGN KEY(account,folder,epoch,uid) REFERENCES imap_headers ON DELETE CASCADE) WITHOUT ROWID;
CREATE TABLE mail_junk_quarantine(action_id INTEGER PRIMARY KEY REFERENCES imap_actions ON DELETE CASCADE,
 account TEXT NOT NULL,local_id TEXT NOT NULL,subject TEXT NOT NULL,automatic INTEGER NOT NULL,
 original BLOB,expires INTEGER NOT NULL DEFAULT(unixepoch()+2592000));
CREATE INDEX mail_junk_recovery ON mail_junk_quarantine(account,expires,action_id);
