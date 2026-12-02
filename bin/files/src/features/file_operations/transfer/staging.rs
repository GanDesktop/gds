//! Private temporary staging directory lifecycle for atomic local transfers.

#[cfg(target_os = "linux")]
use std::io;
use std::path::{Path, PathBuf};

use super::Error;

pub(super) struct Staging {
    directory: tempfile::TempDir,
}

impl Staging {
    /// # Errors
    /// Reports an unwritable or unavailable destination directory.
    pub(super) fn new(destination: &Path) -> Result<Self, Error> {
        tempfile::Builder::new()
            .prefix(".gds-transfer-")
            .tempdir_in(destination)
            .map(|directory| Self { directory })
            .map_err(|error| Error::filesystem("create staging directory", destination, error))
    }

    pub(super) fn payload(&self) -> PathBuf {
        self.directory.path().join("entry")
    }

    pub(super) fn keep_path(self) -> PathBuf {
        self.directory.keep()
    }

    #[cfg(target_os = "linux")]
    pub(super) fn preserve_after_rollback_failure(
        self,
        destination: &Path,
        conflict: Error,
        rollback_error: io::Error,
    ) -> Error {
        let kept = self.keep_path();
        tracing::error!(
            staged = %kept.display(),
            destination = %destination.display(),
            %rollback_error,
            "could not swap back concurrently modified destination after replacement conflict; preserving staged copy"
        );
        Error::StagingCleanup {
            path: kept,
            source: rollback_error,
            operation: Some(Box::new(conflict)),
        }
    }

    /// # Errors
    /// Reports staging directory cleanup failures after an otherwise successful commit.
    pub(super) fn finish_ok(self) -> Result<(), Error> {
        let path = self.directory.path().to_owned();
        self.directory
            .close()
            .map_err(|source| Error::StagingCleanup {
                path,
                source,
                operation: None,
            })
    }

    /// Cleans up staging after a failed operation, retaining both errors if cleanup also fails.
    pub(super) fn finish_err(self, error: Error) -> Error {
        let path = self.directory.path().to_owned();
        match super::super::make_tree_removable(&path).and_then(|()| self.directory.close()) {
            Ok(()) => error,
            Err(source) => Error::StagingCleanup {
                path,
                source,
                operation: Some(Box::new(error)),
            },
        }
    }
}
