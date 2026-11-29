use super::{Record, Records, Scan, State, regular, stamp};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    fs::{self, DirEntry},
    io::{BufRead, BufReader, Read, Seek},
    path::{Path, PathBuf},
};

fn entries(scan: &Scan<'_>, dir: &Path) -> Result<Vec<DirEntry>> {
    let full = scan.plan.root.join(dir);
    ensure!(
        full.canonicalize()? == full,
        "Source directory is a symbolic link"
    );
    let mut entries = fs::read_dir(full)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}
fn name(path: &Path) -> Result<&str> {
    let n = path
        .file_name()
        .and_then(OsStr::to_str)
        .context("Folder name is not UTF-8")?;
    ensure!(
        !n.is_empty() && !n.chars().any(char::is_control),
        "Unsupported folder name"
    );
    Ok(n)
}
fn directory(root: &Path, rel: &Path) -> bool {
    fs::symlink_metadata(root.join(rel)).is_ok_and(|m| m.is_dir())
}
fn file(scan: &mut Scan<'_>, path: &Path, target: &str, tb: bool) -> Result<()> {
    let mut fd = regular(&scan.plan.root, path)?;
    let metadata = stamp(&fd)?;
    scan.message(
        Record {
            file: path.into(),
            offset: None,
            stamp: metadata,
            source: path.display().to_string(),
        },
        target,
        &mut fd,
        tb,
    )
}
fn failure(scan: &mut Scan<'_>, path: &Path, target: &str, error: anyhow::Error) {
    if (scan.running)() {
        scan.note(
            path.display().to_string(),
            target,
            State::Failed,
            format!("{error:#}"),
        );
    }
}
fn maildir_messages(scan: &mut Scan<'_>, dir: &Path, target: &str, tb: bool) -> Result<()> {
    scan.folder(&dir.display().to_string(), target);
    for name in ["cur", "new"] {
        let contents = dir.join(name);
        if !directory(&scan.plan.root, &contents) {
            continue;
        }
        for entry in entries(scan, &contents)? {
            if !(scan.running)() {
                return Ok(());
            }
            let path = contents.join(entry.file_name());
            if entry.file_type()?.is_file() {
                if let Err(e) = file(scan, &path, target, tb) {
                    failure(scan, &path, target, e);
                }
            } else {
                scan.note(
                    path.display().to_string(),
                    target,
                    State::Unsupported,
                    "Non-regular Maildir entry",
                );
            }
        }
    }
    Ok(())
}
pub(super) fn maildir(scan: &mut Scan<'_>, root: &Path, target: &str, tb: bool) -> Result<()> {
    ensure!(
        ["cur", "new"]
            .iter()
            .any(|s| directory(&scan.plan.root, &root.join(s))),
        "Choose a Maildir containing cur or new"
    );
    let mut work = vec![(root.to_owned(), target.to_owned())];
    let mut visited = std::collections::HashSet::new();
    while let Some((dir, target)) = work.pop() {
        if !(scan.running)() {
            break;
        }
        if !visited.insert(target.clone()) {
            scan.note(
                dir.display().to_string(),
                &target,
                State::Conflict,
                "Two source folders map to this local folder",
            );
            continue;
        }
        if let Err(e) = maildir_messages(scan, &dir, &target, tb) {
            failure(scan, &dir, &target, e);
        }
        if tb {
            continue;
        }
        let mut children = Vec::new();
        let entries = match entries(scan, &dir) {
            Ok(entries) => entries,
            Err(e) => {
                failure(scan, &dir, &target, e);
                continue;
            }
        };
        for entry in entries {
            let path = dir.join(entry.file_name());
            let ty = entry.file_type()?;
            if ty.is_symlink() {
                scan.note(
                    path.display().to_string(),
                    &target,
                    State::Unsupported,
                    "Symbolic link skipped",
                );
                continue;
            }
            if !ty.is_dir() {
                continue;
            }
            let child = match name(&path) {
                Ok(n) => n,
                Err(e) => {
                    failure(scan, &path, &target, e);
                    continue;
                }
            };
            if ["cur", "new", "tmp"].contains(&child) {
                continue;
            }
            if ["cur", "new"]
                .iter()
                .any(|s| directory(&scan.plan.root, &path.join(s)))
            {
                let parts = if let Some(plus) = child.strip_prefix('.') {
                    plus.split('.').collect()
                } else {
                    vec![child]
                };
                if parts.iter().any(|p| p.is_empty()) {
                    scan.note(
                        path.display().to_string(),
                        &target,
                        State::Conflict,
                        "Ambiguous Maildir++ folder name",
                    );
                    continue;
                }
                let destination = format!("{target}/{}", parts.join("/"));
                children.push((path, destination));
            }
        }
        work.extend(children.into_iter().rev());
    }
    Ok(())
}

fn mbox(scan: &mut Scan<'_>, path: &Path, target: &str) -> Result<()> {
    let mut fd = regular(&scan.plan.root, path)?;
    let metadata = stamp(&fd)?;
    let mut first = Vec::new();
    BufReader::new((&fd).take(4096)).read_until(b'\n', &mut first)?;
    fd.rewind()?;
    ensure!(
        first.is_empty() || crate::entities::archive::mbox::looks_like(&first),
        "Unrecognized Thunderbird mailbox format"
    );
    scan.folder(&path.display().to_string(), target);
    let monitor = fd.try_clone()?;
    let mut records = Records::thunderbird(fd, 0)?;
    let mut pos = 0;
    let mut ordinal = 0;
    while let Some((mut record, next)) = records.next(&scan.running)? {
        ordinal += 1;
        let source = format!("{}#{ordinal}", path.display());
        if let Err(e) = scan.message(
            Record {
                file: path.into(),
                offset: Some(pos),
                stamp: metadata,
                source: source.clone(),
            },
            target,
            record.as_file_mut(),
            true,
        ) {
            if !(scan.running)() {
                break;
            }
            scan.note(source, target, State::Failed, format!("{e:#}"));
        }
        pos = next;
    }
    ensure!(
        stamp(&monitor)? == metadata,
        "Mailbox changed during preview"
    );
    Ok(())
}
pub(super) fn store(scan: &mut Scan<'_>, root: &Path, target: &str) -> Result<()> {
    let mut work = vec![(root.to_owned(), target.to_owned())];
    while let Some((dir, target)) = work.pop() {
        if !(scan.running)() {
            break;
        }
        let all = match entries(scan, &dir) {
            Ok(entries) => entries,
            Err(e) => {
                failure(scan, &dir, &target, e);
                continue;
            }
        };
        let mut children = Vec::<(PathBuf, String)>::new();
        for entry in all {
            if !(scan.running)() {
                break;
            }
            let path = dir.join(entry.file_name());
            let name = match name(&path) {
                Ok(n) => n,
                Err(e) => {
                    failure(scan, &path, &target, e);
                    continue;
                }
            };
            let ty = entry.file_type()?;
            if ty.is_symlink() {
                scan.note(
                    path.display().to_string(),
                    &target,
                    State::Unsupported,
                    "Symbolic link skipped",
                );
                continue;
            }
            if name.starts_with('.')
                || name.eq_ignore_ascii_case("msgFilterRules.dat")
                || name.eq_ignore_ascii_case("filterlog.html")
                || [
                    "panacea.dat",
                    "popstate.dat",
                    "folderCache.json",
                    "rules.dat",
                    "junklog.html",
                ]
                .contains(&name)
            {
                continue;
            }
            if let Some(base) = name.strip_suffix(".msf") {
                if !scan.plan.root.join(dir.join(base)).try_exists()? {
                    scan.note(
                        path.display().to_string(),
                        &format!("{target}/{base}"),
                        State::Unsupported,
                        "Folder index only; there is no downloaded body store",
                    );
                }
                continue;
            }
            if let Some(base) = name.strip_suffix(".sbd")
                && ty.is_dir()
            {
                children.push((path.clone(), format!("{target}/{base}")));
                continue;
            }
            let folder = format!("{target}/{name}");
            let result = if ty.is_dir() {
                if ["cur", "new"]
                    .iter()
                    .any(|s| directory(&scan.plan.root, &path.join(s)))
                {
                    maildir(scan, &path, &folder, true)
                } else {
                    scan.note(
                        path.display().to_string(),
                        &folder,
                        State::Unsupported,
                        "Unrecognized Thunderbird store directory",
                    );
                    Ok(())
                }
            } else if ty.is_file() {
                mbox(scan, &path, &folder)
            } else {
                Ok(())
            };
            if let Err(e) = result {
                failure(scan, &path, &folder, e);
            }
        }
        work.extend(children.into_iter().rev());
    }
    Ok(())
}
