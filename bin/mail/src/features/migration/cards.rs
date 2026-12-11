//! Import into the shared local address book. A preview never opens the source for
//! writing. Its SHA-256 binds the reviewed rows to one revision of the source file.
mod csv_file;
#[cfg(test)]
mod tests;
mod vcard;

use super::{ContactKind, CsvMap, PreviewRow, Report, State};
use crate::{
    entities::contacts::{
        Book,
        import::{Candidate, Index, Match, Signature},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug)]
struct Item {
    row: PreviewRow,
    person: Option<Candidate>,
}

impl Item {
    fn issue(source: String, state: State, detail: impl Into<String>) -> Self {
        Self {
            row: PreviewRow {
                source,
                target: String::new(),
                state,
                detail: detail.into(),
            },
            person: None,
        }
    }
    fn contact(source: String, person: Result<Candidate>, unmapped: Vec<String>) -> Self {
        match person {
            Err(e) => Self::issue(source, State::Failed, e.to_string()),
            Ok(c) => {
                let detail = if unmapped.is_empty() {
                    String::new()
                } else {
                    format!("Unmapped fields: {}", unmapped.join(", "))
                };
                let target = format!("{} <{}>", c.signature.name, c.emails.join(", "));
                Self {
                    row: PreviewRow {
                        source,
                        target,
                        state: State::New,
                        detail,
                    },
                    person: Some(c),
                }
            }
        }
    }
    fn classify(&mut self, state: State, reason: &str) {
        self.row.state = state;
        self.row.detail = if self.row.detail.is_empty() {
            reason.to_owned()
        } else {
            format!("{reason}. {}", self.row.detail)
        };
    }
}

#[derive(Clone, Debug)]
pub(super) struct Plan {
    path: PathBuf,
    digest: [u8; 32],
    items: Vec<Item>,
}

struct Source<'a> {
    file: File,
    hash: Sha256,
    running: &'a dyn Fn() -> bool,
    cancelled: bool,
}
impl<'a> Source<'a> {
    fn open(path: &Path, running: &'a dyn Fn() -> bool) -> Result<Self> {
        let file =
            File::open(path).with_context(|| format!("Open contact source {}", path.display()))?;
        ensure!(file.metadata()?.is_file(), "Choose a contact file");
        Ok(Self {
            file,
            hash: Sha256::new(),
            running,
            cancelled: false,
        })
    }
}
impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !(self.running)() {
            self.cancelled = true;
            return Ok(0);
        }
        let n = self.file.read(buf)?;
        self.hash.update(&buf[..n]);
        Ok(n)
    }
}

// Rows sharing an address or UID but disagreeing about a person's details are
// ambiguous. Flag both sides, independent of source file order.
fn classify(items: &mut [Item], index: &Index, running: &dyn Fn() -> bool) -> Result<()> {
    let mut by_key = HashMap::<String, usize>::new();
    let mut signatures = HashMap::<Signature, usize>::new();
    let mut ambiguous = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        ensure!(running(), "Migration preview cancelled");
        let Some(person) = &item.person else { continue };
        let group = *signatures.entry(person.signature.clone()).or_insert(i);
        let keys = person
            .signature
            .addresses
            .iter()
            .map(|a| format!("email:{a}"))
            .chain(person.uid.iter().map(|uid| format!("uid:{uid}")));
        for key in keys {
            let owner = *by_key.entry(key).or_insert(group);
            if owner != group {
                ambiguous.extend([owner, group]);
            }
        }
    }
    for (i, item) in items.iter_mut().enumerate() {
        ensure!(running(), "Migration preview cancelled");
        let Some(person) = &item.person else { continue };
        let first = signatures[&person.signature];
        if ambiguous.contains(&first) {
            item.classify(
                State::Conflict,
                "Conflicting names or addresses share an email or UID in this source",
            );
        } else {
            match index.compare(person) {
                Match::Conflict => item.classify(
                    State::Conflict,
                    "An existing contact has a matching UID or an overlapping email with different details",
                ),
                _ if first != i => item.classify(State::Duplicate, "Repeated contact in this source"),
                Match::Existing => item.classify(State::Existing, "Already in the address book"),
                Match::New => (),
            }
        }
    }
    Ok(())
}

pub(super) fn preview(
    kind: ContactKind,
    source: &Path,
    csv: &CsvMap,
    running: &dyn Fn() -> bool,
) -> Result<(Plan, Vec<PreviewRow>)> {
    prepare(kind, source, csv, running, &data_dir()?)
}

fn prepare(
    kind: ContactKind,
    path: &Path,
    map: &CsvMap,
    running: &dyn Fn() -> bool,
    dir: &Path,
) -> Result<(Plan, Vec<PreviewRow>)> {
    let mut input = Source::open(path, running)?;
    let mut items = match kind {
        ContactKind::Vcard => vcard::parse(&mut input, running)?,
        ContactKind::Csv => csv_file::parse(&mut input, map, running)?,
    };
    // Consume any unparsed tail (e.g. a CSV with unsupported headers).
    io::copy(&mut input, &mut io::sink())?;
    ensure!(!input.cancelled && running(), "Migration preview cancelled");
    classify(&mut items, &Index::read(dir)?, running)?;
    let rows = items.iter().map(|i| i.row.clone()).collect();
    Ok((
        Plan {
            path: path.to_owned(),
            digest: input.hash.finalize().into(),
            items,
        },
        rows,
    ))
}

pub(super) fn apply(plan: &Plan, running: &dyn Fn() -> bool) -> Result<Report> {
    apply_to(plan, running, &data_dir()?)
}

fn apply_to(plan: &Plan, running: &dyn Fn() -> bool, dir: &Path) -> Result<Report> {
    let mut result = Report::default();
    let mut source = Source::open(&plan.path, running)?;
    io::copy(&mut source, &mut io::sink())?;
    if source.cancelled || !running() {
        result.cancelled = true;
        return Ok(result);
    }
    ensure!(
        <[u8; 32]>::from(source.hash.finalize()) == plan.digest,
        "The contact source changed after preview. Preview it again."
    );
    let mut db = None;
    for item in &plan.items {
        if !running() {
            result.cancelled = true;
            break;
        }
        let row = &item.row;
        match (&item.person, row.state) {
            (Some(c), state)
                if state == State::New
                    || (c.uid.is_some() && matches!(state, State::Existing | State::Duplicate)) =>
            {
                let book = match &mut db {
                    Some(db) => db,
                    None => db.insert(Book::open(dir)?),
                };
                match book.import_migrated(c, state == State::New) {
                    Ok(Match::New) => {
                        result.completed += 1;
                        if !row.detail.is_empty() {
                            result
                                .skipped
                                .push((row.source.clone(), row.detail.clone()));
                        }
                    }
                    Ok(Match::Existing) => {
                        let reason = if row.detail.is_empty() {
                            "Already imported".to_owned()
                        } else if state == State::New {
                            format!("Already imported. {}", row.detail)
                        } else {
                            row.detail.clone()
                        };
                        result.skipped.push((row.source.clone(), reason));
                    }
                    Ok(Match::Conflict) => result.failures.push((
                        row.source.clone(),
                        "The address book changed; an existing contact conflicts".into(),
                    )),
                    Err(e) => result.failures.push((row.source.clone(), format!("{e:#}"))),
                }
            }
            (_, State::Failed | State::Conflict) => result
                .failures
                .push((row.source.clone(), row.detail.clone())),
            _ => result
                .skipped
                .push((row.source.clone(), row.detail.clone())),
        }
    }
    Ok(result)
}
