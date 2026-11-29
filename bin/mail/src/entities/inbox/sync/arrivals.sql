-- Count ordinary unread arrivals after the durable INBOX cursor. Dedicated watched
-- notifications use their own cursor. Muting and watching apply to a whole thread.
WITH RECURSIVE newcomers(node,uid) AS (
    SELECT d.node,d.uid FROM conversation_documents d
    JOIN conversation_arrivals a ON (a.account,a.node,a.arrival)=(d.account,d.node,d.id)
    JOIN imap_effective_headers h ON (h.account,h.folder,h.uid_validity,h.uid)=(d.account,d.folder,d.epoch,d.uid)
    WHERE d.account=?1 AND d.folder=?2 AND d.epoch=?3 AND d.uid>?4 AND d.uid<=?5
      AND NOT EXISTS (SELECT 1 FROM json_each(h.flags) WHERE lower(value)=?6)
), members(origin,node) AS (
    SELECT node,node FROM newcomers
    UNION
    SELECT m.origin,e.parent FROM members m JOIN conversation_edges e ON e.account=?1 AND e.child=m.node
    UNION
    SELECT m.origin,e.child FROM members m JOIN conversation_edges e ON e.account=?1 AND e.parent=m.node
), choices AS (
    SELECT m.origin,o.enabled,ROW_NUMBER() OVER (PARTITION BY m.origin,o.property ORDER BY o.sequence DESC) AS recent
    FROM members m JOIN conversation_options o ON o.account=?1 AND o.node=m.node
    WHERE o.property IN ('muted','watched')
)
SELECT count(*),max(n.uid) FROM newcomers n
WHERE NOT EXISTS (SELECT 1 FROM choices WHERE origin=n.node AND recent=1 AND enabled)
