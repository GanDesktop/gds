-- A SEARCH can discover an old UID below a gap in the locally paged history.
-- Keep these summaries readable without advancing the ordinary sync cursor.
CREATE TABLE imap_search_sparse (
    account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, uid INTEGER NOT NULL,
    PRIMARY KEY(account,folder,uid_validity,uid),
    FOREIGN KEY(account,folder,uid_validity,uid)
        REFERENCES imap_headers(account,folder,uid_validity,uid) ON DELETE CASCADE
) WITHOUT ROWID;
