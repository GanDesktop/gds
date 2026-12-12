//! The mailbox layout and the defaults used when opening a message.
use super::{Change, Layout, Mailbox, Mode, Panel, Timing, display, text};
use gds::ui::settings::{self, NumberRange, SettingsColumnProps};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

const SUBJECT_RANGE: NumberRange = NumberRange {
    min: 30.0,
    max: 85.0,
    step: 5.0,
};
const DATE_RANGE: NumberRange = NumberRange {
    min: 80.0,
    max: 200.0,
    step: 10.0,
};
const ZOOM_RANGE: NumberRange = NumberRange {
    min: 50.0,
    max: 300.0,
    step: 25.0,
};

impl Panel {
    pub(super) fn reading(self, mail: Mailbox) -> AnyView {
        let defaults = Layout::default();
        let subject_binding = Binding::controlled(
            Signal::derive_local(move || f64::from(self.layout.get().subject)),
            move |v: f64| self.change(mail, Change::Subject(v.round() as u16)),
        );
        let date_binding = Binding::controlled(
            Signal::derive_local(move || f64::from(self.layout.get().date)),
            move |v: f64| self.change(mail, Change::Date(v.round() as u16)),
        );
        let zoom_binding = Binding::controlled(
            Signal::derive_local(move || f64::from(self.layout.get().zoom)),
            move |v: f64| self.change(mail, Change::Zoom(v.round() as u16)),
        );
        let paper_sheet = Binding::controlled(
            Signal::derive_local(move || self.layout.get().dark_paper_sheet),
            move |v: bool| self.change(mail, Change::DarkPaperSheet(v)),
        );
        let remote_images = Binding::controlled(
            Signal::derive_local(move || self.layout.get().remote_images),
            move |v: bool| self.change(mail, Change::RemoteImages(v)),
        );
        AnyView::new(view! {
            SettingsColumn {
                {display::select_row(
                    "mail-work-layout",
                    [
                        (Some(false), "mail-work-list"),
                        (Some(true), "mail-work-split"),
                        (None, "mail-work-adaptive"),
                    ],
                    defaults.split,
                    self.focus,
                    move || self.layout.get().split,
                    move |v| self.change(mail, Change::Split(v)),
                )}
                {settings::number_setting(
                    "mail-work-subject",
                    None,
                    subject_binding,
                    SUBJECT_RANGE,
                    "%",
                    f64::from(defaults.subject),
                    self.focus,
                )}
                {settings::number_setting(
                    "mail-work-date",
                    None,
                    date_binding,
                    DATE_RANGE,
                    " px",
                    f64::from(defaults.date),
                    self.focus,
                )}
                {display::select_row(
                    "mail-work-mode",
                    [
                        (Mode::Original, "mail-original"),
                        (Mode::Simple, "mail-simple"),
                        (Mode::Text, "mail-text"),
                        (Mode::Passages, "mail-read-passages"),
                    ],
                    defaults.mode,
                    self.focus,
                    move || self.layout.get().mode,
                    move |v| self.change(mail, Change::Mode(v)),
                )}
                {settings::number_setting(
                    "mail-work-zoom",
                    None,
                    zoom_binding,
                    ZOOM_RANGE,
                    "%",
                    f64::from(defaults.zoom),
                    self.focus,
                )}
                {settings::toggle_setting(
                    "mail-reader-paper-sheet",
                    Some("mail-reader-canvas"),
                    paper_sheet,
                    true,
                    self.focus,
                )}
                {settings::toggle_setting(
                    "mail-reader-remote-images",
                    Some("mail-reader-remote-images-desc"),
                    remote_images,
                    defaults.remote_images,
                    self.focus,
                )}
                {display::select_row(
                    "mail-work-timing",
                    [
                        (Timing::Manual, "mail-work-manual"),
                        (Timing::Immediate, "mail-work-immediate"),
                        (Timing::Delayed, "mail-work-delayed"),
                    ],
                    defaults.timing,
                    self.focus,
                    move || self.layout.get().timing,
                    move |v| self.change(mail, Change::Timing(v)),
                )}
                {move || (self.layout.get().timing == Timing::Delayed).then(||
                    display::entry_row("mail-work-seconds", None, self.seconds, move || {
                        if let Ok(seconds) = self.seconds.get_untracked().trim().parse::<u16>()
                            && (1..=300).contains(&seconds)
                        {
                            self.change(mail, Change::Seconds(seconds));
                        } else {
                            self.error.set(text("mail-work-delay-range"));
                        }
                    })
                )}
            }
        })
    }
}
