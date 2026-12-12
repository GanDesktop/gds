//! Nonblocking regular-file opening and bounded reads.
//!
//! Opening an untrusted or user-controlled path without `O_NONBLOCK` can stall
//! a worker thread indefinitely inside `open(2)` when the path (or a symbolic
//! link target) names a FIFO with no writer. Every helper here opens with
//! `O_NONBLOCK | O_CLOEXEC`, verifies `fstat` on the opened descriptor before
//! reading, and then clears `O_NONBLOCK` so downstream decoders observe normal
//! regular-file semantics.

use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::Path,
};

/// How symbolic links at the target path are handled during open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SymlinkPolicy {
    /// Resolve symbolic links, still requiring the final target to be a regular file.
    Follow,
    /// Reject a symbolic link at the leaf path (`ELOOP` / `InvalidInput`).
    Reject,
}

/// An open descriptor verified to refer to a regular file, paired with its `fstat` metadata.
#[derive(Debug)]
pub struct OpenedRegularFile {
    pub file: fs::File,
    pub metadata: fs::Metadata,
}

impl OpenedRegularFile {
    /// Read the remaining bytes of this opened regular file without exceeding `max_bytes`.
    ///
    /// # Errors
    /// Returns [`io::Error`] with [`io::ErrorKind::InvalidData`] if the file size or
    /// read payload exceeds `max_bytes`, or propagates underlying I/O read errors.
    pub fn read_bounded(&mut self, max_bytes: usize) -> io::Result<Vec<u8>> {
        let limit = u64::try_from(max_bytes).unwrap_or(u64::MAX);
        read_file_bounded(&mut self.file, &self.metadata, limit)
    }
}

/// Contents read from a verified regular file, paired with its `fstat` metadata.
#[derive(Debug)]
pub struct RegularFileRead<T> {
    pub contents: T,
    pub metadata: fs::Metadata,
}

/// Open `path` without blocking on FIFOs or special files and verify that the
/// opened descriptor is a regular file.
///
/// # Errors
/// Returns [`io::Error`] if opening fails, if `symlinks` is [`SymlinkPolicy::Reject`]
/// and `path` is a symbolic link, or if the opened descriptor is a directory,
/// FIFO, socket, or device node.
pub fn open(path: &Path, symlinks: SymlinkPolicy) -> io::Result<OpenedRegularFile> {
    #[cfg(not(unix))]
    if symlinks == SymlinkPolicy::Reject {
        let link_meta = fs::symlink_metadata(path)?;
        if link_meta.file_type().is_symlink() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "symbolic links are not permitted",
            ));
        }
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;

        let mut flags = nix::libc::O_NONBLOCK | nix::libc::O_CLOEXEC;
        if symlinks == SymlinkPolicy::Reject {
            flags |= nix::libc::O_NOFOLLOW;
        }
        options.custom_flags(flags);
    }

    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if metadata.is_dir() {
        #[cfg(unix)]
        return Err(io::Error::from_raw_os_error(nix::libc::EISDIR));
        #[cfg(not(unix))]
        return Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            "expected a regular file, found directory",
        ));
    }
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected a regular file",
        ));
    }

    #[cfg(unix)]
    clear_nonblock(&file)?;

    Ok(OpenedRegularFile { file, metadata })
}

fn read_file_bounded(
    file: &mut fs::File,
    metadata: &fs::Metadata,
    max_bytes: u64,
) -> io::Result<Vec<u8>> {
    if metadata.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds maximum size of {max_bytes} bytes"),
        ));
    }
    let capacity = usize::try_from(metadata.len().min(max_bytes)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    let limit = max_bytes.saturating_add(1);
    file.take(limit).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file grew past maximum size of {max_bytes} bytes"),
        ));
    }
    Ok(bytes)
}

/// Read an entire regular file whose size does not exceed `max_bytes`.
///
/// # Errors
/// Returns [`io::Error`] if [`open`] fails, if reading fails, or if the file
/// exceeds `max_bytes` (`InvalidData`).
pub fn read_bounded(
    path: &Path,
    max_bytes: u64,
    symlinks: SymlinkPolicy,
) -> io::Result<RegularFileRead<Vec<u8>>> {
    let mut opened = open(path, symlinks)?;
    let contents = read_file_bounded(&mut opened.file, &opened.metadata, max_bytes)?;
    Ok(RegularFileRead {
        contents,
        metadata: opened.metadata,
    })
}

/// Read an UTF-8 regular file whose byte length does not exceed `max_bytes`.
///
/// # Errors
/// Returns [`io::Error`] if [`read_bounded`] fails or if the contents are not valid UTF-8.
pub fn read_to_string_bounded(
    path: &Path,
    max_bytes: u64,
    symlinks: SymlinkPolicy,
) -> io::Result<RegularFileRead<String>> {
    let read = read_bounded(path, max_bytes, symlinks)?;
    let contents = String::from_utf8(read.contents)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    Ok(RegularFileRead {
        contents,
        metadata: read.metadata,
    })
}

/// Read at most the first `max_bytes` of a regular file (for header/magic inspection).
///
/// # Errors
/// Returns [`io::Error`] if [`open`] or reading fails.
pub fn read_prefix(
    path: &Path,
    max_bytes: u64,
    symlinks: SymlinkPolicy,
) -> io::Result<RegularFileRead<Vec<u8>>> {
    let opened = open(path, symlinks)?;
    let capacity = usize::try_from(opened.metadata.len().min(max_bytes)).unwrap_or(0);
    let mut bytes = Vec::with_capacity(capacity);
    opened.file.take(max_bytes).read_to_end(&mut bytes)?;
    Ok(RegularFileRead {
        contents: bytes,
        metadata: opened.metadata,
    })
}

/// Clear `O_NONBLOCK` on an open file descriptor so downstream readers observe normal blocking I/O.
///
/// # Errors
/// Propagates `fcntl(F_GETFL)` / `fcntl(F_SETFL)` operating system errors.
#[cfg(unix)]
pub fn clear_nonblock(file: &fs::File) -> io::Result<()> {
    use nix::fcntl::{FcntlArg, OFlag, fcntl};

    let raw_flags = fcntl(file, FcntlArg::F_GETFL).map_err(io::Error::from)?;
    let flags = OFlag::from_bits_retain(raw_flags);
    if flags.contains(OFlag::O_NONBLOCK) {
        fcntl(file, FcntlArg::F_SETFL(flags - OFlag::O_NONBLOCK)).map_err(io::Error::from)?;
    }
    Ok(())
}

/// Returns `true` when `error` indicates `open(2)` rejected a symbolic link via `O_NOFOLLOW`.
#[must_use]
pub fn is_symlink_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        if error.raw_os_error() == Some(nix::libc::ELOOP) {
            return true;
        }
        #[cfg(target_os = "freebsd")]
        if error.raw_os_error() == Some(nix::libc::EMLINK) {
            return true;
        }
    }
    #[cfg(not(unix))]
    let _ = error;
    false
}

#[cfg(test)]
mod tests;
