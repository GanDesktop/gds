CREATE TABLE IF NOT EXISTS dav_books (
    id TEXT PRIMARY KEY, owner TEXT NOT NULL, label TEXT NOT NULL,
    url TEXT NOT NULL, login TEXT NOT NULL, blocked INTEGER NOT NULL DEFAULT 0,
    UNIQUE(owner,url,login)
);
CREATE TABLE IF NOT EXISTS dav_cards (
    book TEXT NOT NULL REFERENCES dav_books(id) ON DELETE CASCADE, href TEXT NOT NULL,
    uid TEXT NOT NULL, revision INTEGER NOT NULL, server TEXT, pending TEXT,
    conflict INTEGER NOT NULL DEFAULT 0, PRIMARY KEY(book,href)
);

CREATE TABLE IF NOT EXISTS dav_originals (
    book TEXT NOT NULL, href TEXT NOT NULL, server TEXT NOT NULL,
    PRIMARY KEY(book,href),
    FOREIGN KEY(book,href) REFERENCES dav_cards(book,href) ON DELETE CASCADE
);
CREATE TRIGGER IF NOT EXISTS dav_remember_original AFTER UPDATE OF pending ON dav_cards
WHEN OLD.pending IS NULL AND NEW.pending IS NOT NULL AND OLD.server IS NOT NULL
BEGIN
    INSERT INTO dav_originals(book,href,server) VALUES(NEW.book,NEW.href,OLD.server);
END;
CREATE TRIGGER IF NOT EXISTS dav_release_original AFTER UPDATE OF pending ON dav_cards
WHEN NEW.pending IS NULL
BEGIN
    DELETE FROM dav_originals WHERE book=NEW.book AND href=NEW.href;
END;


-- A restored book retains its public ID and local edits but must not reuse the old device's keyring item.
CREATE TABLE IF NOT EXISTS dav_credential_slots(
    book TEXT PRIMARY KEY REFERENCES dav_books(id) ON DELETE CASCADE, slot TEXT NOT NULL
);
