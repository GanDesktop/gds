//! Window controls for local snoozes and follow-ups. Their claims survive a window restart.
use super::Mailbox;
use crate::{
    features::{
        reminders::{self, Kind, Location, Reminder},
        search,
    },
    shared::wall_time::Moment,
};
use chrono::{DateTime, Duration, Local, Utc};
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName, SegmentedControlProps, SegmentedOption, SegmentedSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
        field::InputFieldProps,
        notifications::{Level, Report},
    },
};
use std::time::Duration as StdDuration;
use zgui::{
    prelude::*,
    reactive::{UnsyncCallback, on_cleanup_local},
};
use zgui_ui_primitives::Binding;

#[derive(Clone)]
struct Edit {
    location: Location,
    title: String,
    revision: Option<String>,
}

#[derive(Clone, Copy)]
pub(super) struct Panel {
    open: RwSignal<bool, LocalStorage>,
    target: RwSignal<Option<Edit>, LocalStorage>,
    session: RwSignal<u64>,
    kind: RwSignal<Kind>,
    at: RwSignal<String, LocalStorage>,
    items: RwSignal<Vec<Reminder>, LocalStorage>,
    notice: RwSignal<String>,
    saving: RwSignal<bool>,
    generation: RwSignal<u64>,
    wake: RwSignal<i64>,
    deadline: RwSignal<Option<i64>>,
}
impl Panel {
    pub(super) fn new() -> Self {
        Self {
            open: RwSignal::new_local(false),
            target: RwSignal::new_local(None),
            session: RwSignal::new(0),
            kind: RwSignal::new(Kind::Later),
            at: RwSignal::new_local(String::new()),
            items: RwSignal::new_local(vec![]),
            notice: RwSignal::new(String::new()),
            saving: RwSignal::new(false),
            generation: RwSignal::new(0),
            wake: RwSignal::new(0),
            deadline: RwSignal::new(None),
        }
    }
    pub(super) fn offer(self, mail: Mailbox) {
        let Some((location, title)) = mail.reader.messages.with_untracked(|m| {
            let message = m.get(mail.reader.selected.get_untracked())?;
            let (epoch, uid) = message.remote_id?;
            Some((
                Location {
                    folder: mail.folder.active.get_untracked(),
                    epoch,
                    uid,
                },
                super::subject(message),
            ))
        }) else {
            return;
        };
        self.edit(
            Edit {
                location,
                title,
                revision: None,
            },
            Kind::Later,
            (Local::now() + Duration::hours(1))
                .format("%Y-%m-%d %H:%M")
                .to_string(),
        );
    }
    fn next_session(self) {
        self.session.update(|n| *n = n.wrapping_add(1));
        self.generation.update(|n| *n = n.wrapping_add(1));
        self.saving.set(false);
    }
    fn finish_save(self, session: u64) -> bool {
        if self.session.try_get_untracked() != Some(session) {
            return false;
        }
        self.saving.set(false);
        true
    }
    fn close(self) {
        self.next_session();
        self.open.set(false);
    }
    fn edit(self, target: Edit, kind: Kind, when: String) {
        self.next_session();
        self.target.set(Some(target));
        self.kind.set(kind);
        self.notice.set(String::new());
        self.at.set(when);
        self.open.set(true);
    }
    pub(super) fn show(self, mail: Mailbox) {
        self.next_session();
        self.target.set(None);
        self.notice.set(String::new());
        self.open.set(true);
        self.refresh(mail);
    }
    fn refresh(self, mail: Mailbox) {
        let Ok(account) = mail.account.with_value(|a| a.incoming_key()) else {
            return;
        };
        self.generation.update(|n| *n = n.wrapping_add(1));
        let version = self.generation.get_untracked();
        mail.tasks.run_blocking(
            "Read mail reminders",
            move || reminders::list(&account),
            move |r| {
                if self.generation.try_get_untracked() != Some(version) {
                    return;
                }
                match r {
                    Ok(items) => self.items.set(items),
                    Err(e) => self.notice.set(e.to_string()),
                }
            },
        );
    }
    fn update(
        self,
        mail: Mailbox,
        work: impl FnOnce(String) -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.saving.get_untracked() {
            return;
        }
        let Ok(key) = mail.account.with_value(|a| a.incoming_key()) else {
            return;
        };
        self.saving.set(true);
        let session = self.session.get_untracked();
        mail.tasks.run_blocking(
            "Save mail reminder",
            move || work(key),
            move |r| {
                if self.session.try_get_untracked().is_none() {
                    return;
                }
                if r.is_ok() {
                    self.wake.set(0);
                    mail.folder.sync_revision.update(|v| *v = v.wrapping_add(1));
                }
                if !self.finish_save(session) {
                    return;
                }
                if r.is_ok() {
                    mail.reload_list(false);
                }
                match r {
                    Ok(()) if self.target.get_untracked().is_some() => self.close(),
                    Ok(()) => self.refresh(mail),
                    Err(e) => self.notice.set(e.to_string()),
                }
            },
        );
    }
    fn save(self, mail: Mailbox) {
        let Some(target) = self.target.get_untracked() else {
            return;
        };
        let due = match Moment::from_cli(&self.at.get_untracked()) {
            Ok(p) => p.due,
            Err(_) => {
                self.notice.set(text("mail-reminder-time-invalid"));
                return;
            }
        };
        let kind = self.kind.get_untracked();
        self.update(mail, move |key| {
            reminders::set(
                &key,
                &target.location,
                kind,
                due,
                target.revision.as_deref(),
            )
            .map(|_| ())
        });
    }
    pub(super) fn changed(self) {
        self.wake.set(0);
    }
    pub(super) fn start(self, mail: Mailbox) {
        let working = RwSignal::new(false);
        let tick = move || {
            let now = Utc::now().timestamp();
            if working.get_untracked() || now < self.wake.get_untracked() {
                return;
            }
            working.set(true);
            self.wake.set(now + 30);
            mail.tasks.run_blocking(
                "Check mail reminders",
                move || reminders::tick(search::sources()?.into_keys()),
                move |r| {
                    if working.try_get_untracked().is_none() {
                        return;
                    }
                    working.set(false);
                    match r {
                        Ok(reminders::Delivery {
                            notices,
                            next,
                            errors,
                        }) => {
                            if !errors.is_empty() {
                                self.notice.set(errors.join(" · "));
                            }
                            let elapsed =
                                self.deadline.get_untracked().is_some_and(|due| due <= now);
                            self.deadline.set(next);
                            if let Some(next) = next {
                                self.wake.update(|w| *w = (*w).min(next));
                            }
                            let key = mail.account.with_value(|a| a.incoming_key().ok());
                            if elapsed || notices.iter().any(|(k, _)| Some(k) == key.as_ref()) {
                                if !mail.folder.fetching.get_untracked() && key.is_some() {
                                    mail.reload_list(false);
                                }
                                mail.folder.sync_revision.update(|n| *n = n.wrapping_add(1));
                            }
                            if !notices.is_empty() {
                                Report::new(
                                    Level::Info,
                                    gds::t_untracked!(
                                        "mail-reminder-due-count",
                                        count = notices.len() as i64
                                    ),
                                )
                                .details(notices.into_iter().map(|(_, r)| r.subject))
                                .show();
                            }
                            if self.open.get_untracked()
                                && self.target.with_untracked(Option::is_none)
                            {
                                self.refresh(mail);
                            }
                        }
                        Err(e) => self.notice.set(e.to_string()),
                    }
                },
            );
        };
        tick();
        let interval = zgui::view::time::set_interval(StdDuration::from_secs(1), tick);
        on_cleanup_local(move || drop(interval));
    }
    fn form(self, mail: Mailbox) -> AnyView {
        let kind_options = vec![
            SegmentedOption::new("later", text("mail-reminder-later")),
            SegmentedOption::new("follow", text("mail-reminder-follow")),
        ];
        let kind_value = Signal::derive_local(move || {
            match self.kind.get() {
                Kind::Later => "later",
                Kind::FollowUp => "follow",
            }
            .to_owned()
        });
        AnyView::new(view! {column(class="mail-folder-dialog"){
            text {{move ||self.target.with(|t|t.as_ref().map(|v|v.title.clone()).unwrap_or_default())}}
            row(class="mail-schedule-actions"){
                SegmentedControl(
                    options = kind_options,
                    value = kind_value,
                    size = SegmentedSize::Sm,
                    on_change = UnsyncCallback::new(move |next: String| {
                        self.kind.set(if next == "follow" {
                            Kind::FollowUp
                        } else {
                            Kind::Later
                        });
                    }),
                )
            }
            text(class="mail-search-status") {{move ||text(if self.kind.get()==Kind::Later {"mail-reminder-hide"} else {"mail-reminder-clear"})}}
            InputField(value=self.at,label=text("mail-reminder-when"),placeholder="YYYY-MM-DD HH:MM") {}
            row(class="mail-schedule-actions") {
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.close()) {{text("mail-file-cancel")}}
                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.saving.get()),on:click=move |_|self.save(mail)) {{text("mail-reminder-save")}}
            }
        }})
    }
    fn row(self, mail: Mailbox, r: Reminder) -> AnyView {
        let key = mail.account.with_value(|a| a.incoming_key().ok());
        let location = Location {
            folder: r.folder.clone(),
            epoch: r.epoch,
            uid: r.uid,
        };
        let dest = location.clone();
        let title = if r.subject.is_empty() {
            text("mail-no-subject")
        } else {
            r.subject
        };
        let edit = Edit {
            location,
            title: title.clone(),
            revision: Some(r.revision.clone()),
        };
        let wall = mail.ui.display.epoch(r.due);
        let edit_time = DateTime::from_timestamp(r.due, 0)
            .map(|t| t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let label = format!(
            "{} · {} · {}",
            text(if r.kind == Kind::Later {
                "mail-reminder-later"
            } else {
                "mail-reminder-follow"
            }),
            wall,
            r.original_folder
        );
        AnyView::new(
            view! {column(class="mail-folder-setting mail-reminder-row"){
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|{if let Some(key)=&key{
                    self.close();mail.locate_message(key.clone(),dest.folder.clone(),dest.epoch,dest.uid);
                }}) {{title}}
                text(class="mail-search-status") {{label}}
                row(class="mail-schedule-actions") {
                    {r.notified.then(||view!{text(class="mail-search-status"){{text("mail-reminder-due")}}})}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::Clock,on:click=move |_|self.edit(edit.clone(),r.kind,edit_time.clone())) {{text("mail-reminder-reschedule")}}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,icon=IconName::Check,disabled=Signal::derive_local(move||self.saving.get()),
                        on:click=move |_|{let rev=r.revision.clone();self.update(mail,move |key|reminders::dismiss(&key,&rev));}) {{text("mail-reminder-done")}}
                }
            }},
        )
    }
    pub(super) fn dialog(self, mail: Mailbox) -> AnyView {
        let open = Binding::controlled(
            Signal::derive_local(move || self.open.get()),
            move |show: bool| {
                if !show {
                    self.close();
                }
            },
        );
        AnyView::new(view! {ModalDialog(open=open,size=DialogSize::Md){
            column(class="mail-folder-dialog"){
                DialogTitle {{move ||text(if self.target.with(Option::is_some){"mail-reminder-set"}else{"mail-reminder-title"})}}
                {move ||if self.target.with(Option::is_some){self.form(mail)}else{AnyView::new(view!{
                    scroll(class="mail-folder-scroll"){column(class="mail-folder-dialog"){
                        {move ||self.items.with(Vec::is_empty).then(||view!{text(class="mail-search-status"){{text("mail-reminder-empty")}}})}
                        {move ||self.items.get().into_iter().map(|r|self.row(mail,r)).collect::<Vec<_>>()}
                    }}
                })}}
                {move || (!self.notice.with(String::is_empty)).then(|| view! {
                    text(class="mail-search-status",a11y:role=Role::Status) {{move ||self.notice.get()}}
                })}
                row(class="mail-schedule-actions") {
                    box(class="mail-list-spacer") {}
                    Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.close()) {{text("mail-close")}}
                }
            }
        }})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_late_save_cannot_release_or_close_the_reopened_form() {
        zgui::reactive::Owner::new().with(|| {
            let p = Panel::new();
            let edit = |uid| Edit {
                location: Location {
                    folder: "INBOX".into(),
                    epoch: 7,
                    uid,
                },
                title: format!("Message {uid}"),
                revision: Some(format!("v{uid}")),
            };
            p.edit(edit(1), Kind::Later, "old".into());
            let old_form = p.session.get_untracked();
            let old_list = p.generation.get_untracked();
            p.saving.set(true);
            p.close();
            p.edit(edit(2), Kind::FollowUp, "new".into());
            p.saving.set(true);
            assert!(!p.finish_save(old_form));
            assert!(p.open.get_untracked() && p.saving.get_untracked());
            assert_ne!(p.generation.get_untracked(), old_list);
            assert_eq!(
                p.target.get_untracked().unwrap().revision.as_deref(),
                Some("v2")
            );
            assert_eq!(p.at.get_untracked(), "new");
            assert!(p.finish_save(p.session.get_untracked()));
            assert!(!p.saving.get_untracked());
        });
    }
}
