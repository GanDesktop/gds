CREATE TABLE folders(id TEXT PRIMARY KEY NOT NULL, name TEXT UNIQUE NOT NULL);
CREATE TABLE objects(hash TEXT NOT NULL UNIQUE, raw BLOB NOT NULL, size INTEGER NOT NULL CHECK(size=length(raw)), sender TEXT NOT NULL, subject TEXT NOT NULL, date TEXT NOT NULL);
CREATE TABLE letters(id TEXT UNIQUE NOT NULL, folder TEXT NOT NULL REFERENCES folders(id),
    hash TEXT NOT NULL REFERENCES objects(hash), source TEXT NOT NULL, remote TEXT,
    UNIQUE(folder,remote));
CREATE INDEX folder_letters ON letters(folder);
CREATE INDEX folder_content ON letters(folder,hash);
CREATE TABLE imports(folder TEXT NOT NULL REFERENCES folders(id), path BLOB NOT NULL,
    fingerprint TEXT NOT NULL, offset INTEGER NOT NULL, ordinal INTEGER NOT NULL,
    PRIMARY KEY(folder,path));
PRAGMA application_id=1195658561;
PRAGMA user_version=1;
