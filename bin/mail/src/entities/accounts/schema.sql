CREATE TABLE IF NOT EXISTS profiles (
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL CHECK(revision > 0),
    enabled INTEGER NOT NULL CHECK(enabled IN (0,1)),
    settings TEXT NOT NULL,
    credential TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS selected (
    slot INTEGER PRIMARY KEY CHECK(slot = 1),
    profile TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE
);
PRAGMA user_version = 1;
CREATE TABLE IF NOT EXISTS retired_credentials (
    id TEXT PRIMARY KEY,
    profile TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS account_storage (
    profile TEXT NOT NULL,
    incoming TEXT NOT NULL,
    sender TEXT NOT NULL,
    PRIMARY KEY(profile,incoming,sender)
);
