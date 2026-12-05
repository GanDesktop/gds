//! Cache gaps for the complete account/folder scope, before applying text or field filters.
use super::{Scope, Store};
use anyhow::Result;
use rusqlite::named_params;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(crate) struct Coverage {
    pub headers_only: i64,
    pub missing_headers: i64,
    pub unvisited_folders: i64,
}

impl Store {
    pub(crate) fn search_coverage(&self, scope: &Scope) -> Result<Coverage> {
        let accounts = scope
            .accounts
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;
        let values = named_params! {":accounts":accounts, ":folder":scope.folder};
        Ok(self.db.query_row(
            "WITH folders AS (
                SELECT f.server_count,
                    (SELECT count(*) FROM imap_headers h WHERE (h.account,h.folder,h.uid_validity)=(f.account,f.folder,f.uid_validity)) AS headers,
                    (SELECT count(*) FROM imap_messages m WHERE (m.account,m.folder,m.uid_validity)=(f.account,f.folder,f.uid_validity)) AS bodies
                FROM imap_folders f
                WHERE (:accounts IS NULL OR f.account IN (SELECT value FROM json_each(:accounts))) AND (:folder IS NULL OR f.folder=:folder)
            )
            SELECT coalesce(sum(max(headers-bodies,0)),0), coalesce(sum(max(server_count-headers,0)),0),
                (SELECT count(*) FROM imap_mailboxes m WHERE m.selectable
                    AND (:accounts IS NULL OR m.account IN (SELECT value FROM json_each(:accounts))) AND (:folder IS NULL OR m.folder=:folder)
                    AND NOT EXISTS (SELECT 1 FROM imap_folders f WHERE f.account=m.account AND f.folder=m.folder))
            FROM folders", values,|r|Ok(Coverage {headers_only:r.get(0)?,missing_headers:r.get(1)?,unvisited_folders:r.get(2)?}),
        )?)
    }
}
