-- A remote mailbox location has its own membership in a local letter. Confirmed
-- COPYUID and RENAME can link locations; Message-ID is never an identity key.
CREATE TABLE imap_memberships(
    account TEXT NOT NULL, folder TEXT NOT NULL, uid_validity INTEGER NOT NULL, uid INTEGER NOT NULL,
    local_id TEXT NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    PRIMARY KEY(account,folder,uid_validity,uid),
    FOREIGN KEY(account,folder,uid_validity,uid) REFERENCES imap_headers ON DELETE CASCADE
) WITHOUT ROWID;
CREATE INDEX imap_local_letters ON imap_memberships(account,local_id);
INSERT INTO imap_memberships(account,folder,uid_validity,uid)
    SELECT account,folder,uid_validity,uid FROM imap_headers;
-- Earlier releases retained confirmed server-assigned source/destination UIDs.
-- Reconnect surviving members even if an intervening moved copy no longer exists.
WITH RECURSIVE evidence(src,dst) AS MATERIALIZED (
    SELECT json_array(account,folder,epoch,uid),json_array(account,target,target_epoch,target_uid)
    FROM imap_actions WHERE state='applied' AND kind IN ('move','copy','trash','restore')
    AND target IS NOT NULL AND target_epoch IS NOT NULL AND target_uid IS NOT NULL
), links(src,dst) AS (SELECT src,dst FROM evidence UNION SELECT dst,src FROM evidence),
live(node,local_id) AS MATERIALIZED (
    SELECT k.src,m.local_id FROM (SELECT DISTINCT src FROM links) k JOIN imap_memberships m
    ON (m.account,m.folder,m.uid_validity,m.uid)=(json_extract(k.src,'$[0]'),
       json_extract(k.src,'$[1]'),json_extract(k.src,'$[2]'),json_extract(k.src,'$[3]'))
), walk(original,node) AS (
    SELECT local_id,node FROM live UNION SELECT walk.original,links.dst FROM walk JOIN links ON links.src=walk.node
), resolved(original,shared) AS (
    SELECT original,min(live.local_id) FROM walk JOIN live USING(node) GROUP BY original
)
UPDATE imap_memberships AS m SET local_id=resolved.shared FROM resolved
WHERE m.local_id=resolved.original AND m.local_id<>resolved.shared;
CREATE TRIGGER imap_assign_local_id AFTER INSERT ON imap_headers BEGIN
    INSERT INTO imap_memberships(account,folder,uid_validity,uid)
        VALUES(new.account,new.folder,new.uid_validity,new.uid)
        ON CONFLICT(account,folder,uid_validity,uid) DO NOTHING;
END;
