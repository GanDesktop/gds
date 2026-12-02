//! Descriptor-pinned recursive tree copy and post-commit verified source removal.

use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::Write,
    os::unix::{
        ffi::OsStrExt,
        fs::{PermissionsExt, symlink},
    },
    path::{Path, PathBuf},
};

use rustix::{
    fs::{
        AtFlags, CWD, Dir, FileType, OFlags, Stat, Timespec, Timestamps, UTIME_OMIT, futimens,
        utimensat,
    },
    io::Errno,
};

use super::super::{ReadOutcome, read_interruptible};
use super::Error;

pub(super) struct Node {
    pub(super) cancel: tokio_util::sync::CancellationToken,
    pub(super) source: PathBuf,
    pub(super) destination: PathBuf,
    pub(super) buffer_size: usize,
}

impl Node {
    /// # Errors
    /// Reports source-parent access or recursive-copy errors.
    pub(super) fn copy_root(&self) -> Result<Copied, Error> {
        let parent = File::open(self.source.parent().expect("prepared source has parent"))
            .map_err(|error| Error::filesystem("open source parent", &self.source, error))?;
        self.copy_at(
            &parent,
            self.source.file_name().expect("prepared source has leaf"),
        )
    }

    /// # Errors
    /// Refuses special entries and propagates reading, writing and permission errors.
    fn copy_at(&self, parent: &File, name: &OsStr) -> Result<Copied, Error> {
        if self.cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let metadata = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("inspect source", &self.source, error))?;
        let children = match FileType::from_raw_mode(metadata.st_mode) {
            FileType::RegularFile => {
                self.copy_file(parent, name, &metadata)?;
                Vec::new()
            }
            FileType::Directory => self.copy_directory(parent, name, &metadata)?,
            FileType::Symlink => {
                let target = rustix::fs::readlinkat(parent, name, Vec::new())
                    .map_err(|error| Error::filesystem("read link", &self.source, error))?;
                symlink(OsStr::from_bytes(target.to_bytes()), &self.destination)
                    .map_err(|error| Error::filesystem("create link", &self.destination, error))?;
                Self::preserve_path_timestamps(&self.destination, &metadata)?;
                Vec::new()
            }
            _ => {
                return Err(Error::UnsupportedEntry {
                    path: self.source.clone(),
                });
            }
        };
        let after = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("recheck copied source", &self.source, error))?;
        Copied::check(&metadata, &after, &self.source)?;
        Ok(Copied { metadata, children })
    }

    /// # Errors
    /// Reports a changed entry type or file read/write/permission failures.
    fn copy_file(&self, parent: &File, name: &OsStr, expected: &Stat) -> Result<(), Error> {
        // NOFOLLOW prevents a changed leaf from opening a link; NONBLOCK prevents a changed FIFO from hanging.
        let descriptor = rustix::fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| Error::filesystem("open file", &self.source, error))?;
        let mut source = File::from(descriptor);
        let opened = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("inspect open file", &self.source, error))?;
        Copied::check(expected, &opened, &self.source)?;
        if FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile {
            return Err(Error::UnsupportedEntry {
                path: self.source.clone(),
            });
        }
        let permissions = Self::permissions_from_stat(&opened);
        let mut destination = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&self.destination)
            .map_err(|error| Error::filesystem("create staged file", &self.destination, error))?;
        let mut buffer = vec![0; self.buffer_size.max(4096)];
        loop {
            let count = match read_interruptible(&mut source, &mut buffer, &self.cancel)
                .map_err(|error| Error::filesystem("read file", &self.source, error))?
            {
                ReadOutcome::Bytes(0) => break,
                ReadOutcome::Bytes(count) => count,
                ReadOutcome::Cancelled => return Err(Error::Cancelled),
            };
            if self.cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            destination
                .write_all(&buffer[..count])
                .map_err(|error| Error::filesystem("copy file", &self.destination, error))?;
        }
        gds::service::file_tags::copy_from(&source, &self.destination)
            .map_err(|error| Error::filesystem("preserve file tags", &self.destination, error))?;
        let after = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("recheck open file", &self.source, error))?;
        Copied::check(expected, &after, &self.source)?;
        Self::preserve_file_timestamps(&destination, &opened, &self.destination)?;
        destination
            .set_permissions(permissions)
            .map_err(|error| Error::filesystem("set file permissions", &self.destination, error))
    }

    /// # Errors
    /// Reports inaccessible entries or incomplete copies; source links are never traversed.
    fn copy_directory(
        &self,
        parent: &File,
        name: &OsStr,
        expected: &Stat,
    ) -> Result<Vec<CopiedChild>, Error> {
        let descriptor = rustix::fs::openat(
            parent,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            rustix::fs::Mode::empty(),
        )
        .map_err(|error| Error::filesystem("open directory", &self.source, error))?;
        let source = File::from(descriptor);
        let opened = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("inspect open directory", &self.source, error))?;
        Copied::check(expected, &opened, &self.source)?;
        let permissions = Self::permissions_from_stat(&opened);
        fs::create_dir(&self.destination).map_err(|error| {
            Error::filesystem("create staged directory", &self.destination, error)
        })?;
        let entries = Dir::read_from(&source)
            .map_err(|error| Error::filesystem("read directory", &self.source, error))?;
        let mut children = Vec::new();
        for entry in entries {
            let entry = entry
                .map_err(|error| Error::filesystem("read directory entry", &self.source, error))?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            let copied = Self {
                cancel: self.cancel.clone(),
                source: self.source.join(name),
                destination: self.destination.join(name),
                buffer_size: self.buffer_size,
            }
            .copy_at(&source, name)?;
            children.push(CopiedChild {
                name: name.to_owned(),
                copied,
            });
        }
        // Apply timestamps and readonly source modes only after every child has been written.
        gds::service::file_tags::copy_from(&source, &self.destination).map_err(|error| {
            Error::filesystem("preserve directory tags", &self.destination, error)
        })?;
        Self::preserve_path_timestamps(&self.destination, &opened)?;
        fs::set_permissions(&self.destination, permissions).map_err(|error| {
            Error::filesystem("set directory permissions", &self.destination, error)
        })?;
        let after = rustix::fs::fstat(&source)
            .map_err(|error| Error::filesystem("recheck open directory", &self.source, error))?;
        Copied::check(expected, &after, &self.source)?;
        Ok(children)
    }

    #[allow(clippy::useless_conversion)]
    fn permissions_from_stat(source: &Stat) -> fs::Permissions {
        fs::Permissions::from_mode(u32::from(source.st_mode))
    }

    fn source_timestamps(source: &Stat) -> Timestamps {
        Timestamps {
            last_access: Timespec {
                tv_sec: 0,
                tv_nsec: UTIME_OMIT,
            },
            last_modification: Timespec {
                tv_sec: source.st_mtime as _,
                tv_nsec: source.st_mtime_nsec as _,
            },
        }
    }

    fn is_unsupported_timestamp_error(error: Errno) -> bool {
        matches!(
            error,
            Errno::PERM | Errno::ACCESS | Errno::OPNOTSUPP | Errno::NOSYS
        )
    }

    /// # Errors
    /// Propagates unexpected kernel timestamp failures while ignoring mount-level denials.
    fn preserve_file_timestamps(file: &File, source: &Stat, path: &Path) -> Result<(), Error> {
        match futimens(file, &Self::source_timestamps(source)) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_unsupported_timestamp_error(error) => Ok(()),
            Err(error) => Err(Error::filesystem("preserve timestamps", path, error)),
        }
    }

    /// # Errors
    /// Propagates unexpected kernel timestamp failures while ignoring mount-level denials.
    fn preserve_path_timestamps(path: &Path, source: &Stat) -> Result<(), Error> {
        match utimensat(
            CWD,
            path,
            &Self::source_timestamps(source),
            AtFlags::SYMLINK_NOFOLLOW,
        ) {
            Ok(()) => Ok(()),
            Err(error) if Self::is_unsupported_timestamp_error(error) => Ok(()),
            Err(error) => Err(Error::filesystem("preserve timestamps", path, error)),
        }
    }
}

struct CopiedChild {
    name: OsString,
    copied: Copied,
}

/// Only entries actually copied may be removed. Never enumerate the live tree during cleanup.
pub(super) struct Copied {
    pub(super) metadata: Stat,
    children: Vec<CopiedChild>,
}

impl Copied {
    fn same_identity(expected: &Stat, current: &Stat) -> bool {
        expected.st_dev == current.st_dev
            && expected.st_ino == current.st_ino
            && expected.st_mode == current.st_mode
    }

    /// # Errors
    /// Reports [`Error::SourceChanged`] when file identity, size or timestamps differ.
    fn check(expected: &Stat, current: &Stat, path: &Path) -> Result<(), Error> {
        if Self::same_identity(expected, current)
            && expected.st_size == current.st_size
            && expected.st_mtime == current.st_mtime
            && expected.st_mtime_nsec == current.st_mtime_nsec
            && expected.st_ctime == current.st_ctime
            && expected.st_ctime_nsec == current.st_ctime_nsec
        {
            Ok(())
        } else {
            Err(Error::SourceChanged {
                path: path.to_owned(),
            })
        }
    }

    /// # Errors
    /// Retains changed entries and nonempty directories; reports partial cleanup.
    pub(super) fn remove_at(&self, parent: &File, name: &OsStr, path: &Path) -> Result<(), Error> {
        let current = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| Error::filesystem("recheck source", path, error))?;
        Self::check(&self.metadata, &current, path)?;
        let directory = FileType::from_raw_mode(current.st_mode) == FileType::Directory;
        if directory {
            let descriptor = rustix::fs::openat(
                parent,
                name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                rustix::fs::Mode::empty(),
            )
            .map_err(|error| Error::filesystem("open source directory for cleanup", path, error))?;
            let source = File::from(descriptor);
            let opened = rustix::fs::fstat(&source)
                .map_err(|error| Error::filesystem("inspect cleanup directory", path, error))?;
            Self::check(&self.metadata, &opened, path)?;
            for child in &self.children {
                child
                    .copied
                    .remove_at(&source, &child.name, &path.join(&child.name))?;
            }
            // Removing our children changes directory timestamps. Recheck identity, not timestamps.
            let current = rustix::fs::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW)
                .map_err(|error| Error::filesystem("recheck cleanup directory", path, error))?;
            if !Self::same_identity(&self.metadata, &current) {
                return Err(Error::SourceChanged {
                    path: path.to_owned(),
                });
            }
        }
        // stat→unlink is not atomic with external writers; no cross-filesystem snapshot is promised.
        // rmdir, unlike recursive deletion, cannot delete an uncopied late child.
        rustix::fs::unlinkat(
            parent,
            name,
            if directory {
                AtFlags::REMOVEDIR
            } else {
                AtFlags::empty()
            },
        )
        .map_err(|error| Error::filesystem("remove copied source", path, error))
    }
}
