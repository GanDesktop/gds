//! Interactive conflict types, directory prefix remapping, and leaf collision resolution.

use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    fs,
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    time::SystemTime,
};

use super::safety::{next_available_name, validate_rename_leaf};
use crate::service::archive::{address::ArchivePath, error::Error};

/// Structural classification of an extraction target collision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractConflictKind {
    FileIntoFile,
    DirectoryIntoDirectory,
    TypeMismatch,
}

/// Metadata snapshot describing a single extraction conflict presented to an interactive resolver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractConflict {
    pub inner_path: ArchivePath,
    pub target_path: PathBuf,
    pub kind: ExtractConflictKind,
    pub incoming_is_dir: bool,
    pub incoming_is_symlink: bool,
    pub incoming_size: Option<u64>,
    pub incoming_modified: Option<SystemTime>,
    pub remaining_entries: usize,
}

/// User or batch decision returned for an [`ExtractConflict`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExtractConflictDecision {
    Overwrite,
    Merge,
    Skip,
    Rename(OsString),
    AutoRename,
    Abort,
}

/// Entry metadata forwarded from format-specific archive readers for conflict prompts.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct IncomingMeta {
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

/// Callback invoked synchronously when interactive extraction encounters a target collision.
pub(super) type ConflictCallback<'a> =
    &'a mut dyn FnMut(&ExtractConflict) -> ExtractConflictDecision;

/// Tracks approved/created directories, renamed directory prefixes, and skipped directory subtrees.
#[derive(Default)]
pub(super) struct ConflictState {
    dir_renames: HashMap<ArchivePath, PathBuf>,
    skipped_prefixes: HashSet<ArchivePath>,
    merged_dirs: HashSet<PathBuf>,
}

pub(super) enum DirChainOutcome {
    Ready(PathBuf),
    Skipped,
    Aborted,
}

pub(super) enum LeafOutcome {
    Write { target: PathBuf, needs_unlink: bool },
    Skipped,
    Aborted,
}

impl ConflictState {
    pub(super) fn is_skipped(&self, rel: &ArchivePath) -> bool {
        if self.skipped_prefixes.is_empty() {
            return false;
        }
        let mut cursor = ArchivePath::root();
        for seg in rel.segments() {
            let Ok(next) = cursor.child(seg) else {
                return false;
            };
            cursor = next;
            if self.skipped_prefixes.contains(&cursor) {
                return true;
            }
        }
        false
    }

    pub(super) fn remap_rel(&self, rel: &ArchivePath) -> Result<PathBuf, Error> {
        if self.dir_renames.is_empty() {
            let mut out = PathBuf::new();
            for seg in rel.segments() {
                push_safe_segment(&mut out, seg, rel)?;
            }
            return Ok(out);
        }

        let segs: Vec<&str> = rel.segments().collect();
        let mut prefixes = Vec::with_capacity(segs.len());
        let mut cursor = ArchivePath::root();
        for seg in &segs {
            cursor = cursor.child(seg)?;
            prefixes.push(cursor.clone());
        }

        for idx in (0..prefixes.len()).rev() {
            if let Some(mapped_prefix) = self.dir_renames.get(&prefixes[idx]) {
                let mut out = mapped_prefix.clone();
                for seg in &segs[(idx + 1)..] {
                    push_safe_segment(&mut out, seg, rel)?;
                }
                return Ok(out);
            }
        }

        let mut out = PathBuf::new();
        for seg in &segs {
            push_safe_segment(&mut out, seg, rel)?;
        }
        Ok(out)
    }

    pub(super) fn mark_skipped(&mut self, orig_prefix: ArchivePath) {
        self.skipped_prefixes.insert(orig_prefix);
    }

    pub(super) fn mark_merged(&mut self, mapped_prefix: PathBuf) {
        self.merged_dirs.insert(mapped_prefix);
    }

    pub(super) fn is_merged(&self, mapped_prefix: &Path) -> bool {
        self.merged_dirs.contains(mapped_prefix)
    }

    pub(super) fn record_dir_rename(&mut self, orig_prefix: ArchivePath, mapped_prefix: PathBuf) {
        self.dir_renames.insert(orig_prefix, mapped_prefix);
    }
}

pub(super) struct DirChainArgs<'a> {
    pub dest_dir: &'a Path,
    pub strip_prefix: Option<&'a ArchivePath>,
    pub rel: &'a ArchivePath,
    pub is_dir_entry: bool,
    pub dir_meta: IncomingMeta,
    pub remaining_entries: usize,
}

pub(super) fn resolve_dir_chain(
    conflicts: &mut ConflictState,
    mut on_conflict: Option<&mut ConflictCallback<'_>>,
    args: DirChainArgs<'_>,
) -> Result<DirChainOutcome, Error> {
    if conflicts.is_skipped(args.rel) {
        return Ok(DirChainOutcome::Skipped);
    }

    let mapped_rel = conflicts.remap_rel(args.rel)?;
    let orig_segs: Vec<&str> = args.rel.segments().collect();
    let mut mapped_segs: Vec<OsString> = mapped_rel
        .components()
        .map(|comp| match comp {
            Component::Normal(name) => Ok(name.to_os_string()),
            _ => Err(Error::PathTraversal(args.rel.to_string())),
        })
        .collect::<Result<Vec<_>, _>>()?;

    let dir_depth = if args.is_dir_entry {
        orig_segs.len()
    } else {
        orig_segs.len().saturating_sub(1)
    };

    let mut cursor = args.dest_dir.to_path_buf();
    let mut orig_prefix = ArchivePath::root();
    let mut mapped_prefix = PathBuf::new();

    for idx in 0..dir_depth {
        orig_prefix = orig_prefix.child(orig_segs[idx])?;
        let mut renamed_this_level = false;

        loop {
            let candidate_name = mapped_segs[idx].clone();
            let candidate_mapped = mapped_prefix.join(&candidate_name);
            let candidate_abs = cursor.join(&candidate_name);

            if conflicts.is_merged(&candidate_mapped) {
                match fs::symlink_metadata(&candidate_abs) {
                    Ok(meta) if meta.file_type().is_symlink() => {
                        return Err(Error::PathTraversal(format!(
                            "refusing to traverse symlink directory: {}",
                            candidate_abs.display()
                        )));
                    }
                    Ok(meta) if meta.is_dir() => {
                        mapped_prefix = candidate_mapped;
                        cursor = candidate_abs;
                        break;
                    }
                    Ok(_) => return Err(Error::AlreadyExists(candidate_abs)),
                    Err(err) if err.kind() == ErrorKind::NotFound => {
                        fs::create_dir(&candidate_abs)?;
                        mapped_prefix = candidate_mapped;
                        cursor = candidate_abs;
                        break;
                    }
                    Err(err) => return Err(Error::Io(err)),
                }
            }

            match fs::symlink_metadata(&candidate_abs) {
                Err(err) if err.kind() == ErrorKind::NotFound => {
                    fs::create_dir(&candidate_abs)?;
                    conflicts.mark_merged(candidate_mapped.clone());
                    if renamed_this_level {
                        conflicts.record_dir_rename(orig_prefix.clone(), candidate_mapped.clone());
                    }
                    mapped_prefix = candidate_mapped;
                    cursor = candidate_abs;
                    break;
                }
                Ok(meta) => {
                    let is_symlink = meta.file_type().is_symlink();
                    let is_real_dir = meta.is_dir() && !is_symlink;
                    let Some(resolver) = on_conflict.as_deref_mut() else {
                        if is_symlink {
                            return Err(Error::PathTraversal(format!(
                                "refusing to traverse symlink directory: {}",
                                candidate_abs.display()
                            )));
                        }
                        if is_real_dir {
                            conflicts.mark_merged(candidate_mapped.clone());
                            mapped_prefix = candidate_mapped;
                            cursor = candidate_abs;
                            break;
                        }
                        return Err(Error::AlreadyExists(candidate_abs));
                    };

                    let kind = if is_real_dir {
                        ExtractConflictKind::DirectoryIntoDirectory
                    } else {
                        ExtractConflictKind::TypeMismatch
                    };
                    let incoming_modified = (args.is_dir_entry && idx + 1 == dir_depth)
                        .then_some(args.dir_meta.modified)
                        .flatten();
                    let conflict = ExtractConflict {
                        inner_path: restore_strip_prefix(args.strip_prefix, &orig_prefix)?,
                        target_path: candidate_abs.clone(),
                        kind,
                        incoming_is_dir: true,
                        incoming_is_symlink: false,
                        incoming_size: None,
                        incoming_modified,
                        remaining_entries: args.remaining_entries,
                    };
                    match resolver(&conflict) {
                        ExtractConflictDecision::Merge if is_real_dir => {
                            conflicts.mark_merged(candidate_mapped.clone());
                            if renamed_this_level {
                                conflicts.record_dir_rename(
                                    orig_prefix.clone(),
                                    candidate_mapped.clone(),
                                );
                            }
                            mapped_prefix = candidate_mapped;
                            cursor = candidate_abs;
                            break;
                        }
                        ExtractConflictDecision::Rename(new_leaf) => {
                            let valid = validate_rename_leaf(&new_leaf)?.to_os_string();
                            mapped_segs[idx] = valid;
                            renamed_this_level = true;
                        }
                        ExtractConflictDecision::AutoRename => {
                            let next = next_available_name(&candidate_abs)?;
                            let new_leaf = next
                                .file_name()
                                .ok_or_else(|| Error::AlreadyExists(candidate_abs.clone()))?
                                .to_os_string();
                            mapped_segs[idx] = new_leaf;
                            renamed_this_level = true;
                        }
                        ExtractConflictDecision::Skip => {
                            conflicts.mark_skipped(orig_prefix);
                            return Ok(DirChainOutcome::Skipped);
                        }
                        ExtractConflictDecision::Abort => {
                            return Ok(DirChainOutcome::Aborted);
                        }
                        ExtractConflictDecision::Overwrite | ExtractConflictDecision::Merge => {
                            return Err(Error::AlreadyExists(candidate_abs));
                        }
                    }
                }
                Err(err) => return Err(Error::Io(err)),
            }
        }
    }

    let final_target = if args.is_dir_entry {
        cursor
    } else {
        cursor.join(&mapped_segs[dir_depth])
    };
    Ok(DirChainOutcome::Ready(final_target))
}

pub(super) struct LeafConflictArgs<'a> {
    pub inner: &'a ArchivePath,
    pub target: PathBuf,
    pub is_symlink: bool,
    pub meta: IncomingMeta,
    pub remaining_entries: usize,
}

pub(super) fn resolve_leaf_interactive(
    on_conflict: &mut ConflictCallback<'_>,
    args: LeafConflictArgs<'_>,
) -> Result<LeafOutcome, Error> {
    let mut target = args.target;
    loop {
        let existing_meta = match fs::symlink_metadata(&target) {
            Ok(meta) => meta,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Ok(LeafOutcome::Write {
                    target,
                    needs_unlink: false,
                });
            }
            Err(err) => return Err(Error::Io(err)),
        };

        let existing_is_symlink = existing_meta.file_type().is_symlink();
        let existing_is_real_dir = existing_meta.is_dir() && !existing_is_symlink;
        let kind = if existing_is_real_dir {
            ExtractConflictKind::TypeMismatch
        } else {
            ExtractConflictKind::FileIntoFile
        };
        let conflict = ExtractConflict {
            inner_path: args.inner.clone(),
            target_path: target.clone(),
            kind,
            incoming_is_dir: false,
            incoming_is_symlink: args.is_symlink,
            incoming_size: args.meta.size,
            incoming_modified: args.meta.modified,
            remaining_entries: args.remaining_entries,
        };
        match on_conflict(&conflict) {
            ExtractConflictDecision::Overwrite if !existing_is_real_dir => {
                return Ok(LeafOutcome::Write {
                    target,
                    needs_unlink: args.is_symlink || existing_is_symlink,
                });
            }
            ExtractConflictDecision::Rename(new_leaf) => {
                let valid = validate_rename_leaf(&new_leaf)?;
                let parent = target.parent().unwrap_or_else(|| Path::new("."));
                target = parent.join(valid);
            }
            ExtractConflictDecision::AutoRename => {
                target = next_available_name(&target)?;
            }
            ExtractConflictDecision::Skip => return Ok(LeafOutcome::Skipped),
            ExtractConflictDecision::Abort => return Ok(LeafOutcome::Aborted),
            ExtractConflictDecision::Overwrite | ExtractConflictDecision::Merge => {
                return Err(Error::AlreadyExists(target));
            }
        }
    }
}

fn push_safe_segment(out: &mut PathBuf, seg: &str, rel: &ArchivePath) -> Result<(), Error> {
    let mut comps = Path::new(seg).components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {
            out.push(seg);
            Ok(())
        }
        _ => Err(Error::PathTraversal(rel.to_string())),
    }
}

fn restore_strip_prefix(
    strip_prefix: Option<&ArchivePath>,
    orig_prefix: &ArchivePath,
) -> Result<ArchivePath, Error> {
    let Some(prefix) = strip_prefix else {
        return Ok(orig_prefix.clone());
    };
    let mut combined = prefix.clone();
    for seg in orig_prefix.segments() {
        combined = combined.child(seg)?;
    }
    Ok(combined)
}
