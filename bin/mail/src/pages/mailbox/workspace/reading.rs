//! The mailbox layout and the defaults used when opening a message.
use super::{Change, Mailbox, Mode, Panel, Timing, controls, text};
use gds::ui::settings::SettingsColumnProps;
use zgui::prelude::*;

impl Panel {
    pub(super) fn reading(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            SettingsColumn {
                {controls::choice(
                    "mail-work-layout",
                    [(Some(false), "mail-work-list"), (Some(true), "mail-work-split"), (None, "mail-work-adaptive")],
                    move || self.layout.get().split, move |v| self.change(mail, Change::Split(v)),
                )}
                {controls::adjust("mail-work-subject", move || self.layout.get().subject, 30..=85, 5, "%", move |v| self.change(mail, Change::Subject(v)))}
                {controls::adjust("mail-work-date", move || self.layout.get().date, 80..=200, 10, " px", move |v| self.change(mail, Change::Date(v)))}
                {controls::choice(
                    "mail-work-mode",
                    [(Mode::Original, "mail-original"), (Mode::Simple, "mail-simple"), (Mode::Text, "mail-text"), (Mode::Passages, "mail-read-passages")],
                    move || self.layout.get().mode, move |v| self.change(mail, Change::Mode(v)),
                )}
                {controls::adjust("mail-work-zoom", move || self.layout.get().zoom, 50..=300, 25, "%", move |v| self.change(mail, Change::Zoom(v)))}
                {controls::choice(
                    "mail-work-timing",
                    [(Timing::Manual, "mail-work-manual"), (Timing::Immediate, "mail-work-immediate"), (Timing::Delayed, "mail-work-delayed")],
                    move || self.layout.get().timing, move |v| self.change(mail, Change::Timing(v)),
                )}
                {move || (self.layout.get().timing == Timing::Delayed).then(||
                    controls::entry("mail-work-seconds", None, self.seconds, move || {
                        if let Ok(seconds) = self.seconds.get_untracked().trim().parse::<u16>() && (1..=300).contains(&seconds) {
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
