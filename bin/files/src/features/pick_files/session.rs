//! Selection and filter state independent of the picker window.
use super::{
    Filter, Options, Outcome,
    model::{OutcomeSlot, PickerMode},
};
use crate::entities::file::directory::{Entry, MimeGeneration};
use gds::service::desktop::protocol::chooser;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ValidationFailure {
    pub message_id: &'static str,
    pub detail: Option<String>,
}

impl ValidationFailure {
    pub(crate) const fn new(message_id: &'static str) -> Self {
        Self {
            message_id,
            detail: None,
        }
    }

    pub(crate) fn with_detail(message_id: &'static str, detail: impl Into<String>) -> Self {
        Self {
            message_id,
            detail: Some(detail.into()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActivatedPath {
    Directory,
    File,
}

/// Inspect an activated picker row path off the UI thread.
///
/// # Errors
/// Returns [`ValidationFailure`] when the path is missing or is neither a directory nor a regular file.
pub(crate) fn inspect_activated_path(path: &Path) -> Result<ActivatedPath, ValidationFailure> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => Ok(ActivatedPath::Directory),
        Ok(metadata) if metadata.is_file() => Ok(ActivatedPath::File),
        Ok(_) => Err(ValidationFailure::new("picker-not-file")),
        Err(error) => Err(ValidationFailure::with_detail(
            "picker-missing",
            error.to_string(),
        )),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SaveDecision {
    Ready(Vec<PathBuf>),
    ConfirmOverwrite(Vec<PathBuf>),
}

/// Resolve and inspect save targets off the UI thread.
///
/// # Errors
/// Returns [`ValidationFailure`] when save targets cannot be allocated or point to a directory.
pub(crate) fn prepare_save_targets(
    mode: &chooser::Mode,
    mut paths: Vec<PathBuf>,
) -> Result<SaveDecision, ValidationFailure> {
    if let chooser::Mode::SaveFiles { names } = mode {
        let [folder] = paths.as_slice() else {
            return Err(ValidationFailure::new("picker-select-directory"));
        };
        paths = super::targets::unique(folder, names)
            .map_err(|error| ValidationFailure::with_detail("picker-missing", error.to_string()))?;
        return Ok(SaveDecision::Ready(paths));
    }
    if paths.iter().any(|path| path.is_dir()) {
        return Err(ValidationFailure::new("picker-not-file"));
    }
    let occupied = paths
        .iter()
        .try_fold(false, |occupied, path| {
            super::targets::occupied(path).map(|current| occupied || current)
        })
        .map_err(|error| ValidationFailure::with_detail("picker-missing", error.to_string()))?;
    if occupied {
        Ok(SaveDecision::ConfirmOverwrite(paths))
    } else {
        Ok(SaveDecision::Ready(paths))
    }
}

#[derive(Clone)]
pub(crate) struct SelectionCheck {
    mime: MimeGeneration,
    options: Arc<Options>,
    active_filter: usize,
    accepted_in_table: Vec<PathBuf>,
}

impl SelectionCheck {
    /// Validate candidate selection paths against filesystem metadata and the active filter group.
    ///
    /// # Errors
    /// Returns [`ValidationFailure`] when the selection count, entry kind, or filter match is invalid.
    pub(crate) fn validate(&self, paths: &[PathBuf]) -> Result<(), ValidationFailure> {
        match self.options.mode() {
            PickerMode::SaveFile => {
                if paths.len() != 1 {
                    return Err(ValidationFailure::new("picker-select-file"));
                }
                for path in paths {
                    if path.is_dir() || !path.parent().is_some_and(Path::is_dir) {
                        return Err(ValidationFailure::new("picker-not-file"));
                    }
                }
                Ok(())
            }
            PickerMode::SaveFiles { .. } => {
                if paths.is_empty() {
                    return Err(ValidationFailure::new("picker-select-directory"));
                }
                for path in paths {
                    if path.is_dir() || !path.parent().is_some_and(Path::is_dir) {
                        return Err(ValidationFailure::new("picker-not-file"));
                    }
                }
                Ok(())
            }
            PickerMode::Open {
                directory,
                allow_mixed,
                multiple,
            } => {
                if paths.is_empty() || (!multiple && paths.len() != 1) {
                    return Err(ValidationFailure::new(if directory {
                        "picker-select-directory"
                    } else {
                        "picker-select-file"
                    }));
                }
                for path in paths {
                    let is_directory = match std::fs::metadata(path) {
                        Ok(metadata)
                            if ((directory || allow_mixed) && metadata.is_dir())
                                || (!directory && metadata.is_file()) =>
                        {
                            metadata.is_dir()
                        }
                        Ok(_) => {
                            return Err(ValidationFailure::new(if directory {
                                "picker-not-directory"
                            } else {
                                "picker-not-file"
                            }));
                        }
                        Err(error) => {
                            return Err(ValidationFailure::with_detail(
                                "picker-missing",
                                error.to_string(),
                            ));
                        }
                    };
                    if !is_directory
                        && !self.accepted_in_table.contains(path)
                        && !self
                            .options
                            .matches_type_in(&self.mime, self.active_filter, path, None)
                    {
                        return Err(ValidationFailure::new("picker-filter-mismatch"));
                    }
                }
                Ok(())
            }
        }
    }
}

/// The visible file projection of one filter group.
///
/// Every tab keeps a copy so a directory read projects its fresh entries
/// through the same filter instead of replacing a narrowed list with the whole
/// folder.
#[derive(Clone)]
pub(crate) struct Projection {
    options: Arc<Options>,
    active_filter: usize,
}

impl Projection {
    /// Whether an entry belongs in the list: every folder stays visible and
    /// navigable, files have to match the active group.
    pub(crate) fn keeps(&self, entry: &Entry) -> bool {
        Self::is_directory(entry)
            || (!self.options.directory
                && self.options.matches_type_in(
                    &entry.mime_generation,
                    self.active_filter,
                    &entry.path,
                    entry
                        .details
                        .display_content()
                        .and_then(|content| content.mime.as_deref()),
                ))
    }

    /// Whether the active group narrows files at all.
    pub(crate) fn narrows(&self) -> bool {
        self.options
            .filters
            .get(self.active_filter)
            .is_some_and(Filter::narrows)
    }

    /// Whether an entry is a folder, following a link only for navigation.
    pub(crate) fn is_directory(entry: &Entry) -> bool {
        entry.is_directory_target()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ChoiceControl {
    pub id: String,
    pub label: String,
    pub options: Vec<(String, String)>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ActivatedFile {
    PopulateSaveName(Option<String>),
    Confirm,
    Ignore,
}

#[derive(Debug)]
pub(crate) enum AcceptPlan {
    Save {
        mode: chooser::Mode,
        target: PathBuf,
    },
    SaveFiles {
        mode: chooser::Mode,
        folder: PathBuf,
    },
    Open {
        paths: Vec<PathBuf>,
    },
}

enum OutputPayload {
    Portal(chooser::Result),
    Cli {
        paths: Vec<PathBuf>,
        read_only: bool,
        filter_index: usize,
    },
}

/// Frozen, `Send` picker response ready to be written to stdout off the UI thread
/// without holding a workspace state borrow.
pub(crate) struct PendingOutput {
    payload: OutputPayload,
    outcome_slot: Option<OutcomeSlot>,
}

impl PendingOutput {
    /// Emit the frozen picker response to stdout and record the terminal [`Outcome`].
    ///
    /// # Errors
    /// Reports path canonicalization, serialization, or stdout write failures.
    pub(crate) fn write_stdout(self) -> Result<(), super::model::Error> {
        let stdout = std::io::stdout().lock();
        self.write_to(stdout)
    }

    pub(super) fn write_to(self, writer: impl std::io::Write) -> Result<(), super::model::Error> {
        let written = match &self.payload {
            OutputPayload::Portal(result) => super::model::write_portal_result(writer, result),
            OutputPayload::Cli {
                paths,
                read_only,
                filter_index,
            } => super::model::write_selections(writer, paths, *read_only, *filter_index),
        };
        let outcome = match &written {
            Ok(()) => Outcome::Confirmed,
            Err(_) => Outcome::Failed,
        };
        if let Some(slot) = &self.outcome_slot {
            slot.record(outcome);
        }
        written
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum SessionPhase {
    #[default]
    Idle,
    Submitting,
    /// A confirmed selection is being written and must only be reported once.
    Completing,
    Finished(Outcome),
}

pub(crate) struct Session {
    options: Arc<Options>,
    active_filter: usize,
    read_only: bool,
    choices: Vec<chooser::Choice>,
    /// Lossless spelling retained while the filename input still displays this name.
    save_name: Option<OsString>,
    phase: SessionPhase,
}

impl Session {
    pub(crate) fn new(options: Options) -> Self {
        let choices = options
            .portal
            .as_ref()
            .map(|request| request.choices.clone())
            .unwrap_or_default();
        let save_name = options
            .portal
            .as_ref()
            .and_then(|request| match &request.mode {
                chooser::Mode::Save { name } => Some(
                    request
                        .current_file
                        .as_ref()
                        .and_then(|file| Path::new(file).file_name())
                        .unwrap_or(name)
                        .to_owned(),
                ),
                _ => None,
            });
        Self {
            save_name,
            read_only: options.read_only,
            choices,
            options: Arc::new(options),
            active_filter: 0,
            phase: SessionPhase::Idle,
        }
    }

    pub(crate) fn allows_multiple(&self) -> bool {
        self.options.multiple
    }

    pub(crate) fn shows_save_name_input(&self) -> bool {
        matches!(self.options.mode(), PickerMode::SaveFile)
    }

    pub(crate) fn is_busy(&self) -> bool {
        !matches!(self.phase, SessionPhase::Idle)
    }

    pub(crate) fn supports_read_only(&self) -> bool {
        match self.options.mode() {
            PickerMode::Open { directory, .. } => !directory,
            PickerMode::SaveFile | PickerMode::SaveFiles { .. } => false,
        }
    }

    pub(crate) fn accept_label_parts(&self) -> (Option<&str>, &'static str) {
        let custom = self
            .options
            .portal
            .as_ref()
            .and_then(|portal| portal.accept_label.as_deref());
        let fallback_id = match self.options.mode() {
            PickerMode::SaveFile | PickerMode::SaveFiles { .. } => "picker-save",
            PickerMode::Open {
                directory: true, ..
            } => "picker-confirm-directory",
            PickerMode::Open {
                directory: false, ..
            } => "picker-confirm",
        };
        (custom, fallback_id)
    }

    pub(crate) fn initial_save_name(&self) -> Option<String> {
        self.save_name
            .as_ref()
            .map(|name| name.to_string_lossy().into_owned())
    }

    /// Resolve double-clicking a regular file in the picker list.
    ///
    /// Single-file save mode populates the filename input and never submits;
    /// directory-selection modes (`SaveFiles` and directory open) ignore regular files;
    /// file-open mode confirms selection.
    pub(crate) fn handle_activated_file(&mut self, path: &Path) -> ActivatedFile {
        match self.options.mode() {
            PickerMode::Open {
                directory: false, ..
            } => ActivatedFile::Confirm,
            PickerMode::Open {
                directory: true, ..
            }
            | PickerMode::SaveFiles { .. } => ActivatedFile::Ignore,
            PickerMode::SaveFile => {
                let display = path.file_name().map(|name| {
                    self.save_name = Some(name.to_os_string());
                    name.to_string_lossy().into_owned()
                });
                ActivatedFile::PopulateSaveName(display)
            }
        }
    }

    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub(crate) fn set_read_only(&mut self, read_only: bool) -> bool {
        if !self.supports_read_only() || self.read_only == read_only {
            return false;
        }
        self.read_only = read_only;
        true
    }

    pub(crate) fn choice_controls(&self) -> Vec<ChoiceControl> {
        self.choices
            .iter()
            .map(|choice| ChoiceControl {
                id: choice.id.clone(),
                label: choice.label.clone(),
                options: choice.options.clone(),
            })
            .collect()
    }

    pub(crate) fn choice_selected(&self, id: &str) -> Option<&str> {
        self.choices
            .iter()
            .find(|choice| choice.id == id)
            .map(|choice| choice.selected.as_str())
    }

    pub(crate) fn set_choice(&mut self, id: &str, value: &str) -> bool {
        let Some(choice) = self.choices.iter_mut().find(|choice| choice.id == id) else {
            return false;
        };
        if choice.selected == value {
            return false;
        }
        choice.selected = value.to_owned();
        true
    }

    pub(crate) fn accepts_entry(&self, entry: &Entry) -> bool {
        if Projection::is_directory(entry) {
            self.options.directory || self.options.allow_mixed
        } else {
            !self.options.directory
                && self.options.matches_type_in(
                    &entry.mime_generation,
                    self.active_filter,
                    &entry.path,
                    entry
                        .details
                        .display_content()
                        .and_then(|content| content.mime.as_deref()),
                )
        }
    }

    pub(crate) fn resolve_candidates(
        &self,
        typed_save: &str,
        current_dir: Option<&Path>,
        selected: &[Option<&Entry>],
    ) -> Option<Vec<PathBuf>> {
        if self.is_busy() {
            return None;
        }

        match self.options.mode() {
            PickerMode::SaveFile => {
                let dir = current_dir?;
                let file_name = if let Some(original) = self.save_name.as_ref()
                    && original.to_string_lossy() == typed_save
                {
                    original.clone()
                } else {
                    OsString::from(typed_save)
                };
                if !Options::valid_name(&file_name) {
                    return None;
                }
                Some(vec![dir.join(file_name)])
            }
            PickerMode::SaveFiles { .. } => {
                if selected.len() > 1 {
                    return None;
                }
                let folder = match selected {
                    [] => current_dir.map(Path::to_path_buf)?,
                    [Some(entry)] if Projection::is_directory(entry) => entry.path.clone(),
                    _ => return None,
                };
                Some(vec![folder])
            }
            PickerMode::Open {
                directory: true,
                multiple,
                ..
            } => {
                if selected.is_empty() {
                    return current_dir.map(|dir| vec![dir.to_path_buf()]);
                }
                if !multiple && selected.len() > 1 {
                    return None;
                }
                let mut dirs = Vec::with_capacity(selected.len());
                for entry in selected {
                    match entry {
                        Some(entry) if Projection::is_directory(entry) => {
                            dirs.push(entry.path.clone());
                        }
                        _ => return None,
                    }
                }
                (!dirs.is_empty()).then_some(dirs)
            }
            PickerMode::Open {
                directory: false,
                multiple,
                ..
            } => {
                if selected.is_empty() || (!multiple && selected.len() > 1) {
                    return None;
                }
                let mut files = Vec::with_capacity(selected.len());
                for entry in selected {
                    match entry {
                        Some(entry) if self.accepts_entry(entry) => {
                            files.push(entry.path.clone());
                        }
                        _ => return None,
                    }
                }
                (!files.is_empty()).then_some(files)
            }
        }
    }

    pub(crate) fn begin_accept(&mut self, candidates: Vec<PathBuf>) -> Option<AcceptPlan> {
        if self.is_busy() {
            return None;
        }
        match self.options.mode() {
            PickerMode::SaveFile => {
                let target = candidates.into_iter().next()?;
                let mode = self
                    .options
                    .portal
                    .as_ref()
                    .map(|portal| portal.mode.clone())
                    .unwrap_or(chooser::Mode::Save {
                        name: OsString::new(),
                    });
                self.phase = SessionPhase::Submitting;
                Some(AcceptPlan::Save { mode, target })
            }
            PickerMode::SaveFiles { names } => {
                let folder = candidates.into_iter().next()?;
                let names = names.to_vec();
                self.phase = SessionPhase::Submitting;
                Some(AcceptPlan::SaveFiles {
                    mode: chooser::Mode::SaveFiles { names },
                    folder,
                })
            }
            PickerMode::Open { .. } => {
                self.phase = SessionPhase::Submitting;
                Some(AcceptPlan::Open { paths: candidates })
            }
        }
    }

    pub(crate) fn begin_validation(&mut self, accepted_in_table: Vec<PathBuf>) -> SelectionCheck {
        if matches!(self.phase, SessionPhase::Idle) {
            self.phase = SessionPhase::Submitting;
        }
        self.selection_check(MimeGeneration::current(), accepted_in_table)
    }

    pub(crate) fn finish_submit(&mut self) {
        if matches!(self.phase, SessionPhase::Submitting) {
            self.phase = SessionPhase::Idle;
        }
    }

    pub(crate) fn mark_completing(&mut self) {
        if !matches!(self.phase, SessionPhase::Finished(_)) {
            self.phase = SessionPhase::Completing;
        }
    }

    pub(crate) fn projection(&self) -> Projection {
        Projection {
            options: Arc::clone(&self.options),
            active_filter: self.active_filter,
        }
    }

    pub(super) fn selection_check(
        &self,
        mime: MimeGeneration,
        accepted_in_table: Vec<PathBuf>,
    ) -> SelectionCheck {
        SelectionCheck {
            mime,
            options: Arc::clone(&self.options),
            active_filter: self.active_filter,
            accepted_in_table,
        }
    }

    pub(super) fn portal_result(&self, paths: &[PathBuf]) -> chooser::Result {
        chooser::Result {
            paths: paths
                .iter()
                .map(|path| path.clone().into_os_string())
                .collect(),
            filter_index: self.active_filter,
            read_only: self.read_only,
            choices: self
                .choices
                .iter()
                .map(|choice| (choice.id.clone(), choice.selected.clone()))
                .collect(),
        }
    }

    fn record_outcome(&mut self, outcome: Outcome) -> bool {
        if matches!(self.phase, SessionPhase::Finished(_)) {
            return false;
        }
        self.phase = SessionPhase::Finished(outcome);
        if let Some(slot) = &self.options.outcome {
            slot.record(outcome);
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn outcome(&self) -> Outcome {
        match self.phase {
            SessionPhase::Finished(outcome) => outcome,
            SessionPhase::Idle | SessionPhase::Submitting | SessionPhase::Completing => {
                Outcome::default()
            }
        }
    }

    /// Freeze the confirmed picker response and mark completion in progress without
    /// performing blocking I/O while workspace state is borrowed.
    ///
    /// Returns `None` if completion or cancellation has already started.
    pub(crate) fn begin_complete(&mut self, paths: Vec<PathBuf>) -> Option<PendingOutput> {
        if matches!(
            self.phase,
            SessionPhase::Completing | SessionPhase::Finished(_)
        ) {
            return None;
        }
        self.phase = SessionPhase::Completing;
        let payload = if self.options.portal.is_some() {
            OutputPayload::Portal(self.portal_result(&paths))
        } else {
            OutputPayload::Cli {
                paths,
                read_only: self.read_only,
                filter_index: self.active_filter,
            }
        };
        Some(PendingOutput {
            payload,
            outcome_slot: self.options.outcome.clone(),
        })
    }

    pub(crate) fn finish_complete(&mut self, outcome: Outcome) {
        self.record_outcome(outcome);
    }

    #[cfg(test)]
    pub(super) fn complete_to(
        &mut self,
        writer: impl std::io::Write,
        paths: &[PathBuf],
    ) -> Result<(), super::model::Error> {
        let Some(pending) = self.begin_complete(paths.to_vec()) else {
            return Ok(());
        };
        let written = pending.write_to(writer);
        let outcome = match &written {
            Ok(()) => Outcome::Confirmed,
            Err(_) => Outcome::Failed,
        };
        self.finish_complete(outcome);
        written
    }

    pub(crate) fn cancel(&mut self) -> bool {
        if matches!(
            self.phase,
            SessionPhase::Completing | SessionPhase::Finished(_)
        ) {
            return false;
        }
        self.record_outcome(Outcome::Cancelled)
    }

    pub(crate) fn filters(&self) -> &[Filter] {
        if self.options.directory {
            &[]
        } else {
            &self.options.filters
        }
    }

    pub(crate) fn active_filter(&self) -> usize {
        self.active_filter
    }

    pub(crate) fn next_filter_index(&self) -> Option<usize> {
        let count = self.filters().len();
        (count > 1).then_some((self.active_filter + 1) % count)
    }

    pub(crate) fn select_filter(&mut self, index: usize) -> bool {
        if index == self.active_filter || index >= self.filters().len() {
            return false;
        }
        self.active_filter = index;
        true
    }
}
