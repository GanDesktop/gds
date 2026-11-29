//! Read selected mail stores as data. Each message is checked against the preview before commit.
mod folders;
mod profile;
mod source;
#[cfg(test)]
mod tests;

use super::{MailKind, PreviewRow, Report, State};
use crate::{
    entities::archive::mbox::Records,
    entities::{
        accounts::{Profile, Profiles},
        archive::{Archive, eml_headers, stream},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use mailparse::MailHeaderMap;
use source::{Stamp, regular, stamp};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek},
    path::{Path, PathBuf},
};
use uuid::Uuid;

#[derive(Clone, Debug)]
struct Destination {
    id: String,
    name: String,
    existing: bool,
}
#[derive(Clone, Debug)]
struct Record {
    file: PathBuf,
    offset: Option<u64>,
    stamp: Stamp,
    source: String,
}
#[derive(Clone, Debug)]
struct Message {
    record: Record,
    folder: String,
    hash: String,
}
#[derive(Clone, Debug)]
pub(super) struct Plan {
    root: PathBuf,
    prefs: Option<[u8; 32]>,
    destinations: Vec<Destination>,
    messages: Vec<Message>,
    profiles: Vec<Profile>,
    notes: Vec<PreviewRow>,
}
struct Scan<'a> {
    data: &'a Path,
    plan: Plan,
    rows: Vec<PreviewRow>,
    existing: HashMap<String, String>,
    db: Option<Archive>,
    destinations: HashMap<String, String>,
    seen: HashSet<(String, String)>,
    running: &'a dyn Fn() -> bool,
}
impl Scan<'_> {
    fn note(
        &mut self,
        from: impl Into<String>,
        target: &str,
        state: State,
        detail: impl Into<String>,
    ) {
        let row = PreviewRow {
            source: from.into(),
            target: target.into(),
            state,
            detail: detail.into(),
        };
        self.plan.notes.push(row.clone());
        self.rows.push(row);
    }
    fn folder(&mut self, source: &str, name: &str) -> String {
        if let Some(id) = self.destinations.get(name) {
            return id.clone();
        }
        let existing = self.existing.get(name);
        let id = existing
            .cloned()
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        self.rows.push(PreviewRow {
            source: source.into(),
            target: name.into(),
            state: if existing.is_some() {
                State::Existing
            } else {
                State::New
            },
            detail: String::new(),
        });
        self.destinations.insert(name.into(), id.clone());
        self.plan.destinations.push(Destination {
            id: id.clone(),
            name: name.into(),
            existing: existing.is_some(),
        });
        id
    }
    fn message(
        &mut self,
        record: Record,
        target: &str,
        raw: &mut File,
        thunderbird: bool,
    ) -> Result<()> {
        let source = &record.source;
        let mut prefix = Vec::new();
        raw.take(128 * 1024).read_to_end(&mut prefix)?;
        let headers = eml_headers(&prefix)?;
        if thunderbird {
            let flags = |name| {
                headers
                    .get_first_value(name)
                    .and_then(|s| u32::from_str_radix(s.trim(), 16).ok())
                    .unwrap_or_default()
            };
            if flags("X-Mozilla-Status") & 0x408 != 0 || flags("X-Mozilla-Status2") & 0x20_0000 != 0
            {
                self.note(
                    source,
                    target,
                    State::Unsupported,
                    "Expunged, marked deleted, or partially downloaded Thunderbird message",
                );
                return Ok(());
            }
        }
        raw.rewind()?;
        let (_, hash) = stream(raw, std::io::sink(), &self.running)?;
        let folder = self.folder(source, target);
        let duplicate = !self.seen.insert((folder.clone(), hash.clone()))
            || self
                .db
                .as_ref()
                .map(|db| db.contains_hash(&folder, &hash))
                .transpose()?
                .unwrap_or(false);
        if duplicate {
            self.note(
                source,
                target,
                State::Duplicate,
                "Identical message already in this folder",
            );
            return Ok(());
        }
        self.rows.push(PreviewRow {
            source: source.clone(),
            target: target.into(),
            state: State::New,
            detail: headers.get_first_value("Subject").unwrap_or_default(),
        });
        self.plan.messages.push(Message {
            record,
            folder,
            hash,
        });
        Ok(())
    }
}

pub(super) fn preview(
    kind: MailKind,
    source: &Path,
    prefix: &str,
    running: &dyn Fn() -> bool,
) -> Result<(Plan, Vec<PreviewRow>)> {
    prepare(kind, source, prefix, running, &data_dir()?)
}
fn prepare(
    kind: MailKind,
    source: &Path,
    prefix: &str,
    running: &dyn Fn() -> bool,
    data: &Path,
) -> Result<(Plan, Vec<PreviewRow>)> {
    let src = source
        .canonicalize()
        .context("Choose a mail store directory")?;
    ensure!(src.is_dir(), "Choose a directory");
    ensure!(
        !prefix.chars().any(char::is_control),
        "Enter a local destination name"
    );
    let db = Archive::inspect(&data.join("local-mail.sqlite3"))?;
    let folders = db
        .as_ref()
        .map(Archive::folders)
        .transpose()?
        .unwrap_or_default();
    let prefix = match prefix.trim() {
        "" => match kind {
            MailKind::Maildir => "Maildir",
            MailKind::Thunderbird => "Thunderbird",
        },
        v => v,
    };
    ensure!(
        Uuid::parse_str(prefix).is_err()
            || folders.iter().any(|f| f.id == prefix || f.name == prefix),
        "Destination folder UUID is unknown"
    );
    let target = folders
        .iter()
        .find(|f| f.id == prefix)
        .map(|f| f.name.clone())
        .unwrap_or_else(|| prefix.trim().to_owned());
    let existing = folders.into_iter().map(|f| (f.name, f.id)).collect();
    let mut scan = Scan {
        data,
        plan: Plan {
            root: src,
            prefs: None,
            destinations: Vec::new(),
            messages: Vec::new(),
            profiles: Vec::new(),
            notes: Vec::new(),
        },
        rows: Vec::new(),
        existing,
        db,
        destinations: HashMap::new(),
        seen: HashSet::new(),
        running,
    };
    match kind {
        MailKind::Maildir => folders::maildir(&mut scan, Path::new(""), &target, false)?,
        MailKind::Thunderbird => profile::scan(&mut scan, &target)?,
    }
    ensure!(running(), "Preview cancelled");
    Ok((scan.plan, scan.rows))
}

impl Message {
    fn import(&self, plan: &Plan, db: &mut Archive, running: &dyn Fn() -> bool) -> Result<bool> {
        let mut file = regular(&plan.root, &self.record.file)?;
        ensure!(
            stamp(&file)? == self.record.stamp,
            "Mailbox file changed since preview"
        );
        let result = if let Some(offset) = self.record.offset {
            let (mut record, _) = Records::thunderbird(file, offset)?
                .next(&running)?
                .context("Missing mbox record")?;
            db.put_expected(
                &self.folder,
                record.as_file_mut(),
                &self.record.source,
                None,
                Some(&self.hash),
                &running,
            )?
        } else {
            db.put_expected(
                &self.folder,
                &mut file,
                &self.record.source,
                None,
                Some(&self.hash),
                &running,
            )?
        };
        Ok(!result.duplicate)
    }
}

pub(super) fn apply(plan: &Plan, running: &dyn Fn() -> bool) -> Result<Report> {
    apply_to(plan, running, &data_dir()?)
}
fn apply_to(plan: &Plan, running: &dyn Fn() -> bool, data: &Path) -> Result<Report> {
    let mut report = Report::default();
    for note in &plan.notes {
        let entry = (note.source.clone(), note.detail.clone());
        match note.state {
            State::Conflict | State::Failed => report.failures.push(entry),
            _ => report.skipped.push(entry),
        }
    }
    if !running() {
        report.cancelled = true;
        return Ok(report);
    }
    let mut db = if plan.destinations.is_empty() {
        None
    } else {
        Some(Archive::open(&data.join("local-mail.sqlite3"))?)
    };
    let mut unavailable = HashSet::new();
    for dest in &plan.destinations {
        if !running() {
            report.cancelled = true;
            return Ok(report);
        }
        if let Some(db) = db.as_ref()
            && let Err(error) = db.migration_folder(&dest.id, &dest.name, dest.existing)
        {
            unavailable.insert(dest.id.clone());
            report.failures.push((dest.name.clone(), error.to_string()));
        }
    }
    for message in &plan.messages {
        if !running() {
            break;
        }
        if unavailable.contains(&message.folder) {
            report.failures.push((
                message.record.source.clone(),
                "Destination folder unavailable".into(),
            ));
            continue;
        }
        let result = message.import(plan, db.as_mut().context("Missing local archive")?, running);
        if !running() && result.is_err() {
            break;
        }
        match result {
            Ok(true) => report.completed += 1,
            Ok(false) => report
                .skipped
                .push((message.record.source.clone(), "Already imported".into())),
            Err(e) => report
                .failures
                .push((message.record.source.clone(), format!("{e:#}"))),
        }
    }
    let prefs_unchanged = plan.profiles.is_empty()
        || profile::load_prefs(&plan.root).is_ok_and(|(_, hash)| Some(hash) == plan.prefs);
    for profile in &plan.profiles {
        if !running() {
            break;
        }
        if !prefs_unchanged {
            report.failures.push((
                profile.settings.name.clone(),
                "Profile settings changed since preview".into(),
            ));
            continue;
        }
        match Profiles::open(data).and_then(|mut profiles| profiles.import_disabled(profile)) {
            Ok(true) => report.completed += 1,
            Ok(false) => report.skipped.push((
                profile.settings.name.clone(),
                "Account already imported".into(),
            )),
            Err(e) => report
                .failures
                .push((profile.settings.name.clone(), format!("{e:#}"))),
        }
    }
    report.cancelled = !running();
    Ok(report)
}
