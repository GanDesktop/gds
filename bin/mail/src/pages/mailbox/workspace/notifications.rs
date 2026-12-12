//! Per-account delivery notifications and the application's background lifecycle.
use super::{Change, Mailbox, Notice, Notices, Panel, prefs, text};
use gds::ui::settings::{self, SettingSectionProps};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

impl Panel {
    fn notice(self, mail: Mailbox, kind: Notice, enabled: bool) {
        let result = mail
            .account
            .with_value(|a| a.incoming_key())
            .and_then(|id| prefs::set_notice(&id, kind, enabled));
        match result {
            Ok(n) => {
                self.notices.set(n);
                self.error.set(String::new());
            }
            Err(error) => self.error.set(error.to_string()),
        }
    }

    pub(super) fn notifications_section(self, mail: Mailbox) -> AnyView {
        let account = mail
            .account
            .with_value(|a| a.incoming_key().ok().and_then(|_| a.identity()));
        let can_background = zgui::reactive::use_local_context::<super::super::desktop::Host>()
            .is_some_and(|host| host.can_background());
        let account_settings = match account {
            Some(name) => AnyView::new(view! {
                SettingSection(title = format!("{} · {name}", text("mail-work-notices"))) {
                    {[
                        (Notice::Arrivals, "mail-work-arrivals"),
                        (Notice::Watched, "mail-work-watched"),
                        (Notice::Reminders, "mail-reminder-title"),
                    ]
                    .map(|(kind, label)| {
                        settings::toggle_setting(
                            label,
                            None,
                            Binding::controlled(
                                Signal::derive_local(move || self.notices.get().allows(kind)),
                                move |v| self.notice(mail, kind, v),
                            ),
                            Notices::default().allows(kind),
                            self.focus,
                        )
                    })
                    .into_iter()
                    .collect::<Vec<_>>()}
                }
            }),
            None => AnyView::new(view! {
                SettingSection(title = text("mail-settings-notifications")) {
                    text(class = "gds-setting-description") {{text("mail-settings-notices-unconfigured")}}
                }
            }),
        };
        AnyView::new(view! {
            column(class = "gds-setting-section") {
                {account_settings}
                SettingSection(title = text("mail-work-background")) {
                    {if can_background {
                        settings::toggle_setting(
                            "mail-work-background",
                            None,
                            Binding::controlled(
                                Signal::derive_local(move || self.layout.get().background),
                                move |v| self.change(mail, Change::Background(v)),
                            ),
                            super::Layout::default().background,
                            self.focus,
                        )
                    } else {
                        AnyView::new(view! {
                            text(class = "gds-setting-description") {{text("mail-work-background-unavailable")}}
                        })
                    }}
                }
            }
        })
    }
}
