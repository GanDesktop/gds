ALTER TABLE imap_mailboxes ADD COLUMN gmail_all_mail INTEGER NOT NULL DEFAULT 0;
ALTER TABLE imap_actions ADD COLUMN gmail_msgid TEXT;
ALTER TABLE imap_actions ADD COLUMN gmail_verify_only INTEGER NOT NULL DEFAULT 0;
