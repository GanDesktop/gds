use super::*;
use crate::{entities::draft_replica::Conflict, features::draft::replica::Resolution};
use gds::ui::{
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    icon::IconName,
};
use zgui::reactive::{RenderEffect, on_cleanup_local};

#[derive(Clone, Copy)]
pub(super) struct Panel {
    pub(super) managed: RwSignal<bool>,
    offline: RwSignal<bool>,
    timer: RwSignal<bool>,
    busy: RwSignal<bool>,
    again: RwSignal<bool>,
    notice: RwSignal<String>,
    pub(super) conflicts: RwSignal<Vec<Conflict>, LocalStorage>,
    selected: RwSignal<Option<Uuid>, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
}
impl Panel {
    pub fn new(offline: RwSignal<bool>) -> Self {
        Self {
            managed: RwSignal::new(false),
            offline,
            timer: RwSignal::new(false),
            busy: RwSignal::new(false),
            again: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            conflicts: RwSignal::new_local(Vec::new()),
            selected: RwSignal::new_local(None),
            open: RwSignal::new_local(false),
        }
    }
}
impl Draft {
    pub(super) fn watch_server(self) {
        let watcher = RenderEffect::new(move |previous: Option<(bool, bool)>| {
            let now = (self.server.offline.get(), self.loading.get());
            if previous != Some(now)
                && now == (false, false)
                && (self.server.managed.get_untracked()
                    || self.folder.get_untracked()
                    || !self.local.entries.with_untracked(Vec::is_empty))
            {
                self.defer_server_sync();
            }
            now
        });
        on_cleanup_local(move || drop(watcher));
    }
    pub(super) fn defer_server_sync(self) {
        if self.server.offline.get_untracked()
            || self.server.timer.get_untracked()
            || !self.account.with_value(|a| a.has_incoming())
        {
            return;
        }
        self.server.timer.set(true);
        let revision = self.local.revision.get_untracked();
        let wait =
            Gds::current()
                .tasks()
                .scope()
                .spawn_named("Allow draft typing to settle", async {
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                });
        self.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                if wait.await.is_err() || self.server.timer.try_update(|v| *v = false).is_none() {
                    return;
                }
                if self.local.revision.get_untracked() == revision {
                    self.server_sync();
                } else {
                    self.defer_server_sync();
                }
            }))
        });
    }
    pub(super) fn server_sync(self) {
        if self.server.offline.get_untracked() {
            self.server.notice.set(text("mail-server-draft-offline"));
            return;
        }
        if !self.account.with_value(|a| a.has_incoming()) {
            return;
        }
        let Some(store) = self.local.store.get_untracked() else {
            return;
        };
        if self.server.busy.get_untracked() {
            self.server.again.set(true);
            return;
        }
        let account = self.account.get_value();
        let revision = self.local.revision.get_untracked();
        let protected = self.is_editor().then(|| self.local.active.get_untracked());
        self.server.busy.set(true);
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Synchronize server drafts",
            move || -> Result<_> {
                for source in transport::draft_replica::accepted_sources(&account)? {
                    store.acknowledge_source(&source)?;
                }
                let report = store.server_sync(protected, |req| {
                    transport::draft_replica::synchronize(&account, req)
                })?;
                let (entries, conflicts) = store.server_entries()?;
                Ok((report, entries, conflicts))
            },
        );
        self.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let result = task.await.map_err(anyhow::Error::from).and_then(|v| v);
                if self.server.busy.try_update(|v| *v = false).is_none() {
                    return;
                }
                match result {
                    Ok((report, entries, conflicts)) => {
                        self.update_server_entries(revision, entries, conflicts);
                        self.server.notice.set(if !report.errors.is_empty() {
                            report.errors.join("\n")
                        } else if let Some(folder) = report.folder {
                            gds::t_untracked!("mail-server-draft-synced", folder = folder)
                        } else {
                            text("mail-server-draft-map")
                        });
                    }
                    Err(e) => self.server.notice.set(e.to_string()),
                }
                if self.server.again.get_untracked() {
                    self.server.again.set(false);
                    self.defer_server_sync();
                }
            }))
        });
    }
    fn update_server_entries(
        self,
        started: u64,
        mut entries: Vec<Entry>,
        conflicts: Vec<Conflict>,
    ) {
        // An asynchronous response must never replace newer text in the open editor.
        if self.local.revision.get_untracked() != started {
            for row in self
                .local
                .entries
                .get_untracked()
                .into_iter()
                .filter(|e| e.revision > started)
            {
                entries.retain(|e| e.id != row.id);
                entries.insert(0, row);
            }
        }
        self.local.entries.set(entries);
        self.server.conflicts.set(conflicts);
    }
    pub(super) fn server_button(self) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        AnyView::new(
            view! { Button(icon=IconName::RefreshCw,size=ButtonSize::Sm,variant=ButtonVariant::Ghost,
            disabled=Signal::derive_local(move||!incoming||self.server.busy.get()||self.loading.get()||self.server.offline.get()),
            on:click=move |_|self.server_sync()){{text("mail-server-draft-sync")}} },
        )
    }
    pub(super) fn server_notices(self) -> AnyView {
        AnyView::new(move || {
            let notice = if self.server.offline.get() {
                text("mail-server-draft-offline")
            } else if self.server.busy.get() {
                text("mail-server-draft-syncing")
            } else {
                self.server.notice.get()
            };
            let mut rows = Vec::new();
            if !notice.is_empty() {
                rows.push(AnyView::new(view! {text(class="mail-status"){{notice}}}));
            }
            for conflict in self.server.conflicts.get() {
                let id = conflict.id;
                let title =
                    self.local
                        .entries
                        .with(|rows| {
                            rows.iter()
                                .find(|e| e.id == id)
                                .map(|e| e.fields.subject.clone())
                        })
                        .or_else(|| {
                            conflict.variants.first().and_then(|v| {
                                v.bundle.fields["subject"].as_str().map(str::to_owned)
                            })
                        })
                        .unwrap_or_default();
                let label = gds::t_untracked!("mail-server-draft-compare", subject = title);
                rows.push(AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,
                    on:click=move |_|{self.server.selected.set(Some(id));self.server.open.set(true);}){{label}}}));
            }
            (!rows.is_empty())
                .then(|| AnyView::new(view! {column(class="mail-draft-sync-notice"){{rows}}}))
        })
    }
    fn summary(fields: &Fields, hashes: &std::collections::BTreeMap<Uuid, String>) -> String {
        use crate::entities::rich_body::Style;
        let mut lines = Vec::new();
        let from = fields
            .identity
            .as_ref()
            .map(|i| i.from.as_str())
            .or(fields.sender_hint.as_deref())
            .unwrap_or_default();
        for (label, value) in [
            ("mail-from", from),
            ("mail-subject", fields.subject.as_str()),
            ("mail-to", &fields.to),
            ("mail-cc", &fields.cc),
            ("mail-bcc", &fields.bcc),
        ] {
            if !value.is_empty() {
                lines.push(format!("{}  {value}", text(label)));
            }
        }
        lines.push(String::new());
        lines.push(fields.alternatives().0);
        for span in &fields.format.0 {
            let name = match span.style {
                Style::Bold => "mail-rich-bold",
                Style::Italic => "mail-rich-italic",
                _ => continue,
            };
            if let Some(content) = fields.body.get(span.range.clone()) {
                lines.push(format!("{}  {}", text(name), content));
            }
        }
        for a in &fields.attachments {
            let checksum = hashes
                .get(&a.id)
                .and_then(|value| value.get(..12))
                .unwrap_or_default();
            lines.push(format!(
                "{}  ({})  {checksum}",
                a.name,
                super::super::document::format_bytes(a.size)
            ));
        }
        lines.join("\n")
    }
    fn resolve(self, id: Uuid, choice: Resolution, tag: String) {
        let Some(store) = self.local.store.get_untracked() else {
            return;
        };
        let revision = self.local.revision.get_untracked();
        self.server.open.set(false);
        let task = Gds::current().tasks().scope().spawn_blocking_named(
            "Keep compared draft versions",
            move || -> Result<_> {
                store.resolve_server(id, choice, Some(&tag))?;
                store.server_entries()
            },
        );
        self.tasks.with_owner(|| {
            drop(zgui::task::spawn_local(async move {
                let reply = task.await.map_err(anyhow::Error::from).and_then(|r| r);
                if self.server.open.try_get_untracked().is_none() {
                    return;
                }
                match reply {
                    Ok((entries, conflicts)) => {
                        self.update_server_entries(revision, entries, conflicts);
                        self.server_sync();
                    }
                    Err(e) => self.server.notice.set(e.to_string()),
                }
            }))
        });
    }
    pub(super) fn compare_dialog(self) -> AnyView {
        AnyView::new(
            view! {ModalDialog(open=self.server.open,size=DialogSize::Lg){column(class="mail-source-panel"){
                DialogTitle{{text("mail-server-draft-title")}}
                {move||{
                    let id=self.server.selected.get()?;
                    let record=self.server.conflicts.with(|v|v.iter().find(|c|c.id==id).cloned())?;
                    let tag=self.local.entries.with(|items|Store::comparison_tag(id,items.iter().find(|e|e.id==id).map(|e|&e.fields),&record)).ok()?;
                    let original=tag.clone();let all=tag.clone();
                    let local=self.local.entries.with(|v|v.iter().find(|e|e.id==id).map(|e|Self::summary(&e.fields,&record.local_files))).unwrap_or_else(||text("mail-server-draft-deleted"));
                    let mut rows=vec![AnyView::new(view!{text(class="mail-draft-compare-heading"){{text("mail-server-draft-local")}}}),AnyView::new(view!{text(class="mail-draft-compare-text"){{local}}})];
                    if record.variants.is_empty(){rows.push(AnyView::new(view!{text(class="mail-draft-compare-heading"){{text("mail-server-draft-removed")}}}));
                        let tag=tag.clone();
                        rows.push(AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.resolve(id,Resolution::Server(0),tag.clone())){{text("mail-server-draft-use-deletion")}}}));}
                    for (index,var) in record.variants.iter().enumerate() {
                        let title=gds::t_untracked!("mail-server-draft-version",folder=var.head.folder.clone(),uid=var.head.uid as i64);
                        let contents=serde_json::from_value::<Fields>(var.bundle.fields.clone()).map(|f|Self::summary(&f,&var.bundle.checksums)).unwrap_or_default();
                        rows.push(AnyView::new(view!{text(class="mail-draft-compare-heading"){{title}}}));
                        rows.push(AnyView::new(view!{text(class="mail-draft-compare-text"){{contents}}}));
                        let tag=tag.clone();
                        rows.push(AnyView::new(view!{Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.resolve(id,Resolution::Server(index),tag.clone())){{text("mail-server-draft-use-server")}}}));
                    }
                    Some(AnyView::new(view!{column(class="mail-draft-compare-sheet"){
                        scroll(class="mail-draft-compare-scroll"){column(class="mail-draft-compare-content"){{rows}}}
                        row(class="mail-rich-actions"){
                            Button(size=ButtonSize::Sm,on:click=move |_|self.resolve(id,Resolution::Local,original.clone())){{text("mail-server-draft-use-local")}}
                            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,on:click=move |_|self.resolve(id,Resolution::Both,all.clone())){{text("mail-server-draft-keep-both")}}
                        }
                    }}))
                }}
            }}},
        )
    }
}
