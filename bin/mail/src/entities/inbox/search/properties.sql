CREATE TABLE mail_search_properties(
    id INTEGER PRIMARY KEY REFERENCES mail_search_keys(id) ON DELETE CASCADE,
    recipients TEXT NOT NULL, attachment INTEGER
);
UPDATE mail_search_keys SET indexed = 0 WHERE indexed = 1;
