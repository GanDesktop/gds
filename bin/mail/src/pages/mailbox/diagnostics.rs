use super::{tasks::WindowTasks, text};
use crate::features::transport::{Account, probe_connections};
use crate::{
    entities::diagnostics::{Check, Event, Level, Outcome, journal},
    features::message_files::Export,
};
use gds::ui::settings::{SettingDescriptionProps, SettingLabelProps, SettingRowProps};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{
        DialogFooterProps, DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
    },
};
use zgui::prelude::*;
use zgui_ui::TextareaProps;

#[derive(Clone, Copy)]
pub(super) struct Diagnostics {
    tasks: WindowTasks,
    account: StoredValue<Account, LocalStorage>,
    offline: RwSignal<bool>,
    open: RwSignal<bool, LocalStorage>,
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
            open: RwSignal::new_local(false),
            level: RwSignal::new(Level::Errors),
            busy: RwSignal::new(false),
            checks: RwSignal::new(Vec::new()),
            snapshot: RwSignal::new(None),
            notice: RwSignal::new(String::new()),
            revision: RwSignal::new(0),
        }
    }
    pub(super) fn show(self) {
        self.revision.update(|r| *r += 1);
        self.snapshot.set(None);
        self.checks.set(Vec::new());
        self.notice.set(String::new());
        self.open.set(true);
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
            if !self.open.get_untracked() || self.revision.get_untracked() != rev {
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
    fn level_button(self, level: Level, label: &'static str) -> AnyView {
        AnyView::new(
            view! {Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()),
            toggled=Signal::derive_local(move||self.level.get()==level),on:click=move |_|self.set_level(level)) {{text(label)}}},
        )
    }
    pub(super) fn dialog(
        self,
        save: impl Fn(Export) + Copy + 'static,
        troubleshoot: impl Fn(&[Event]) + Copy + 'static,
        privacy: impl Fn() + Copy + 'static,
    ) -> AnyView {
        AnyView::new(
            view! {ModalDialog(open=self.open,size=DialogSize::Lg,class="mail-source-dialog"){
                column(class="mail-source-panel"){
                    DialogHeader { DialogTitle{{text("mail-diag-title")}} }
                    {move||if let Some(snapshot)=self.snapshot.get(){
                        let export=Export{name:"gds-mail-diagnostics.json".into(),bytes:snapshot.as_bytes().into()};
                        AnyView::new(view!{column(class="mail-source-panel"){
                            text {{text("mail-diag-preview-help")}}
                            Textarea(default_value=Some(snapshot),read_only=true,label=text("mail-diag-preview"),class="mail-source-text")
                            DialogFooter {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.snapshot.set(None)){{text("mail-diag-back")}}
                                Button(size=ButtonSize::Sm,on:click=move |_|{self.open.set(false);save(export.clone());}){{text("mail-diag-export")}}
                            }
                        }})
                    }else{
                        AnyView::new(view!{column(class="mail-source-panel"){
                            SettingRow { SettingLabel {
                            text {{text("mail-diag-logging")}}
                            SettingDescription {{text("mail-diag-logging-help")}}
                            row(class="mail-source-tools"){
                                {self.level_button(Level::Off,"mail-diag-off")}
                                {self.level_button(Level::Errors,"mail-diag-errors")}
                                {self.level_button(Level::Activity,"mail-diag-activity")}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.work("Clear diagnostic history",|| journal()?.clear(),move |()|self.notice.set(text("mail-diag-cleared")))){{text("mail-diag-clear")}}
                            }
                            }}
                            SettingRow { SettingLabel {
                            text {{text("mail-diag-current")}}
                            SettingDescription {{text("mail-diag-probe-help")}}
                            for check in move||self.checks.get(),key=|e:&Event|e.check as u8{
                                text(a11y:role=zgui::vocab::Role::Status,a11y:label=describe(check)) {{describe(check)}}
                            }
                            row(class="mail-source-tools"){
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.busy.get()||self.offline.get()),on:click=move |_|self.probe()){{text("mail-diag-probe")}}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{
                                    self.open.set(false);
                                    troubleshoot(&self.checks.get_untracked());
                                }){{text("mail-guide-diagnosis")}}
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{self.open.set(false);privacy();}){{text("mail-diag-images")}}
                            }
                            }}
                            text(class="mail-status",a11y:role=zgui::vocab::Role::Status){{move||if self.busy.get(){text("mail-diag-working")}else{self.notice.get()}}}
                            DialogFooter {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.open.set(false)){{text("mail-close")}}
                                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()),on:click=move |_|self.preview()){{text("mail-diag-preview")}}
                            }
                        }})
                    }}
                }
            }},
        )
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
