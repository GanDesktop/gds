//! Discovery and instantiation of FreeDesktop `XDG_TEMPLATES_DIR` document templates.

use super::super::snapshot::Snapshot;
use super::names;
use gds::persistence::regular_file::{self, SymlinkPolicy};
use std::{
    ffi::OsString,
    fs::{self, OpenOptions},
    io::{self, Write as _},
    path::{Path, PathBuf},
};
use tokio_util::sync::CancellationToken;

const MAX_TEMPLATES: usize = 32;
const MAX_NAME_ATTEMPTS: u32 = 10_000;
const COPY_CHUNK_BYTES: usize = 64 * 1024;

/// One discoverable regular-file template from `XDG_TEMPLATES_DIR`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Template {
    pub label: String,
    pub path: PathBuf,
    pub file_name: OsString,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("operation cancelled")]
    Cancelled,
    #[error(transparent)]
    Task(#[from] gds::service::task_manager::Error),
    #[error(transparent)]
    Name(#[from] names::NameError),
    #[error("template is not a regular file: {path}")]
    NotAFile { path: PathBuf },
    #[error("no unused name was found for {name} in {directory}")]
    Exhausted { directory: PathBuf, name: String },
    #[error("cannot create {path}: {source}")]
    Filesystem {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{operation}; also failed to clean up template staging directory {path}: {source}")]
    StagingCleanup {
        path: PathBuf,
        #[source]
        source: io::Error,
        operation: Box<Self>,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct Created {
    pub path: PathBuf,
    pub snapshot: Option<Snapshot>,
    /// Non-fatal post-creation warnings (such as failing to preserve template xattrs/tags or
    /// clean up an empty staging directory after atomic publish).
    pub warnings: Vec<String>,
}

pub(crate) struct Request {
    pub template: PathBuf,
    pub directory: PathBuf,
}

/// Resolve the user's `XDG_TEMPLATES_DIR`, treating `$HOME` itself as disabled
/// per the `xdg-user-dirs` convention.
pub(crate) fn user_template_dir() -> Option<PathBuf> {
    let dirs = directories::UserDirs::new()?;
    let template = dirs.template_dir()?;
    let home = dirs.home_dir();
    if is_same_directory(template, home) || !template.is_dir() {
        return None;
    }
    Some(template.to_path_buf())
}

fn is_same_directory(candidate: &Path, home: &Path) -> bool {
    if candidate == home {
        return true;
    }
    match (fs::canonicalize(candidate), fs::canonicalize(home)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Discover regular-file templates directly inside `directory`.
pub(crate) fn discover(directory: &Path) -> Vec<Template> {
    let Ok(entries) = fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut templates = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let bytes = file_name.as_encoded_bytes();
        if bytes.starts_with(b".") || bytes.ends_with(b"~") {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let label = file_name.to_string_lossy().into_owned();
        templates.push(Template {
            label,
            path,
            file_name,
        });
    }
    templates.sort_by(|a, b| {
        a.label
            .to_lowercase()
            .cmp(&b.label.to_lowercase())
            .then_with(|| a.file_name.cmp(&b.file_name))
    });
    templates.truncate(MAX_TEMPLATES);
    templates
}

/// Discover templates from the user's configured `XDG_TEMPLATES_DIR`.
pub(crate) fn discover_user() -> Vec<Template> {
    user_template_dir()
        .map(|directory| discover(&directory))
        .unwrap_or_default()
}

impl Request {
    /// Copy `self.template` into `self.directory` using a free conflict-safe filename.
    ///
    /// # Errors
    /// Rejects non-file templates or invalid names and reports filesystem failures.
    #[cfg(test)]
    pub fn execute(self) -> Result<Created, Error> {
        self.execute_cancellable(&CancellationToken::new())
    }

    /// Stage `self.template` privately inside `self.directory`, preserving tags and permissions,
    /// honouring `cancel` across copy chunks, and atomically publishing without overwriting.
    ///
    /// # Errors
    /// Rejects non-file templates (including FIFOs, directories, and devices) or invalid names,
    /// stops on cancellation, and reports filesystem or staging-cleanup failures.
    pub fn execute_cancellable(self, cancel: &CancellationToken) -> Result<Created, Error> {
        if cancel.is_cancelled() {
            return Err(Error::Cancelled);
        }
        let base_name = self.template.file_name().ok_or_else(|| Error::NotAFile {
            path: self.template.clone(),
        })?;
        names::validate(base_name)?;

        let mut opened =
            regular_file::open(&self.template, SymlinkPolicy::Follow).map_err(|source| {
                if matches!(
                    source.kind(),
                    io::ErrorKind::InvalidInput | io::ErrorKind::IsADirectory
                ) {
                    Error::NotAFile {
                        path: self.template.clone(),
                    }
                } else {
                    Error::Filesystem {
                        path: self.template.clone(),
                        source,
                    }
                }
            })?;

        let staging_dir = tempfile::Builder::new()
            .prefix(".gds-template-")
            .tempdir_in(&self.directory)
            .map_err(|source| Error::Filesystem {
                path: self.directory.clone(),
                source,
            })?;
        let staged_path = staging_dir.path().join(base_name);

        let mut warnings = Vec::new();
        let stage_result: Result<(), Error> = (|| {
            let mut target = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&staged_path)
                .map_err(|source| Error::Filesystem {
                    path: staged_path.clone(),
                    source,
                })?;

            let mut buffer = vec![0u8; COPY_CHUNK_BYTES];
            loop {
                let count =
                    match super::super::read_interruptible(&mut opened.file, &mut buffer, cancel)
                        .map_err(|source| Error::Filesystem {
                            path: self.template.clone(),
                            source,
                        })? {
                        super::super::ReadOutcome::Bytes(0) => break,
                        super::super::ReadOutcome::Bytes(count) => count,
                        super::super::ReadOutcome::Cancelled => return Err(Error::Cancelled),
                    };
                if cancel.is_cancelled() {
                    return Err(Error::Cancelled);
                }
                target
                    .write_all(&buffer[..count])
                    .map_err(|source| Error::Filesystem {
                        path: staged_path.clone(),
                        source,
                    })?;
            }
            target.flush().map_err(|source| Error::Filesystem {
                path: staged_path.clone(),
                source,
            })?;

            // Preserve extended attributes / tags from the validated open template descriptor
            // before restoring permissions (which may be read-only).
            if let Err(error) = gds::service::file_tags::copy_from(&opened.file, &staged_path) {
                tracing::warn!(
                    template = %self.template.display(),
                    staged = %staged_path.display(),
                    %error,
                    "failed to preserve extended attributes from template"
                );
                warnings.push(format!("Could not preserve template tags: {error}"));
            }

            target
                .set_permissions(opened.metadata.permissions())
                .map_err(|source| Error::Filesystem {
                    path: staged_path.clone(),
                    source,
                })?;
            drop(target);
            Ok(())
        })();

        if let Err(operation) = stage_result {
            return Err(close_staging_on_error(staging_dir, operation));
        }

        let destination = match self.publish_staged(&staged_path, base_name, cancel) {
            Ok(destination) => destination,
            Err(operation) => return Err(close_staging_on_error(staging_dir, operation)),
        };

        let staging_path = staging_dir.path().to_path_buf();
        if let Err(error) = staging_dir.close() {
            tracing::warn!(
                staging = %staging_path.display(),
                destination = %destination.display(),
                %error,
                "failed to clean up template staging directory after publish"
            );
            warnings.push(format!(
                "Could not clean up temporary staging folder {}: {error}",
                staging_path.display()
            ));
        }

        let snapshot = Snapshot::capture(&destination).ok();
        Ok(Created {
            path: destination,
            snapshot,
            warnings,
        })
    }

    fn publish_staged(
        &self,
        staged_path: &Path,
        base_name: &std::ffi::OsStr,
        cancel: &CancellationToken,
    ) -> Result<PathBuf, Error> {
        for attempt in 1..=MAX_NAME_ATTEMPTS {
            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }
            let name = if attempt == 1 {
                base_name.to_os_string()
            } else {
                names::numbered(base_name, attempt)
            };
            let candidate = self.directory.join(&name);
            match publish_no_replace(staged_path, &candidate) {
                Ok(()) => return Ok(candidate),
                Err(PublishError::AlreadyExists) => continue,
                Err(PublishError::Io(source)) => {
                    return Err(Error::Filesystem {
                        path: candidate,
                        source,
                    });
                }
            }
        }
        Err(Error::Exhausted {
            directory: self.directory.clone(),
            name: base_name.to_string_lossy().escape_debug().to_string(),
        })
    }

    pub fn spawn(
        self,
        tasks: &gds::service::task_manager::Scope,
        cancel: CancellationToken,
    ) -> gds::service::task_manager::Task<Result<Created, Error>> {
        tasks.spawn_blocking_named("Create file from template", move || {
            self.execute_cancellable(&cancel)
        })
    }
}

enum PublishError {
    AlreadyExists,
    Io(io::Error),
}

fn publish_no_replace(staged_path: &Path, candidate: &Path) -> Result<(), PublishError> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use rustix::{
            fs::{CWD, RenameFlags, renameat_with},
            io::Errno,
        };
        match renameat_with(CWD, staged_path, CWD, candidate, RenameFlags::NOREPLACE) {
            Ok(()) => return Ok(()),
            Err(Errno::EXIST) => return Err(PublishError::AlreadyExists),
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {}
            Err(error) => return Err(PublishError::Io(error.into())),
        }
    }
    match fs::hard_link(staged_path, candidate) {
        Ok(()) => {
            // Best-effort unlink of staged name; staging_dir.close() will report any leftover error.
            let _ = fs::remove_file(staged_path);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(PublishError::AlreadyExists)
        }
        Err(error) => Err(PublishError::Io(error)),
    }
}

fn close_staging_on_error(staging_dir: tempfile::TempDir, operation: Error) -> Error {
    let path = staging_dir.path().to_path_buf();
    match staging_dir.close() {
        Ok(()) => operation,
        Err(source) => Error::StagingCleanup {
            path,
            source,
            operation: Box::new(operation),
        },
    }
}

#[cfg(test)]
mod tests;
