//! Multi-MIME Wayland clipboard copy/paste and `.ics` / `webcal://` import helpers.

use gds::{app::Gds, i18n::Language, ui::notifications};
use zgui::{
    platform::{ClipboardKind, ClipboardMime},
    prelude::*,
};

use super::{CalendarController, EditorMode, MAX_CLIPBOARD_BYTES, events::shift_timing_days};
use crate::entities::{
    ClipboardImport, ClipboardLocale, ClipboardOffer, EditScope, EventDraft, ItipMethod, MIME_ICAL,
    MIME_ICAL_UTF8, MIME_TEXT_UTF8, MIME_URI_LIST,
};

impl CalendarController {
    /// Publishes the selected event as a multi-MIME Wayland clipboard offer (`text/calendar`,
    /// `text/uri-list`, localized `text/plain`) plus an in-process fallback cache.
    pub fn copy_selected(self) {
        let Some(occ) = self.selected_occurrence_untracked() else {
            return;
        };
        let draft = EventDraft::from_event(&occ.event);
        let summary = draft.summary.clone();
        self.copied_event.set(Some(draft));

        let zone = self.prefs.snapshot().display_zone();
        let locale =
            if Gds::try_current().is_some_and(|gds| gds.i18n().language() == Language::Chinese) {
                ClipboardLocale::ZhCn
            } else {
                ClipboardLocale::En
            };
        let source_path = self
            .vdir_root_path()
            .join(occ.event.calendar_id.as_str())
            .join(format!(
                "{}.ics",
                occ.event.uid.as_str().replace(['/', '\\'], "_")
            ));
        let source_opt = source_path.is_file().then_some(source_path.as_path());
        let offer = ClipboardOffer::from_event(&occ.event, zone, locale, source_opt);

        if !self.is_headless()
            && let Some(clip) = try_use_clipboard()
        {
            let entries: Vec<ClipboardMime> = offer
                .entries
                .into_iter()
                .map(|e| ClipboardMime::new(e.mime, e.bytes))
                .collect();
            zgui::reactive::spawn_local(async move {
                let _ = clip
                    .write_mime(ClipboardKind::Standard, entries, None)
                    .await;
            });
        }

        self.status_text.set(format!("Copied \"{summary}\""));
        notifications::info(format!("Copied \"{summary}\""));
    }

    /// Pastes a calendar event, raw `VCALENDAR`, `.ics` file URI, or `webcal://` URL from the
    /// multi-MIME Wayland clipboard onto the selected date (falling back to the in-process copy).
    pub fn paste_copied(self) {
        if !self.is_headless()
            && let Some(clip) = try_use_clipboard()
        {
            let target_cal = self.default_writable_calendar();
            let requested = vec![
                MIME_ICAL_UTF8.to_owned(),
                MIME_ICAL.to_owned(),
                MIME_URI_LIST.to_owned(),
                MIME_TEXT_UTF8.to_owned(),
                "text/plain".to_owned(),
            ];
            zgui::reactive::spawn_local(async move {
                let offer = clip
                    .read_mime(ClipboardKind::Standard, requested, MAX_CLIPBOARD_BYTES)
                    .await
                    .ok()
                    .flatten();
                let parsed = offer.and_then(|o| {
                    for entry in &o.entries {
                        if let Ok(import) =
                            ClipboardImport::parse(&entry.mime_type, &entry.bytes, &target_cal)
                        {
                            return Some(import);
                        }
                    }
                    None
                });
                match parsed {
                    Some(import) => self.apply_clipboard_import(import),
                    None => self.paste_in_process_copied(),
                }
            });
            return;
        }
        self.paste_in_process_copied();
    }

    pub fn apply_clipboard_import(self, import: ClipboardImport) {
        match import {
            ClipboardImport::IcsDocument(doc) => {
                if doc.events.len() == 1 && doc.method != Some(ItipMethod::Request) {
                    if let Some(ev) = doc.events.into_iter().next() {
                        let mut draft = EventDraft::from_event(&ev);
                        self.shift_and_paste_draft(&mut draft);
                    }
                } else if !doc.events.is_empty() {
                    self.open_ics_document("clipboard.ics".to_owned(), doc);
                }
            }
            ClipboardImport::FilePaths(paths) => {
                if let Some(first) = paths.first() {
                    self.open_ics_path(first);
                }
            }
            ClipboardImport::WebcalUris(uris) => {
                if let Some(first) = uris.first() {
                    let msg = format!("Detected webcal feed URI: {first}");
                    self.status_text.set(msg.clone());
                    notifications::info(msg);
                }
            }
            ClipboardImport::Mixed { files, webcal_uris } => {
                if let Some(first) = files.first() {
                    self.open_ics_path(first);
                } else if let Some(uri) = webcal_uris.first() {
                    notifications::info(format!("Detected webcal feed URI: {uri}"));
                }
            }
        }
    }

    fn paste_in_process_copied(self) {
        let Some(mut draft) = self.copied_event.get_untracked() else {
            return;
        };
        self.shift_and_paste_draft(&mut draft);
    }

    fn shift_and_paste_draft(self, draft: &mut EventDraft) {
        let target_day = self.selected_date.get_untracked();
        let current_day = draft
            .timing
            .in_zone(self.prefs.snapshot().display_zone())
            .first_day();
        let delta = (target_day - current_day).num_days();
        draft.timing = shift_timing_days(&draft.timing, delta);
        if self
            .collection_for_untracked(&draft.calendar_id)
            .is_some_and(|c| c.read_only)
        {
            draft.calendar_id = self.default_writable_calendar();
        }
        let _ = self.save_editor(EditorMode::Create, draft.clone(), EditScope::Series);
    }
}
