ALTER TABLE imap_folders ADD COLUMN synced_through_uid INTEGER;
UPDATE imap_folders SET synced_through_uid = CASE WHEN server_count=0 THEN 0
    ELSE (SELECT max(h.uid) FROM imap_headers h WHERE h.account=imap_folders.account AND h.folder=imap_folders.folder)
END;
