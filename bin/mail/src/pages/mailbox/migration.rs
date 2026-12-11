//! Preview and apply a migration in the current mailbox window.
mod form;
mod results;

use super::{Mailbox, text};
use crate::features::migration::{self, CsvMap, Kind, Options, Plan, Report};
use anyhow::{Result, ensure};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{
        DialogFooterProps, DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
    },
};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use zgui::{prelude::*, reactive::on_cleanup_local};
use zgui_ui_primitives::Binding;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Form,
    Choosing,
    Reading,
    Review,
    Applying,
    Done,
}

#[derive(Clone, Copy)]
pub(super) struct Migration {
    open: RwSignal<bool, LocalStorage>,
    stage: RwSignal<Stage>,
    kind: RwSignal<Kind>,
    path: RwSignal<String, LocalStorage>,
    picked: StoredValue<Option<PathBuf>, LocalStorage>,
    prefix: RwSignal<String, LocalStorage>,
    name: RwSignal<String, LocalStorage>,
    emails: RwSignal<String, LocalStorage>,
    plan: RwSignal<Option<Arc<Plan>>, LocalStorage>,
    report: RwSignal<Option<Arc<Report>>, LocalStorage>,
    notice: RwSignal<String, LocalStorage>,
    page: RwSignal<usize>,
    problems_only: RwSignal<bool>,
    generation: StoredValue<Arc<AtomicU64>>,
    expected: RwSignal<Option<u64>>,
    stopping: RwSignal<bool>,
}

impl Migration {
    pub(super) fn new() -> Self {
        let generation = Arc::new(AtomicU64::new(0));
        let cleanup = Arc::clone(&generation);
        on_cleanup_local(move || {
            cleanup.fetch_add(1, Ordering::AcqRel);
        });
        Self {
            open: RwSignal::new_local(false),
            stage: RwSignal::new(Stage::Form),
            kind: RwSignal::new(Kind::Maildir),
            path: RwSignal::new_local(String::new()),
            picked: StoredValue::new_local(None),
            prefix: RwSignal::new_local(String::new()),
            name: RwSignal::new_local(String::new()),
            emails: RwSignal::new_local(String::new()),
            plan: RwSignal::new_local(None),
            report: RwSignal::new_local(None),
            notice: RwSignal::new_local(String::new()),
            page: RwSignal::new(0),
            problems_only: RwSignal::new(false),
            generation: StoredValue::new(generation),
            expected: RwSignal::new(None),
            stopping: RwSignal::new(false),
        }
    }

    pub(super) fn show(self, _mail: Mailbox) {
        self.open.set(true);
    }

    fn begin(self, stage: Stage) -> (u64, Arc<AtomicU64>) {
        let generation = self.generation.get_value();
        let id = generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.expected.set(Some(id));
        self.notice.set(String::new());
        self.stopping.set(false);
        self.stage.set(stage);
        (id, generation)
    }

    fn finish(self, id: u64) -> bool {
        if self.expected.try_get_untracked() != Some(Some(id)) {
            return false;
        }
        self.expected.set(None);
        true
    }

    fn cancel(self) {
        if self.expected.get_untracked().is_none() || self.stopping.get_untracked() {
            return;
        }
        self.generation
            .with_value(|v| v.fetch_add(1, Ordering::AcqRel));
        self.stopping.set(true);
        if self.stage.get_untracked() == Stage::Choosing {
            self.expected.set(None);
            self.stage.set(Stage::Form);
            self.notice.set(text("mail-migration-picker-cancelled"));
        }
    }

    fn close(self) {
        self.cancel();
        self.open.set(false);
    }

    fn reset_page(self) {
        self.page.set(0);
        self.problems_only.set(false);
    }

    fn options(self) -> Result<Options> {
        let value = self.path.get_untracked();
        ensure!(
            !value.trim().is_empty(),
            "{}",
            text("mail-migration-path-needed")
        );
        let source = self
            .picked
            .get_value()
            .unwrap_or_else(|| PathBuf::from(value));
        Ok(Options {
            kind: self.kind.get_untracked(),
            source,
            prefix: self.prefix.get_untracked(),
            csv: CsvMap {
                name: self.name.get_untracked(),
                emails: self.emails.with_untracked(|s| {
                    s.lines()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned)
                        .collect()
                }),
            },
        })
    }

    fn preview(self, mail: Mailbox) {
        if self.expected.get_untracked().is_some() {
            return;
        }
        let options = match self.options() {
            Ok(v) => v,
            Err(e) => {
                self.notice.set(e.to_string());
                return;
            }
        };
        self.plan.set(None);
        self.report.set(None);
        self.reset_page();
        let (id, gen_id) = self.begin(Stage::Reading);
        mail.tasks.run_blocking(
            "Preview mail migration",
            move || migration::preview(&options, &|| gen_id.load(Ordering::Acquire) == id),
            move |result| {
                if !self.finish(id) {
                    return;
                }
                if self.stopping.get_untracked() {
                    self.stage.set(Stage::Form);
                    self.notice.set(text("mail-migration-preview-cancelled"));
                    return;
                }
                match result {
                    Ok(plan) => {
                        self.plan.set(Some(Arc::new(plan)));
                        self.stage.set(Stage::Review);
                    }
                    Err(e) => {
                        self.stage.set(Stage::Form);
                        self.notice.set(format!("{e:#}"));
                    }
                }
            },
        );
    }

    fn apply(self, mail: Mailbox) {
        if self.stage.get_untracked() != Stage::Review || self.expected.get_untracked().is_some() {
            return;
        }
        let Some(plan) = self.plan.get_untracked() else {
            return;
        };
        let kind = self.kind.get_untracked();
        let (id, gen_id) = self.begin(Stage::Applying);
        mail.tasks.run_blocking(
            "Apply reviewed mail migration",
            move || migration::apply(&plan, &|| gen_id.load(Ordering::Acquire) == id),
            move |result| {
                if !self.finish(id) {
                    return;
                }
                self.plan.set(None);
                self.reset_page();
                match result {
                    Ok(report) => {
                        if report.completed > 0 {
                            if directory(kind) {
                                mail.archive.refresh_current(mail);
                            } else {
                                mail.contacts.refresh(mail);
                            }
                        }
                        self.report.set(Some(Arc::new(report)));
                        self.stage.set(Stage::Done);
                    }
                    Err(e) => {
                        self.stage.set(Stage::Form);
                        self.notice.set(format!("{e:#}"));
                    }
                }
            },
        );
    }

    fn edit(self) {
        self.plan.set(None);
        self.report.set(None);
        self.notice.set(String::new());
        self.stage.set(Stage::Form);
    }

    fn busy(self) -> AnyView {
        AnyView::new(view! {
            column(class="mail-migration-body"){
                text(class="mail-migration-lead") {{move || text(if self.stopping.get(){"mail-migration-stopping"}else if self.stage.get()==Stage::Applying{"mail-migration-applying"}else{"mail-migration-scanning"})}}
                text(class="mail-migration-value") {{move || self.path.get()}}
                DialogFooter {
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,disabled=Signal::derive_local(move||self.stopping.get()),on:click=move |_|self.cancel()) {{text("mail-migration-stop")}}
                }
            }
        })
    }

    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        let open = Binding::controlled(
            Signal::derive_local(move || self.open.get()),
            move |value| {
                if value {
                    self.open.set(true);
                } else {
                    self.close();
                }
            },
        );
        AnyView::new(view! {
            ModalDialog(open=open,size=DialogSize::Lg,class="mail-migration-dialog"){
                column(class="mail-migration-sheet"){
                    DialogHeader { DialogTitle {{text("mail-migration-title")}} }
                    {move|| match self.stage.get(){
                        Stage::Form|Stage::Choosing=>self.form(mail),
                        Stage::Reading|Stage::Applying=>self.busy(),
                        Stage::Review=>self.review(mail),
                        Stage::Done=>self.result(mail),
                    }}
                }
            }
        })
    }
}

fn directory(kind: Kind) -> bool {
    matches!(kind, Kind::Maildir | Kind::Thunderbird)
}

fn kind_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Maildir => "mail-migration-maildir",
        Kind::Thunderbird => "mail-migration-thunderbird",
        Kind::Vcard => "mail-migration-vcard",
        Kind::Csv => "mail-migration-csv",
    }
}
