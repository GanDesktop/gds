-- Derived ordering keys only. Their absence marks a header for lazy decoding.
CREATE TABLE imap_list_entries (
    id INTEGER PRIMARY KEY,
    account TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL, uid INTEGER NOT NULL,
    list_subject TEXT, list_sender TEXT, list_date INTEGER,
    UNIQUE(account,folder,epoch,uid),
    FOREIGN KEY(account,folder,epoch,uid) REFERENCES imap_headers ON DELETE CASCADE
);
CREATE INDEX imap_list_subject ON imap_list_entries(account,folder,epoch,list_subject,uid);
CREATE INDEX imap_list_sender ON imap_list_entries(account,folder,epoch,list_sender,uid);
CREATE INDEX imap_list_date ON imap_list_entries(account,folder,epoch,list_date,uid);
CREATE INDEX imap_list_pending ON imap_list_entries(account,folder,epoch,uid) WHERE list_subject IS NULL;

INSERT INTO imap_list_entries(account,folder,epoch,uid)
    SELECT account,folder,uid_validity,uid FROM imap_headers;
CREATE TRIGGER imap_list_new AFTER INSERT ON imap_headers BEGIN
    INSERT INTO imap_list_entries(account,folder,epoch,uid)
        VALUES(new.account,new.folder,new.uid_validity,new.uid);
END;
CREATE TRIGGER imap_list_changed AFTER UPDATE OF header ON imap_headers
WHEN new.header != old.header BEGIN
    UPDATE imap_list_entries SET list_subject=NULL,list_sender=NULL,list_date=NULL
        WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
-- An upgraded v1 cache can have its only copy of the headers in the full MIME.
CREATE TRIGGER imap_list_body_changed AFTER UPDATE OF raw ON imap_messages
WHEN EXISTS (SELECT 1 FROM imap_headers h WHERE h.account=new.account AND h.folder=new.folder
    AND h.uid_validity=new.uid_validity AND h.uid=new.uid AND length(h.header)=0) BEGIN
    UPDATE imap_list_entries SET list_subject=NULL,list_sender=NULL,list_date=NULL
        WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
CREATE TRIGGER imap_list_body_new AFTER INSERT ON imap_messages
WHEN EXISTS (SELECT 1 FROM imap_headers h WHERE h.account=new.account AND h.folder=new.folder
    AND h.uid_validity=new.uid_validity AND h.uid=new.uid AND length(h.header)=0) BEGIN
    UPDATE imap_list_entries SET list_subject=NULL,list_sender=NULL,list_date=NULL
        WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
