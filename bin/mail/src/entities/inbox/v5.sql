CREATE TABLE imap_actions (
    id INTEGER PRIMARY KEY AUTOINCREMENT, account TEXT NOT NULL, folder TEXT NOT NULL,
    epoch INTEGER NOT NULL, uid INTEGER NOT NULL, kind TEXT NOT NULL, desired INTEGER,
    target TEXT, target_epoch INTEGER, target_uid INTEGER,
    state TEXT NOT NULL, detail TEXT NOT NULL DEFAULT ''
);
CREATE INDEX imap_action_queue ON imap_actions(account,state,id);
CREATE INDEX imap_action_flags ON imap_actions(account,folder,epoch,uid,kind,id DESC) WHERE state IN ('pending','dispatching');
CREATE INDEX imap_trash_origin ON imap_actions(account,target,target_epoch,target_uid) WHERE kind='trash' AND state='applied';
CREATE VIEW imap_flag_overrides AS
SELECT h.*,
    (SELECT a.desired FROM imap_actions a WHERE (a.account,a.folder,a.epoch,a.uid)=(h.account,h.folder,h.uid_validity,h.uid)
      AND kind='seen' AND state IN ('pending','dispatching') ORDER BY id DESC LIMIT 1) AS wanted_seen,
    (SELECT a.desired FROM imap_actions a WHERE (a.account,a.folder,a.epoch,a.uid)=(h.account,h.folder,h.uid_validity,h.uid)
      AND kind='star' AND state IN ('pending','dispatching') ORDER BY id DESC LIMIT 1) AS wanted_star
FROM imap_headers h;
CREATE VIEW imap_effective_headers AS
SELECT h.account,h.folder,h.uid_validity,h.uid,h.header,h.size,
    CASE WHEN wanted_seen IS NULL AND wanted_star IS NULL THEN h.flags ELSE
      (SELECT json_group_array(value) FROM (
        SELECT value FROM json_each(h.flags) WHERE
          (h.wanted_seen IS NULL OR lower(value)<>'\seen') AND (h.wanted_star IS NULL OR lower(value)<>'\flagged')
        UNION ALL SELECT '\Seen' WHERE h.wanted_seen=1
        UNION ALL SELECT '\Flagged' WHERE h.wanted_star=1
      ))
    END AS flags
FROM imap_flag_overrides h;
