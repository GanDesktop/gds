//! Unix file ownership (owner UID and group GID) lookup and symlink-safe mutation.

use std::{collections::BTreeMap, fs, io, os::unix::fs::MetadataExt as _, path::Path};

use nix::unistd::{Gid as NixGid, Group, Uid as NixUid, User, getegid, geteuid};

/// Stable filesystem entry identity (`st_dev`, `st_ino`) used to verify that a
/// path still refers to the same inode before applying metadata mutations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileIdentity {
    pub dev: u64,
    pub ino: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct IdentityOption {
    pub id: u32,
    pub label: String,
}

#[derive(Clone, Debug)]
pub(crate) struct Loaded {
    pub identity: FileIdentity,
    pub uid: u32,
    pub gid: u32,
    pub euid: u32,
    pub owners: Vec<IdentityOption>,
    pub groups: Vec<IdentityOption>,
    pub can_change_owner: bool,
    pub can_change_group: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("symbolic link ownership cannot be edited; open the target instead")]
    Symlink,
    #[error("file changed on disk before ownership could be updated")]
    IdentityChanged,
    #[error("invalid user or group identifier")]
    InvalidId,
    #[error(transparent)]
    Filesystem(#[from] io::Error),
}

impl Error {
    pub(crate) fn is_identity_failure(&self) -> bool {
        matches!(self, Self::Symlink | Self::IdentityChanged)
    }
}

fn parse_etc_id_file(contents: &str) -> BTreeMap<u32, String> {
    let mut map = BTreeMap::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut fields = trimmed.split(':');
        let Some(name) = fields.next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let _passwd = fields.next();
        let Some(id) = fields.next().and_then(|raw| raw.parse::<u32>().ok()) else {
            continue;
        };
        map.entry(id).or_insert_with(|| name.to_owned());
    }
    map
}

fn sorted_identity_options(mut options: Vec<IdentityOption>) -> Vec<IdentityOption> {
    options.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    options
}

/// Inspect `(st_dev, st_ino)` for `path` without following symbolic links.
///
/// # Errors
/// Rejects symbolic links and propagates filesystem metadata errors.
pub(crate) fn identity_of(path: &Path) -> Result<FileIdentity, Error> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(Error::Symlink);
    }
    Ok(FileIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

/// Read current owner/group metadata and selectable identities without following symbolic links.
///
/// # Errors
/// Rejects symbolic links and reports inaccessible paths.
pub(crate) fn read(path: &Path) -> Result<Loaded, Error> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(Error::Symlink);
    }
    let identity = FileIdentity {
        dev: meta.dev(),
        ino: meta.ino(),
    };
    let uid = meta.uid();
    let gid = meta.gid();
    let euid = geteuid().as_raw();
    let egid = getegid().as_raw();
    let is_root = euid == 0;

    let owners = if is_root {
        let mut by_id = fs::read_to_string("/etc/passwd")
            .map(|raw| parse_etc_id_file(&raw))
            .unwrap_or_default();
        by_id.entry(uid).or_insert_with(|| {
            User::from_uid(NixUid::from_raw(uid))
                .ok()
                .flatten()
                .map(|user| user.name)
                .unwrap_or_else(|| uid.to_string())
        });
        sorted_identity_options(
            by_id
                .into_iter()
                .map(|(id, label)| IdentityOption { id, label })
                .collect(),
        )
    } else {
        let label = User::from_uid(NixUid::from_raw(uid))
            .ok()
            .flatten()
            .map(|user| user.name)
            .unwrap_or_else(|| uid.to_string());
        vec![IdentityOption { id: uid, label }]
    };

    let groups = if is_root {
        let mut by_id = fs::read_to_string("/etc/group")
            .map(|raw| parse_etc_id_file(&raw))
            .unwrap_or_default();
        by_id.entry(gid).or_insert_with(|| {
            Group::from_gid(NixGid::from_raw(gid))
                .ok()
                .flatten()
                .map(|group| group.name)
                .unwrap_or_else(|| gid.to_string())
        });
        sorted_identity_options(
            by_id
                .into_iter()
                .map(|(id, label)| IdentityOption { id, label })
                .collect(),
        )
    } else {
        let mut ids = vec![gid];
        if !ids.contains(&egid) {
            ids.push(egid);
        }
        #[cfg(not(target_vendor = "apple"))]
        if let Ok(extra) = nix::unistd::getgroups() {
            for group_id in extra {
                let raw = group_id.as_raw();
                if !ids.contains(&raw) {
                    ids.push(raw);
                }
            }
        }
        sorted_identity_options(
            ids.into_iter()
                .map(|id| {
                    let label = Group::from_gid(NixGid::from_raw(id))
                        .ok()
                        .flatten()
                        .map(|group| group.name)
                        .unwrap_or_else(|| id.to_string());
                    IdentityOption { id, label }
                })
                .collect(),
        )
    };

    let can_change_owner = is_root && owners.len() > 1;
    let can_change_group = (is_root || uid == euid) && groups.len() > 1;

    Ok(Loaded {
        identity,
        uid,
        gid,
        euid,
        owners,
        groups,
        can_change_owner,
        can_change_group,
    })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OwnershipChange {
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub expected: Option<FileIdentity>,
}

/// Update owner/group on a descriptor opened without following symbolic links,
/// optionally checking that `(st_dev, st_ino)` still matches `change.expected`.
///
/// # Errors
/// Rejects symbolic links, identity mismatches, invalid IDs (`u32::MAX`), and OS ownership errors.
pub(crate) fn save(path: &Path, change: OwnershipChange) -> Result<(), Error> {
    use rustix::{
        fs::{CWD, FileType, Gid, Mode, OFlags, Uid, fstat, openat},
        io::Errno,
    };

    let owner = match change.uid {
        Some(raw) if raw == u32::MAX => return Err(Error::InvalidId),
        Some(raw) => Some(Uid::from_raw(raw)),
        None => None,
    };
    let group = match change.gid {
        Some(raw) if raw == u32::MAX => return Err(Error::InvalidId),
        Some(raw) => Some(Gid::from_raw(raw)),
        None => None,
    };

    #[cfg(target_os = "linux")]
    let open_flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    #[cfg(not(target_os = "linux"))]
    let open_flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;

    let fd = match openat(CWD, path, open_flags, Mode::empty()) {
        Ok(fd) => fd,
        Err(Errno::LOOP) => return Err(Error::Symlink),
        #[cfg(target_os = "freebsd")]
        Err(Errno::MLINK) => return Err(Error::Symlink),
        Err(error) => return Err(io::Error::from(error).into()),
    };

    let stat = fstat(&fd).map_err(io::Error::from)?;
    if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
        return Err(Error::Symlink);
    }
    if let Some(expected) = change.expected {
        let actual = FileIdentity {
            dev: stat.st_dev,
            ino: stat.st_ino,
        };
        if actual != expected {
            return Err(Error::IdentityChanged);
        }
    }

    #[cfg(target_os = "linux")]
    {
        use rustix::fs::{AtFlags, chownat};

        chownat(&fd, "", owner, group, AtFlags::EMPTY_PATH).map_err(io::Error::from)?;
    }
    #[cfg(not(target_os = "linux"))]
    {
        use rustix::fs::fchown;

        fchown(&fd, owner, group).map_err(io::Error::from)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
