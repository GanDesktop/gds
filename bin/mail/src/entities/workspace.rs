//! Local presentation preferences. Each update merges just the requested field while
//! holding SQLite's write lock, so two windows cannot undo unrelated choices.
pub(crate) mod display;
use super::inbox::listing::Order;
use anyhow::{Result, ensure};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::{path::Path, time::Duration};

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Mode {
    #[default]
    Original,
    Simple,
    Text,
    Passages,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Timing {
    #[default]
    Manual,
    Immediate,
    Delayed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Layout {
    /// None follows the window size. Previously saved boolean choices remain explicit.
    pub split: Option<bool>,
    pub background: bool,
    pub pane: u16,
    pub subject: u16,
    pub date: u16,
    pub mode: Mode,
    pub zoom: u16,
    pub timing: Timing,
    pub seconds: u16,
    pub remote_images: bool,
    pub dark_paper_sheet: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            split: None,
            background: false,
            pane: 36,
            subject: 67,
            date: 120,
            mode: Mode::Original,
            zoom: 100,
            timing: Timing::Manual,
            seconds: 5,
            remote_images: true,
            dark_paper_sheet: true,
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Change {
    Split(Option<bool>),
    Background(bool),
    Pane(u16),
    Subject(u16),
    Date(u16),
    Mode(Mode),
    Zoom(u16),
    Timing(Timing),
    Seconds(u16),
    RemoteImages(bool),
    DarkPaperSheet(bool),
}
impl Layout {
    fn change(&mut self, c: Change) -> Result<()> {
        match c {
            Change::Split(v) => self.split = v,
            Change::Background(v) => self.background = v,
            Change::Pane(v) => {
                ensure!((32..=56).contains(&v), "Invalid reading pane size");
                self.pane = v;
            }
            Change::Subject(v) => {
                ensure!((30..=85).contains(&v), "Invalid subject column width");
                self.subject = v;
            }
            Change::Date(v) => {
                ensure!((80..=200).contains(&v), "Invalid date column width");
                self.date = v;
            }
            Change::Mode(v) => self.mode = v,
            Change::Zoom(v) => {
                ensure!((50..=300).contains(&v), "Invalid reading zoom");
                self.zoom = v;
            }
            Change::Timing(v) => self.timing = v,
            Change::Seconds(v) => {
                ensure!(
                    (1..=300).contains(&v),
                    "Choose a delay from 1 to 300 seconds"
                );
                self.seconds = v;
            }
            Change::RemoteImages(v) => self.remote_images = v,
            Change::DarkPaperSheet(v) => self.dark_paper_sheet = v,
        }
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Notices {
    pub arrivals: bool,
    pub watched: bool,
    pub reminders: bool,
}
impl Default for Notices {
    fn default() -> Self {
        Self {
            arrivals: true,
            watched: true,
            reminders: true,
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Notice {
    Arrivals,
    Watched,
    Reminders,
}
impl Notices {
    pub(crate) fn allows(self, kind: Notice) -> bool {
        match kind {
            Notice::Arrivals => self.arrivals,
            Notice::Watched => self.watched,
            Notice::Reminders => self.reminders,
        }
    }
    fn set(&mut self, kind: Notice, value: bool) {
        match kind {
            Notice::Arrivals => self.arrivals = value,
            Notice::Watched => self.watched = value,
            Notice::Reminders => self.reminders = value,
        }
    }
}

pub(crate) struct Store(Connection);
impl Store {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        let db = Connection::open(dir.join("workspace.sqlite3"))?;
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS workspace_preferences(account TEXT NOT NULL,folder TEXT NOT NULL,kind TEXT NOT NULL,value TEXT NOT NULL,PRIMARY KEY(account,folder,kind)) WITHOUT ROWID")?;
        Ok(Self(db))
    }
    fn get<T: DeserializeOwned + Default>(
        db: &Connection,
        account: &str,
        folder: &str,
        kind: &str,
    ) -> Result<T> {
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM workspace_preferences WHERE account=? AND folder=? AND kind=?",
                params![account, folder, kind],
                |r| r.get(0),
            )
            .optional()?;
        Ok(match raw {
            Some(v) => serde_json::from_str(&v)?,
            None => T::default(),
        })
    }
    fn change<T: DeserializeOwned + Serialize + Default>(
        &mut self,
        account: &str,
        folder: &str,
        kind: &str,
        edit: impl FnOnce(&mut T) -> Result<()>,
    ) -> Result<T> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut v = Self::get(&tx, account, folder, kind)?;
        edit(&mut v)?;
        tx.execute("INSERT INTO workspace_preferences VALUES(?,?,?,?) ON CONFLICT(account,folder,kind) DO UPDATE SET value=excluded.value",params![account,folder,kind,serde_json::to_string(&v)?])?;
        tx.commit()?;
        Ok(v)
    }
    pub(crate) fn layout(&self) -> Result<Layout> {
        Self::get(&self.0, "", "", "layout")
    }
    pub(crate) fn update(&mut self, c: Change) -> Result<Layout> {
        self.change("", "", "layout", |v: &mut Layout| v.change(c))
    }
    pub(crate) fn notices(&self, key: &str) -> Result<Notices> {
        Self::get(&self.0, key, "", "notices")
    }
    pub(crate) fn set_notice(&mut self, key: &str, kind: Notice, on: bool) -> Result<Notices> {
        ensure!(!key.is_empty(), "Select an incoming account");
        self.change(key, "", "notices", |v: &mut Notices| {
            v.set(kind, on);
            Ok(())
        })
    }
    pub(crate) fn clear_account(&self, account: &str) -> Result<()> {
        ensure!(!account.is_empty(), "Missing account to remove");
        self.0.execute(
            "DELETE FROM workspace_preferences WHERE account=?",
            [account],
        )?;
        Ok(())
    }
    pub(crate) fn order(&self, account: &str, folder: &str) -> Result<Order> {
        Self::get(&self.0, account, folder, "sort")
    }
    pub(crate) fn set_order(&mut self, account: &str, folder: &str, order: Order) -> Result<()> {
        self.change(account, folder, "sort", |v| {
            *v = order;
            Ok(())
        })?;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::inbox::listing::Column;
    #[test]
    fn separate_windows_merge_fields_and_scope_choices() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut a = Store::open(dir.path())?;
        let mut b = Store::open(dir.path())?;
        a.update(Change::Split(Some(true)))?;
        b.update(Change::Mode(Mode::Text))?;
        a.update(Change::Subject(75))?;
        b.update(Change::Seconds(2))?;
        assert!(a.layout()?.remote_images);
        a.update(Change::RemoteImages(false))?;
        assert!(b.update(Change::Seconds(0)).is_err());
        b.set_notice("personal", Notice::Reminders, false)?;
        a.set_notice("personal", Notice::Arrivals, false)?;
        let sort = Order::default().choose(Column::Subject);
        a.set_order("work", "INBOX", sort)?;
        drop(a);
        drop(b);
        let s = Store::open(dir.path())?;
        assert_eq!(
            s.layout()?,
            Layout {
                split: Some(true),
                mode: Mode::Text,
                subject: 75,
                seconds: 2,
                remote_images: false,
                ..Default::default()
            }
        );
        assert!(s.notices("work")?.arrivals);
        assert_eq!(
            s.notices("personal")?,
            Notices {
                arrivals: false,
                watched: true,
                reminders: false
            }
        );
        assert_eq!(s.order("work", "INBOX")?, sort);
        assert_eq!(s.order("work", "Other")?, Order::default());
        assert_eq!(s.order("personal", "INBOX")?, Order::default());
        s.clear_account("personal")?;
        assert_eq!(s.notices("personal")?, Notices::default());
        assert_eq!(s.order("work", "INBOX")?, sort);
        assert_eq!(s.layout()?.subject, 75);
        Ok(())
    }
}
