use anyhow::{Context, Result, ensure};
use rustix::fs::{Mode, OFlags, open, openat};
use std::{
    fs::File,
    os::unix::fs::MetadataExt,
    path::{Component, Path},
};
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) struct Stamp(u64, u64, u64, i64, i64);
pub(super) fn stamp(file: &File) -> Result<Stamp> {
    let s = file.metadata()?;
    Ok(Stamp(s.dev(), s.ino(), s.len(), s.mtime(), s.mtime_nsec()))
}
pub(super) fn regular(root: &Path, relative: &Path) -> Result<File> {
    let common = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
    let mut current = open(root, common | OFlags::DIRECTORY, Mode::empty())?;
    let mut parts = relative.components().peekable();
    while let Some(component) = parts.next() {
        let Component::Normal(part) = component else {
            anyhow::bail!("Source path outside the selected store")
        };
        let flags = if parts.peek().is_some() {
            common | OFlags::DIRECTORY
        } else {
            common
        };
        current = openat(&current, part, flags, Mode::empty())
            .with_context(|| format!("Read source {}", relative.display()))?;
    }
    let file = File::from(current);
    ensure!(file.metadata()?.is_file(), "Expected a regular file");
    Ok(file)
}
