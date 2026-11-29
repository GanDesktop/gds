CREATE TABLE IF NOT EXISTS conversation_documents (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account TEXT NOT NULL, folder TEXT NOT NULL, epoch INTEGER NOT NULL, uid INTEGER NOT NULL,
    node TEXT, sender TEXT, subject TEXT, sent_at INTEGER, parent TEXT,
    UNIQUE(account,folder,epoch,uid),
    FOREIGN KEY(account,folder,epoch,uid) REFERENCES imap_headers(account,folder,uid_validity,uid) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS conversation_node ON conversation_documents(account,node);
CREATE INDEX IF NOT EXISTS conversation_pending ON conversation_documents(account,id) WHERE node IS NULL;
CREATE TABLE IF NOT EXISTS conversation_edges (
    document INTEGER NOT NULL REFERENCES conversation_documents(id) ON DELETE CASCADE,
    account TEXT NOT NULL, parent TEXT NOT NULL, child TEXT NOT NULL,
    PRIMARY KEY(document,parent,child)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS conversation_parents ON conversation_edges(account,child,parent);
CREATE INDEX IF NOT EXISTS conversation_children ON conversation_edges(account,parent,child);
CREATE TABLE IF NOT EXISTS conversation_arrivals (
    account TEXT NOT NULL, node TEXT NOT NULL, arrival INTEGER NOT NULL, PRIMARY KEY(account,node)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS conversation_options (
    sequence INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, node TEXT NOT NULL,
    property TEXT NOT NULL, enabled INTEGER NOT NULL, UNIQUE(account,node,property)
);
CREATE TABLE IF NOT EXISTS conversation_visits (
    account TEXT NOT NULL, node TEXT NOT NULL, latest INTEGER NOT NULL, PRIMARY KEY(account,node)
) WITHOUT ROWID;
CREATE TRIGGER IF NOT EXISTS conversation_header_new AFTER INSERT ON imap_headers BEGIN
    INSERT OR IGNORE INTO conversation_documents(account,folder,epoch,uid) VALUES(new.account,new.folder,new.uid_validity,new.uid);
END;
CREATE TRIGGER IF NOT EXISTS conversation_header_change AFTER UPDATE OF header ON imap_headers
WHEN new.header != old.header BEGIN
    UPDATE conversation_documents SET node=NULL WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
CREATE TRIGGER IF NOT EXISTS conversation_body_arrival AFTER INSERT ON imap_messages BEGIN
    UPDATE conversation_documents SET node=NULL WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
CREATE TRIGGER IF NOT EXISTS conversation_body_update AFTER UPDATE OF raw ON imap_messages WHEN new.raw != old.raw BEGIN
    UPDATE conversation_documents SET node=NULL WHERE account=new.account AND folder=new.folder AND epoch=new.uid_validity AND uid=new.uid;
END;
INSERT OR IGNORE INTO conversation_documents(account,folder,epoch,uid)
SELECT account,folder,uid_validity,uid FROM imap_headers;
CREATE TABLE IF NOT EXISTS conversation_notification_cursor (
    account TEXT PRIMARY KEY, epoch INTEGER NOT NULL, last_uid INTEGER NOT NULL
) WITHOUT ROWID;
