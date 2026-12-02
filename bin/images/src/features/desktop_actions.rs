//! Portal dialogs and file operations used by the workspace.

#[cfg(test)]
mod tests;

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
use gds::service::{
    ParentWindow, desktop::file_uri::parse_strict_local_file_url,
    file_inspection::ThumbnailInvalidation,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickMode {
    OpenImage {
        directory: Option<PathBuf>,
    },
    OpenFolder {
        directory: Option<PathBuf>,
    },
    SaveImage {
        suggested_name: String,
        directory: Option<PathBuf>,
    },
}

fn ashpd_identifier(parent: &ParentWindow) -> ashpd::WindowIdentifier {
    match parent {
        ParentWindow::Wayland(handle) => {
            ashpd::WindowIdentifier::from_xdg_foreign_exported(handle.clone())
        }
        #[allow(clippy::cast_possible_truncation)]
        ParentWindow::X11(xid) => ashpd::WindowIdentifier::from_xid(*xid as std::os::raw::c_ulong),
    }
}

/// Opens a desktop FileChooser portal dialog in the requested [`PickMode`].
///
/// # Errors
/// Returns an error if the portal request fails or yields a non-local URI.
pub async fn pick_path(
    title: String,
    mode: PickMode,
    parent_window: Option<ParentWindow>,
) -> anyhow::Result<Option<PathBuf>> {
    let identifier = parent_window.as_ref().map(ashpd_identifier);
    let request = match mode {
        PickMode::OpenImage { directory } => {
            SelectedFiles::open_file()
                .identifier(identifier)
                .title(title.as_str())
                .filter(FileFilter::new("Images").mimetype("image/*"))
                .current_folder::<&Path>(directory.as_deref())?
                .send()
                .await?
        }
        PickMode::OpenFolder { directory } => {
            SelectedFiles::open_file()
                .identifier(identifier)
                .title(title.as_str())
                .directory(true)
                .current_folder::<&Path>(directory.as_deref())?
                .send()
                .await?
        }
        PickMode::SaveImage {
            suggested_name,
            directory,
        } => {
            SelectedFiles::save_file()
                .identifier(identifier)
                .title(title.as_str())
                .current_name(suggested_name.as_str())
                .current_folder::<&Path>(directory.as_deref())?
                .send()
                .await?
        }
    };
    match request.response() {
        Ok(files) => files
            .uris()
            .first()
            .map(|uri| {
                parse_strict_local_file_url(uri.as_str())
                    .ok_or_else(|| anyhow::anyhow!("Expected a local file"))
            })
            .transpose(),
        Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum RenameError {
    #[error("invalid file name")]
    InvalidName,
    #[error("a file named {0} already exists")]
    AlreadyExists(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Atomically renames `path` within its parent directory without replacing an existing entry.
///
/// Preserves the exact requested leaf name without silent whitespace trimming. Returns
/// `Ok(None)` if the name is unchanged, or `Ok(Some(new_path))` if renamed (invalidating
/// cached desktop thumbnails for the old path).
///
/// # Errors
/// Returns [`RenameError::InvalidName`] for blank, reserved, or path-separating names,
/// [`RenameError::AlreadyExists`] if the destination already exists, or [`RenameError::Io`] on
/// other filesystem failures.
pub fn rename(path: &Path, name: &str) -> Result<Option<PathBuf>, RenameError> {
    if name.trim().is_empty()
        || matches!(name, "." | "..")
        || name.contains(['/', '\\', '\0'])
        || Path::new(name).file_name() != Some(OsStr::new(name))
    {
        return Err(RenameError::InvalidName);
    }
    let target = path.with_file_name(name);
    if target == path {
        return Ok(None);
    }
    let invalidation = ThumbnailInvalidation::capture(path);
    rename_no_replace(path, &target, name)?;
    invalidation.invalidate();
    Ok(Some(target))
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
fn rename_no_replace(path: &Path, target: &Path, name: &str) -> Result<(), RenameError> {
    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        path,
        rustix::fs::CWD,
        target,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(()),
        Err(error) if error == rustix::io::Errno::EXIST => {
            Err(RenameError::AlreadyExists(name.to_owned()))
        }
        Err(error) => {
            let io_error = std::io::Error::from(error);
            if io_error.kind() == std::io::ErrorKind::AlreadyExists {
                Err(RenameError::AlreadyExists(name.to_owned()))
            } else {
                Err(RenameError::Io(io_error))
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
fn rename_no_replace(path: &Path, target: &Path, name: &str) -> Result<(), RenameError> {
    match std::fs::symlink_metadata(target) {
        Ok(_) => return Err(RenameError::AlreadyExists(name.to_owned())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(RenameError::Io(error)),
    }
    match std::fs::rename(path, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(RenameError::AlreadyExists(name.to_owned()))
        }
        Err(error) => Err(RenameError::Io(error)),
    }
}
