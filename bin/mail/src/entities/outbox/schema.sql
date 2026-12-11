CREATE TABLE IF NOT EXISTS messages (
    id TEXT PRIMARY KEY,
    account TEXT NOT NULL,
    archive_account TEXT,
    source TEXT,
    subject TEXT NOT NULL,
    message_id TEXT NOT NULL,
    sender TEXT NOT NULL,
    mime BLOB NOT NULL,
    created INTEGER NOT NULL DEFAULT (unixepoch()),
    delivery TEXT NOT NULL DEFAULT 'queued',
    archive TEXT NOT NULL DEFAULT 'waiting',
    policy TEXT NOT NULL,
    folder TEXT,
    detail TEXT NOT NULL DEFAULT '',
    archive_detail TEXT NOT NULL DEFAULT '',
    UNIQUE(account, source)
);
CREATE TABLE IF NOT EXISTS restore_holds (
    item TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS cloud_links(item TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE, seals TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS outbox_account ON messages(account, created DESC);
CREATE TABLE IF NOT EXISTS recipients (
    item TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    seq INTEGER NOT NULL,
    address TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    code INTEGER,
    PRIMARY KEY(item, address)
);
CREATE TABLE IF NOT EXISTS attempts (
    item TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    id INTEGER PRIMARY KEY,
    started INTEGER NOT NULL DEFAULT (unixepoch()),
    operation TEXT NOT NULL,
    result TEXT NOT NULL,
    detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS attempts_item_operation ON attempts(item, operation);
CREATE TABLE IF NOT EXISTS gmail_receipts (
    attempt INTEGER PRIMARY KEY REFERENCES attempts(id) ON DELETE CASCADE,
    resource_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS attempt_recipients (
    attempt INTEGER NOT NULL REFERENCES attempts(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    state TEXT NOT NULL,
    code INTEGER,
    PRIMARY KEY(attempt, address)
);
-- Retain each original RCPT reply independently of DATA's final disposition.
CREATE TABLE IF NOT EXISTS envelope_replies (
    attempt INTEGER NOT NULL REFERENCES attempts(id) ON DELETE CASCADE,
    address TEXT NOT NULL,
    state TEXT NOT NULL,
    code INTEGER NOT NULL,
    PRIMARY KEY(attempt,address)
);

-- Decisions and their immutable SMTP snapshot are committed together.
CREATE TABLE IF NOT EXISTS receipt_decisions (
    fingerprint TEXT PRIMARY KEY,
    item TEXT REFERENCES messages(id)
);

CREATE TABLE IF NOT EXISTS send_plans (
    item TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    kind TEXT NOT NULL CHECK(kind IN ('scheduled','grace')),
    due INTEGER NOT NULL,
    wall TEXT NOT NULL,
    zone TEXT NOT NULL,
    released INTEGER,
    reason TEXT,
    next_try INTEGER NOT NULL DEFAULT 0
);

-- Keep the user's calendar decision and its immutable iTIP reply in the same transaction.
CREATE TABLE IF NOT EXISTS meeting_events (
    owner TEXT NOT NULL, uid TEXT NOT NULL, recurrence TEXT NOT NULL,
    target TEXT NOT NULL, event_json TEXT NOT NULL, attendee TEXT NOT NULL,
    response TEXT NOT NULL, item TEXT REFERENCES messages(id),
    PRIMARY KEY(owner, uid, recurrence)
);
