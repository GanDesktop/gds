//! Local file opening, `.desktop` entry trust/launch workflows, and recent-file recording.

use std::path::PathBuf;

use gds::service::desktop::{
    ApprovalOutcome, AuthorizedDesktopEntry, Desktop, DesktopEntryError, DesktopEntryFile,
    DesktopEntryKind, OpenContext, OpenMode, OpenOutcome, TrustMutation, entry as desktop_entry,
};
use gds::ui::IconName;

use super::super::{navigation::Navigator, state::model::ConfirmOptions};
use super::lifecycle::{Lifecycle, sanitize_preview_name};
use crate::{
    entities::{
        file::directory,
        location::{Location, scheme},
    },
    shared::i18n,
};

/// Whether opening a local file should add it to the desktop `recently-used.xbel` list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RecentPolicy {
    Record,
    Skip,
}

impl Lifecycle<'_> {
    pub(in crate::pages::workspace) fn open_file(&self, path: PathBuf, mode: OpenMode) {
        self.open_file_with_policy(path, mode, RecentPolicy::Record);
    }

    pub(super) fn open_file_with_policy(
        &self,
        path: PathBuf,
        mode: OpenMode,
        recent: RecentPolicy,
    ) {
        let scope = self.0.scope();
        let cancel = scope.token();
        let record_path = path.clone();
        let desktop =
            Desktop::new(scope).with_mime_database(directory::MimeGeneration::current().dataset());
        self.0.work(
            "Open file",
            async move {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Ok(OpenOutcome::Cancelled),
                    result = desktop.open_file(&path, mode) => {
                        result.map_err(|error| error.to_string())
                    }
                }
            },
            move |ctx, result| match result {
                Ok(OpenOutcome::Opened) if recent == RecentPolicy::Record => {
                    Lifecycle(ctx).record_recent_file(record_path);
                }
                Ok(OpenOutcome::Opened | OpenOutcome::Cancelled) => {}
                Err(error) => ctx.report_notice(error),
            },
        );
    }

    pub(in crate::pages::workspace) fn open_desktop_entry(&self, path: PathBuf, new_tab: bool) {
        let preferred_locale =
            gds::app::Gds::try_current().map(|gds| gds.i18n().language().locale());
        let inspect_path = path.clone();
        self.0.blocking(
            "Inspect desktop entry",
            move || Ok(DesktopEntryFile::from_path(&inspect_path, preferred_locale)),
            move |ctx, result| {
                let Ok(parsed) = result else {
                    return;
                };
                match parsed {
                    Ok(entry) => match entry.authorize_trusted() {
                        Ok(authorized) => {
                            Lifecycle(ctx).execute_desktop_entry(authorized, new_tab);
                        }
                        Err(untrusted) => {
                            Lifecycle(ctx).confirm_untrusted_desktop_entry(untrusted, new_tab);
                        }
                    },
                    Err(
                        DesktopEntryError::Hidden(_)
                        | DesktopEntryError::UnsupportedType { .. }
                        | DesktopEntryError::Parse { .. }
                        | DesktopEntryError::MissingName(_)
                        | DesktopEntryError::MissingExec(_)
                        | DesktopEntryError::InvalidUrl(_),
                    ) => {
                        Lifecycle(ctx).open_file(path, OpenMode::ChooseApplication);
                    }
                    Err(error) => ctx.report_notice(error.to_string()),
                }
            },
        );
    }

    pub(in crate::pages::workspace) fn set_desktop_entry_trusted(
        &self,
        path: PathBuf,
        allow: bool,
    ) {
        let refresh_path = path.clone();
        self.0.blocking(
            if allow {
                "Allow desktop entry launch"
            } else {
                "Disallow desktop entry launch"
            },
            move || {
                let result = if allow {
                    desktop_entry::make_executable(&path)
                } else {
                    desktop_entry::clear_executable(&path)
                };
                result.map_err(|error| error.to_string())
            },
            move |ctx, result| match result {
                Ok(()) => Lifecycle(ctx).refresh_affected(&[refresh_path]),
                Err(error) => ctx.report_notice(error),
            },
        );
    }

    fn confirm_untrusted_desktop_entry(&self, entry: DesktopEntryFile, new_tab: bool) {
        let file_name = entry.path().file_name().map_or_else(
            || entry.path().display().to_string(),
            |name| sanitize_preview_name(&name.to_string_lossy()),
        );
        let mut items = vec![gds::t_untracked!(
            "desktop-entry-confirm-name",
            name = entry.name().to_owned()
        )];
        match entry.kind() {
            DesktopEntryKind::Application(app) => {
                items.push(gds::t_untracked!(
                    "desktop-entry-confirm-command",
                    command = entry.target_preview()
                ));
                if let Some(dir) = app.working_dir.as_deref() {
                    items.push(gds::t_untracked!(
                        "desktop-entry-confirm-workdir",
                        dir = dir.display().to_string()
                    ));
                }
            }
            DesktopEntryKind::Link(_) => {
                items.push(gds::t_untracked!(
                    "desktop-entry-confirm-url",
                    url = entry.target_preview()
                ));
            }
        }
        let reviewed = entry;
        let weak = self.0.downgrade();
        self.0.confirm_with_options(
            i18n::text_untracked("desktop-entry-untrusted-title"),
            gds::t_untracked!("desktop-entry-untrusted-message", file = file_name),
            i18n::text_untracked("desktop-entry-untrusted-continue"),
            ConfirmOptions {
                icon: Some(IconName::TriangleAlert),
                primary_icon: Some(IconName::Play),
                destructive: false,
                items,
                overflow_count: 0,
            },
            move || {
                let Some(ctx) = weak.upgrade() else {
                    return;
                };
                let preferred_locale =
                    gds::app::Gds::try_current().map(|gds| gds.i18n().language().locale());
                let entry_to_verify = reviewed.clone();
                ctx.blocking(
                    "Verify desktop entry",
                    move || {
                        entry_to_verify
                            .reverify_approved(TrustMutation::MarkExecutable, preferred_locale)
                            .map_err(|error| error.to_string())
                    },
                    move |ctx, result| match result {
                        Ok(ApprovalOutcome::Authorized(authorized)) => {
                            Lifecycle(ctx).execute_desktop_entry(authorized, new_tab);
                        }
                        Ok(ApprovalOutcome::Changed(fresh)) => {
                            Lifecycle(ctx).confirm_untrusted_desktop_entry(*fresh, new_tab);
                        }
                        Err(error) => ctx.report_notice(error),
                    },
                );
            },
        );
    }

    fn execute_desktop_entry(&self, authorized: AuthorizedDesktopEntry, new_tab: bool) {
        enum LinkOutcome {
            Navigate(Location),
            OpenLocalFile(PathBuf),
            Launched(OpenOutcome),
        }

        let scope = self.0.scope();
        let cancel = scope.token();
        let refresh_path = authorized.entry().path().to_path_buf();
        let refresh_on_finish = authorized.marked_executable();

        self.0.work(
            "Launch desktop entry",
            async move {
                let desktop = Desktop::new(scope.clone());
                if let DesktopEntryKind::Link(link) = authorized.entry().kind() {
                    let parsed_location = scheme::parse(&link.url).ok();
                    let resolved_action = match parsed_location {
                        Some(Location::Directory(raw_path)) => {
                            let target_path = PathBuf::from(&raw_path);
                            let probe = target_path.clone();
                            let meta = scope
                                .spawn_blocking_named("Inspect desktop link target", move || {
                                    std::fs::metadata(&probe)
                                })
                                .await
                                .ok()
                                .and_then(Result::ok);
                            match meta {
                                Some(m) if m.is_dir() => {
                                    Some(LinkOutcome::Navigate(Location::Directory(raw_path)))
                                }
                                Some(m)
                                    if m.is_file()
                                        && !desktop_entry::is_desktop_file(&target_path) =>
                                {
                                    Some(LinkOutcome::OpenLocalFile(target_path))
                                }
                                _ => None,
                            }
                        }
                        Some(location) => Some(LinkOutcome::Navigate(location)),
                        None => None,
                    };
                    if let Some(action) = resolved_action {
                        return Ok(action);
                    }
                }

                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Ok(LinkOutcome::Launched(OpenOutcome::Cancelled)),
                    result = desktop.launch_desktop_entry(&authorized, OpenContext::default()) => {
                        result
                            .map(LinkOutcome::Launched)
                            .map_err(|error| error.to_string())
                    }
                }
            },
            move |ctx, result| {
                if refresh_on_finish {
                    Lifecycle(ctx).refresh_affected(&[refresh_path]);
                }
                match result {
                    Ok(LinkOutcome::Navigate(location)) => {
                        let navigator = Navigator(ctx);
                        if new_tab {
                            navigator.new_tab(Some(location));
                        } else {
                            navigator.open(location);
                        }
                    }
                    Ok(LinkOutcome::OpenLocalFile(file_path)) => {
                        Lifecycle(ctx).open_file(file_path, OpenMode::DefaultApplication);
                    }
                    Ok(LinkOutcome::Launched(OpenOutcome::Opened | OpenOutcome::Cancelled)) => {}
                    Err(error) => ctx.report_notice(error),
                }
            },
        );
    }

    fn record_recent_file(&self, path: PathBuf) {
        let mime = directory::MimeGeneration::current();
        self.0.blocking(
            "Record recent file",
            move || {
                let mime = directory::Entry::inspect_in(&mime, &path)
                    .ok()
                    .and_then(|entry| {
                        entry
                            .details
                            .display_content()
                            .and_then(|c| c.mime.as_ref().map(|m| m.to_string()))
                    });
                if let Err(error) = gds::service::desktop::recent_files::record_default(
                    &path,
                    mime.as_deref(),
                    "GDS Files",
                    "'gds-files' %u",
                ) {
                    tracing::debug!(%error, "failed to record recently-used.xbel entry");
                }
                Ok(())
            },
            |ctx, _| {
                Navigator(ctx).refresh_location(&Location::Recent);
            },
        );
    }
}
