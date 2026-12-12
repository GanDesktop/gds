use super::{tasks::WindowTasks, text};
use crate::features::transport::{Account, probe_connections};
use crate::{
    entities::diagnostics::{Check, Event, Level, Outcome, journal},
    features::message_files::Export,
};
use gds::ui::{
    SegmentedControlProps, SegmentedOption, SegmentedSize,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    field::FieldLabelProps,
    settings::{SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps},
    spinner::SpinnerProps,
};
use zgui::{prelude::*, reactive::UnsyncCallback};
use zgui_ui::TextareaProps;

#[derive(Clone, Copy)]
pub(super) struct Diagnostics {
    tasks: WindowTasks,
    account: StoredValue<Account, LocalStorage>,
    offline: RwSignal<bool>,
    level: RwSignal<Level>,
    busy: RwSignal<bool>,
    checks: RwSignal<Vec<Event>>,
    snapshot: RwSignal<Option<String>>,
    notice: RwSignal<String>,
    revision: RwSignal<u64>,
}

impl Diagnostics {
    pub(super) fn new(
        tasks: WindowTasks,
        account: StoredValue<Account, LocalStorage>,
        offline: RwSignal<bool>,
    ) -> Self {
        Self {
            tasks,
            account,
            offline,
            level: RwSignal::new(Level::Errors),
            busy: RwSignal::new(false),
            checks: RwSignal::new(Vec::new()),
            snapshot: RwSignal::new(None),
            notice: RwSignal::new(String::new()),
            revision: RwSignal::new(0),
        }
    }
    pub(super) fn load_level(self) {
        self.revision.update(|r| *r += 1);
        self.snapshot.set(None);
        self.checks.set(Vec::new());
        self.notice.set(String::new());
        self.work(
            "Read diagnostic preferences",
            || journal()?.level(),
            move |level| self.level.set(level),
        );
    }
    fn work<T: Send + 'static>(
        self,
        name: &str,
        f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
        done: impl FnOnce(T) + 'static,
    ) {
        self.busy.set(true);
        self.notice.set(String::new());
        let rev = self.revision.get_untracked();
        self.tasks.run_blocking(name, f, move |result| {
            if self.revision.try_get_untracked() != Some(rev) {
                return;
            }
            self.busy.set(false);
            match result {
                Ok(v) => done(v),
                Err(_) => self.notice.set(text("mail-diag-local-error")),
            }
        });
    }
    fn set_level(self, level: Level) {
        self.work(
            "Change connection logging",
            move || journal()?.set_level(level),
            move |()| self.level.set(level),
        );
    }
    fn probe(self) {
        let account = self.account.get_value();
        self.work(
            "Test mail connections",
            move || Ok(probe_connections(&account)),
            move |checks| self.checks.set(checks),
        );
    }
    fn preview(self) {
        let checks = self.checks.get_untracked();
        self.work(
            "Prepare diagnostic preview",
            move || journal()?.preview(&checks),
            move |snapshot| self.snapshot.set(Some(snapshot)),
        );
    }
    pub(super) fn embedded_view(
        self,
        save: impl Fn(Export) + Copy + 'static,
        troubleshoot: impl Fn(&[Event]) + Copy + 'static,
        privacy: impl Fn() + Copy + 'static,
    ) -> AnyView {
        self.load_level();
        let busy = Signal::derive_local(move || self.busy.get());
        let level_value = Signal::derive_local(move || match self.level.get() {
            Level::Off => String::from("off"),
            Level::Errors => String::from("errors"),
            Level::Activity => String::from("activity"),
        });
        AnyView::new(view! {
            column(class = "mail-settings-embedded") {
                {move || if let Some(snapshot) = self.snapshot.get() {
                    let export = Export {
                        name: "gds-mail-diagnostics.json".into(),
                        bytes: snapshot.as_bytes().into(),
                    };
                    AnyView::new(view! {
                        column(class = "mail-source-panel") {
                            SettingDescription {{text("mail-diag-preview-help")}}
                            Textarea(default_value = Some(snapshot), read_only = true, label = text("mail-diag-preview"), class = "mail-source-text")
                            row(class = "mail-source-tools") {
                                Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| self.snapshot.set(None)) {{text("mail-diag-back")}}
                                Button(size = ButtonSize::Sm, on:click = move |_| save(export.clone())) {{text("mail-diag-export")}}
                            }
                        }
                    })
                } else {
                    let level_options = vec![
                        SegmentedOption::new("off", text("mail-diag-off")),
                        SegmentedOption::new("errors", text("mail-diag-errors")),
                        SegmentedOption::new("activity", text("mail-diag-activity")),
                    ];
                    AnyView::new(view! {
                        column(class = "mail-settings-embedded") {
                            SettingRow {
                                SettingLabel {
                                    FieldLabel {{text("mail-diag-logging")}}
                                    SettingDescription {{text("mail-diag-logging-help")}}
                                }
                                SettingActions {
                                    SegmentedControl(
                                        value = level_value,
                                        options = level_options,
                                        on_change = UnsyncCallback::new(move |next: String| {
                                            if self.busy.get_untracked() {
                                                return;
                                            }
                                            let target = match next.as_str() {
                                                "off" => Level::Off,
                                                "activity" => Level::Activity,
                                                _ => Level::Errors,
                                            };
                                            if target != self.level.get_untracked() {
                                                self.set_level(target);
                                            }
                                        }),
                                        size = SegmentedSize::Sm,
                                        label = text("mail-diag-logging"),
                                    )
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, disabled = busy, on:click = move |_| self.work("Clear diagnostic history", || journal()?.clear(), move |()| self.notice.set(text("mail-diag-cleared")))) {{text("mail-diag-clear")}}
                                }
                            }
                            SettingRow {
                                SettingLabel {
                                    FieldLabel {{text("mail-diag-current")}}
                                    SettingDescription {{text("mail-diag-probe-help")}}
                                    for check in move || self.checks.get(), key = |e: &Event| e.check as u8 {
                                        text(class = "gds-setting-description", a11y:role = zgui::vocab::Role::Status, a11y:label = describe(check)) {{describe(check)}}
                                    }
                                }
                                SettingActions {
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, disabled = Signal::derive_local(move || self.busy.get() || self.offline.get()), on:click = move |_| self.probe()) {{text("mail-diag-probe")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| troubleshoot(&self.checks.get_untracked())) {{text("mail-guide-diagnosis")}}
                                    Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost, on:click = move |_| privacy()) {{text("mail-diag-images")}}
                                }
                            }
                            {move || {
                                let working = self.busy.get();
                                let msg = if working {
                                    text("mail-diag-working")
                                } else {
                                    self.notice.get()
                                };
                                (!msg.is_empty()).then(|| AnyView::new(view! {
                                    row(class = "mail-org-controls", a11y:role = zgui::vocab::Role::Status) {
                                        {working.then(|| view! { Spinner(size = 14.0) }.into_view())}
                                        text(class = "gds-setting-description") {{msg}}
                                    }
                                }))
                            }}
                            row(class = "mail-source-tools") {
                                Button(size = ButtonSize::Sm, disabled = busy, on:click = move |_| self.preview()) {{text("mail-diag-preview")}}
                            }
                        }
                    })
                }}
            }
        })
    }
}
fn describe(e: Event) -> String {
    let check = match e.check {
        Check::Imap => "IMAP",
        Check::Smtp => "SMTP",
        Check::ImapQuota => "IMAP QUOTA",
    };
    let key = match e.outcome {
        Outcome::Ok => "mail-diag-ok",
        Outcome::Authentication => "mail-diag-auth",
        Outcome::SmtpAuthDisabled => "mail-diag-smtp-auth-disabled",
        Outcome::Dns => "mail-network-dns",
        Outcome::ProxyAuthentication => "mail-network-proxy-auth",
        Outcome::Proxy => "mail-network-proxy-failed",
        Outcome::Connection => "mail-diag-network",
        Outcome::Tls => "mail-diag-tls",
        Outcome::Quota => "mail-diag-quota",
        Outcome::Server => "mail-diag-server",
        Outcome::Unsupported => "mail-diag-unsupported",
        Outcome::NotConfigured => "mail-diag-unconfigured",
    };
    format!("{check} · {}", text(key))
}
