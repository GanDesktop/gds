//! XDG Portal `FileChooser` / `OpenURI` routing, import conflict preview, and scoped RSVP delivery.

use std::path::PathBuf;

use gds::{
    app::Gds,
    service::{
        desktop::{Desktop, OpenContext},
        task_manager::Scope,
    },
    ui::notifications,
};
use zgui::{
    platform::{ClipboardKind, ClipboardMime},
    prelude::*,
};

use super::{CalendarController, CalendarView, SelectedEvent, Subpage, storage};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::entities::activation_token_from_env;
use crate::entities::{
    IcsDocument, ImportConflict, MIME_ICAL_UTF8, MIME_TEXT_UTF8, PaletteAction, PaletteItem,
    PartStat, StoreError, build_palette_items, detect_import_conflicts,
};

/// Opens a native XDG `FileChooser` dialog filtered for `.ics` and `.vcs` calendar files.
///
/// Returns `Ok(None)` when the user cancels or on platforms without the Linux/FreeBSD portal.
///
/// # Errors
/// Returns an error if the portal request fails or returns a non-local URI.
pub async fn pick_open_calendar_file() -> anyhow::Result<Option<PathBuf>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
        let request = SelectedFiles::open_file()
            .title("Import Calendar (.ics / .vcs)")
            .filter(
                FileFilter::new("Calendar files (*.ics, *.vcs)")
                    .glob("*.ics")
                    .glob("*.vcs")
                    .mimetype("text/calendar")
                    .mimetype("text/x-vcalendar"),
            )
            .send()
            .await?;
        match request.response() {
            Ok(files) => files
                .uris()
                .first()
                .map(|uri| {
                    gds::service::desktop::file_uri::parse_strict_local_file_url(uri.as_str())
                        .ok_or_else(|| anyhow::anyhow!("Expected a local calendar file"))
                })
                .transpose(),
            Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        Ok(None)
    }
}

/// Opens a native XDG `FileChooser` save dialog filtered for `.ics` files.
///
/// Returns `Ok(None)` when the user cancels or on platforms without the Linux/FreeBSD portal.
///
/// # Errors
/// Returns an error if the portal request fails or returns a non-local URI.
pub async fn pick_save_calendar_file(
    title: &str,
    suggested_name: &str,
) -> anyhow::Result<Option<PathBuf>> {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use ashpd::desktop::file_chooser::{FileFilter, SelectedFiles};
        let request = SelectedFiles::save_file()
            .title(title)
            .current_name(suggested_name)
            .filter(
                FileFilter::new("iCalendar (*.ics)")
                    .glob("*.ics")
                    .mimetype("text/calendar"),
            )
            .send()
            .await?;
        match request.response() {
            Ok(files) => files
                .uris()
                .first()
                .map(|uri| {
                    gds::service::desktop::file_uri::parse_strict_local_file_url(uri.as_str())
                        .ok_or_else(|| anyhow::anyhow!("Expected a local file path"))
                })
                .transpose(),
            Err(ashpd::Error::Response(ashpd::desktop::ResponseError::Cancelled)) => Ok(None),
            Err(error) => Err(error.into()),
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (title, suggested_name);
        Ok(None)
    }
}

/// Routes an external URI (`https://`, `mailto:`, OAuth2 authorization URL) through the XDG
/// `OpenURI` portal with the session Wayland activation token, falling back to `open::that_detached`
/// when no portal is available.
///
/// # Errors
/// Returns an error if both the portal and fallback desktop opener fail.
pub async fn open_external_uri(scope: Scope, url: String) -> Result<(), String> {
    let context = OpenContext {
        parent_window: None,
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        activation_token: activation_token_from_env(),
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        activation_token: None,
    };
    match Desktop::new(scope)
        .open_uri_with_context(&url, context)
        .await
    {
        Ok(_) => Ok(()),
        Err(_) => open::that_detached(&url).map_err(|err| err.to_string()),
    }
}

/// Builds an RFC 6068 `mailto:` URI pre-filled with the RSVP status and event summary.
#[must_use]
pub fn build_rsvp_mailto_url(organizer_email: &str, summary: &str, status: PartStat) -> String {
    let verb = match status {
        PartStat::Accepted => "Accepted",
        PartStat::Tentative => "Tentative",
        PartStat::Declined => "Declined",
        PartStat::NeedsAction => "Pending",
    };
    let subject = format!("{verb}: {summary}");
    let body = format!(
        "I have responded \"{verb}\" to \"{summary}\".\n\n\
         Attach or paste the iTIP METHOD:REPLY (.ics) from GDS Calendar if needed."
    );
    format!(
        "mailto:{}?subject={}&body={}",
        percent_encode_component(organizer_email.trim().trim_start_matches("mailto:")),
        percent_encode_component(&subject),
        percent_encode_component(&body),
    )
}

fn percent_encode_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for byte in raw.bytes() {
        let unreserved = byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~');
        if unreserved || byte == b'@' {
            out.push(byte as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

impl CalendarController {
    /// Opens the XDG `FileChooser` to import `.ics`/`.vcs`, or loads the sample invitation in
    /// headless E2E mode.
    pub fn open_import_file_picker(self) {
        if self.is_headless() {
            self.open_sample_invitation_import();
            return;
        }
        let Some(gds) = Gds::try_current() else {
            self.open_sample_invitation_import();
            return;
        };
        drop(gds.tasks().spawn_ui(
            "Open Calendar Import Picker",
            pick_open_calendar_file(),
            move |result| match result {
                Ok(Ok(Some(path))) => self.open_ics_path(&path),
                Ok(Ok(None)) => {}
                Ok(Err(error)) => {
                    notifications::error(format!("Could not open calendar file: {error}"));
                }
                Err(error) => {
                    notifications::error(format!("File picker task failed: {error}"));
                }
            },
        ));
    }

    pub(super) fn export_ics_via_portal(
        self,
        title: &'static str,
        file_name: String,
        ics: String,
        success_prefix: &'static str,
    ) {
        if self.is_headless() {
            match storage::export_ics_to_temp(&file_name, &ics) {
                Ok(dest) => {
                    let msg = format!("{success_prefix} {}", dest.display());
                    self.status_text.set(msg.clone());
                    notifications::success(msg);
                }
                Err(error) => notifications::error(format!("Export failed: {error}")),
            }
            return;
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };
        drop(gds.tasks().spawn_ui(
            title,
            async move {
                let Some(dest) = pick_save_calendar_file(title, &file_name).await? else {
                    return Ok::<Option<PathBuf>, anyhow::Error>(None);
                };
                std::fs::write(&dest, ics.as_bytes())?;
                Ok(Some(dest))
            },
            move |result| match result {
                Ok(Ok(Some(dest))) => {
                    let msg = format!("{success_prefix} {}", dest.display());
                    self.status_text.set(msg.clone());
                    notifications::success(msg);
                }
                Ok(Ok(None)) => {}
                Ok(Err(error)) => notifications::error(format!("Export failed: {error}")),
                Err(error) => notifications::error(format!("Export task failed: {error}")),
            },
        ));
    }

    /// Detects UID updates and timed overlaps between `doc` and existing visible events.
    pub fn detect_import_conflicts(self, doc: &IcsDocument) -> Vec<ImportConflict> {
        self.store_version.track();
        let zone = self.display_zone();
        self.store
            .with_value(|store| detect_import_conflicts(&store.borrow(), doc, zone))
    }

    /// Responds to the selected invitation either for a single recurring occurrence (creating a
    /// `RECURRENCE-ID` override while leaving the series master untouched) or the entire series.
    pub fn respond_selected_with_scope(self, status: PartStat, single_occurrence: bool) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let rec_id = if occ.event.is_override() {
            occ.event.recurrence_id
        } else if occ.event.is_recurring() && single_occurrence {
            Some(occ.key)
        } else {
            None
        };
        let configured = self.prefs.snapshot().user_email;
        let responder =
            if !configured.trim().is_empty() && occ.event.attendee(&configured).is_some() {
                configured
            } else if configured.trim().is_empty() {
                occ.event
                    .attendees
                    .iter()
                    .find(|a| a.rsvp)
                    .or_else(|| occ.event.attendees.first())
                    .map(|a| a.address.clone())
                    .unwrap_or(configured)
            } else {
                configured
            };
        let now = self.now_utc();
        let mut persist_err = None;
        let outcome = self.store.with_value(|store| {
            let mut guard = store.borrow_mut();
            let rsvp = guard.respond(&occ.event.uid, rec_id, &responder, status, now)?;
            persist_err = self.persist_changes(&guard, &rsvp.changes);
            Ok::<String, StoreError>(rsvp.reply.to_ics())
        });
        match outcome {
            Ok(reply_ics) => {
                if let Some(err) = persist_err {
                    notifications::error(err);
                }
                self.last_reply_ics.set(Some(reply_ics));
                self.store_version.update(|v| *v += 1);
                let verb = match status {
                    PartStat::Accepted => "Accepted",
                    PartStat::Tentative => "Marked tentative",
                    PartStat::Declined => "Declined",
                    PartStat::NeedsAction => "Reset RSVP for",
                };
                let scope_note =
                    if single_occurrence && occ.event.is_recurring() && !occ.event.is_override() {
                        " (this occurrence)"
                    } else {
                        ""
                    };
                let msg = format!(
                    "{verb} \"{}\"{scope_note} (iTIP REPLY ready)",
                    occ.event.summary
                );
                self.status_text.set(msg.clone());
                notifications::success(msg);
            }
            Err(error) => notifications::error(error.to_string()),
        }
    }

    /// Opens a pre-filled `mailto:` composer targeting the invitation organizer via `OpenURI`.
    pub fn email_last_rsvp_reply(self) {
        let Some(reply_ics) = self.last_reply_ics.get_untracked() else {
            return;
        };
        let target = self.default_writable_calendar();
        let parsed = IcsDocument::parse(reply_ics.as_bytes(), &target)
            .ok()
            .and_then(|doc| doc.events.into_iter().next());
        let selected = self.selected_occurrence_untracked().map(|o| o.event);
        let organizer_email = parsed
            .as_ref()
            .and_then(|e| e.organizer.as_ref())
            .or_else(|| selected.as_ref().and_then(|e| e.organizer.as_ref()))
            .map(|p| p.address.clone())
            .unwrap_or_default();
        if organizer_email.trim().is_empty() {
            notifications::warning("No organizer email address available for this RSVP reply.");
            return;
        }
        let summary = parsed
            .as_ref()
            .map(|e| e.summary.as_str())
            .or_else(|| selected.as_ref().map(|e| e.summary.as_str()))
            .unwrap_or("Calendar Invitation");
        let status = parsed
            .as_ref()
            .and_then(|e| e.attendees.first())
            .map(|a| a.partstat)
            .unwrap_or(PartStat::Accepted);
        let url = build_rsvp_mailto_url(&organizer_email, summary, status);
        if self.is_headless() {
            let msg = format!("Prepared RSVP email to {organizer_email}");
            self.status_text.set(msg.clone());
            notifications::info(msg);
            return;
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };
        let scope = gds.tasks().scope();
        let target_email = organizer_email;
        drop(gds.tasks().spawn_ui(
            "Email RSVP Reply",
            open_external_uri(scope, url),
            move |result| match result {
                Ok(Ok(())) => {
                    self.status_text
                        .set(format!("Opened mail composer for {target_email}"));
                }
                Ok(Err(error)) => {
                    notifications::error(format!("Could not open mail client: {error}"));
                }
                Err(error) => {
                    notifications::error(format!("Mail composer task failed: {error}"));
                }
            },
        ));
    }

    /// Saves the most recently generated `METHOD:REPLY` `.ics` document via `FileChooser`.
    pub fn save_last_rsvp_reply_ics(self) {
        let Some(reply_ics) = self.last_reply_ics.get_untracked() else {
            return;
        };
        self.export_ics_via_portal(
            "Save iTIP Reply (.ics)",
            "reply.ics".to_owned(),
            reply_ics,
            "Saved iTIP reply to",
        );
    }

    /// Copies the most recently generated `METHOD:REPLY` `.ics` document to the clipboard.
    pub fn copy_last_rsvp_reply_ics(self) {
        let Some(reply_ics) = self.last_reply_ics.get_untracked() else {
            return;
        };
        if !self.is_headless()
            && let Some(clip) = try_use_clipboard()
        {
            let bytes = reply_ics.into_bytes();
            let entries = vec![
                ClipboardMime::new(MIME_ICAL_UTF8, bytes.clone()),
                ClipboardMime::new(MIME_TEXT_UTF8, bytes),
            ];
            zgui::reactive::spawn_local(async move {
                let _ = clip
                    .write_mime(ClipboardKind::Standard, entries, None)
                    .await;
            });
        }
        let msg = "Copied iTIP REPLY (.ics)".to_owned();
        self.status_text.set(msg.clone());
        notifications::info(msg);
    }

    pub fn low_noise_mode(self) -> bool {
        self.prefs.signal().with(|p| p.low_noise_mode)
    }

    pub fn toggle_low_noise_mode(self) {
        let mut enabled = false;
        self.prefs.edit(|p| {
            p.low_noise_mode = !p.low_noise_mode;
            enabled = p.low_noise_mode;
        });
        self.status_text.set(if enabled {
            "Low-noise mode enabled".to_owned()
        } else {
            "Low-noise mode disabled".to_owned()
        });
    }

    pub fn toggle_command_palette(self) {
        if self.command_palette_open.get_untracked() {
            self.command_palette_open.set(false);
        } else {
            gds::app::ui::dismiss_transients();
            self.command_palette_gen.update(|g| *g = g.wrapping_add(1));
            self.command_palette_open.set(true);
        }
    }

    pub fn search_palette_items(self, query: &str) -> Vec<PaletteItem> {
        self.store_version.track();
        let zone = self.display_zone();
        let today = self.today();
        let use_24h = self.use_24h();
        self.store
            .with_value(|store| build_palette_items(query, &store.borrow(), zone, today, use_24h))
    }

    pub fn execute_palette_action(self, action: PaletteAction) {
        self.command_palette_open.set(false);
        match action {
            PaletteAction::SelectEvent { uid, key, date } => {
                self.subpage.set(None);
                self.select_date(date);
                self.selected.set(Some(SelectedEvent { uid, key }));
            }
            PaletteAction::QuickAdd { raw_text } => {
                self.quick_add_text.set(raw_text);
                self.commit_quick_add();
            }
            PaletteAction::SwitchView(v) => {
                if let Some(view) = CalendarView::from_str_opt(&v) {
                    self.set_view(view);
                }
            }
            PaletteAction::GoToday => self.go_today(),
            PaletteAction::NewEvent => {
                self.subpage.set(None);
                self.open_create_event();
            }
            PaletteAction::ToggleCalendar(id) => self.toggle_calendar_visible(&id),
            PaletteAction::SyncAll => {
                let has_accounts = self
                    .accounts
                    .records
                    .get_untracked()
                    .iter()
                    .any(|a| a.enabled);
                if has_accounts {
                    self.sync_all_accounts();
                } else {
                    self.start_caldav_sync();
                }
            }
            PaletteAction::OpenTasks => self.subpage.set(Some(Subpage::Tasks)),
            PaletteAction::OpenSettings => self.subpage.set(Some(Subpage::Settings)),
            PaletteAction::ImportFile => self.open_import_file_picker(),
            PaletteAction::ToggleLowNoise => self.toggle_low_noise_mode(),
        }
    }
}
