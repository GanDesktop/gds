//! Browse and search cached mail across enabled accounts, retaining its source identity.
mod filters;
mod library;
mod server;
use crate::entities::saved_search::{Definition, Origin, Saved};
use library::Library;
use std::{
    collections::HashMap,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        page::{PageHeaderProps, PageTitleProps},
    },
};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, StoredValue, on_cleanup_local},
};
use zgui_ui_primitives::Binding;

use super::Mailbox;
use crate::features::search::{self, Coverage, Criteria, Hit, Progress};

const PAGE_SIZE: usize = 20;

#[derive(Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) enum Range {
    #[default]
    Account,
    Folder,
    All,
}

#[derive(Clone)]
pub(super) struct Bookmark {
    origin: Option<Origin>,
    saved: Option<Saved>,
    query: String,
    range: Range,
    criteria: Criteria,
    unified: bool,
    server_limit: Option<usize>,
    offset: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Search {
    pub(super) library: Library,
    origin: RwSignal<Option<Origin>, LocalStorage>,
    field: NodeRef,
    open: RwSignal<bool>,
    query: RwSignal<String>,
    range: RwSignal<Range>,
    unified: RwSignal<bool>,
    advanced: RwSignal<bool>,
    criteria: RwSignal<Criteria, LocalStorage>,
    names: RwSignal<HashMap<String, String>, LocalStorage>,
    unread: RwSignal<u64>,
    scoped_account: RwSignal<Option<String>>,
    coverage: RwSignal<Coverage>,
    found: RwSignal<Rc<Vec<Hit>>, LocalStorage>,
    offset: RwSignal<usize>,
    more: RwSignal<bool>,
    busy: RwSignal<bool>,
    server_limit: RwSignal<Option<usize>>,
    snapshot: RwSignal<Arc<search::server::Snapshot>, LocalStorage>,
    notice: RwSignal<String>,
    request: StoredValue<Arc<AtomicU64>, LocalStorage>,
}

impl Search {
    pub(super) fn new() -> Self {
        Self {
            library: Library::new(),
            origin: RwSignal::new_local(None),
            field: NodeRef::new(),
            open: RwSignal::new(false),
            query: RwSignal::new(String::new()),
            range: RwSignal::new(Range::Account),
            unified: RwSignal::new(false),
            advanced: RwSignal::new(false),
            criteria: RwSignal::new_local(Criteria::default()),
            names: RwSignal::new_local(HashMap::new()),
            unread: RwSignal::new(0),
            scoped_account: RwSignal::new(None),
            coverage: RwSignal::new(Coverage::default()),
            found: RwSignal::new_local(Rc::default()),
            offset: RwSignal::new(0),
            more: RwSignal::new(false),
            busy: RwSignal::new(false),
            server_limit: RwSignal::new(None),
            snapshot: RwSignal::new_local(Arc::default()),
            notice: RwSignal::new(String::new()),
            request: StoredValue::new_local(Arc::default()),
        }
    }

    pub(super) fn leave(self) {
        self.close();
        self.origin.set(None);
        self.library.active.set(None);
        self.unified.set(false);
        self.range.set(Range::Account);
        self.server_limit.set(None);
        self.criteria.set(Criteria::default());
        self.advanced.set(false);
        self.query.set(String::new());
    }

    pub(super) fn focus(self) {
        self.field.focus();
        self.field.select_all();
    }
    pub(super) fn is_unified(self) -> bool {
        self.is_open() && self.unified.get()
    }

    fn bookmark(self) -> Bookmark {
        Bookmark {
            origin: self.origin.get_untracked(),
            saved: self.library.active.get_untracked(),
            query: self.query.get_untracked(),
            range: self.range.get_untracked(),
            criteria: self.criteria.get_untracked(),
            unified: self.unified.get_untracked(),
            server_limit: self.server_limit.get_untracked(),
            offset: self.offset.get_untracked(),
        }
    }
    pub(super) fn restore(self, mail: Mailbox, state: Bookmark) {
        mail.archive.close();
        self.origin.set(state.origin);
        self.library.active.set(state.saved);
        self.query.set(state.query);
        self.criteria.set(state.criteria);
        self.range.set(state.range);
        self.server_limit.set(state.server_limit);
        self.unified.set(state.unified);
        self.advanced.set(false);
        mail.conversations.close();
        mail.profiles.close();
        mail.draft.visible.set(false);
        self.open.set(true);
        self.run(mail, state.offset, false);
    }
    pub(super) fn refresh_scope(self, mail: Mailbox) {
        if mail.fetching.get_untracked() {
            return;
        }
        let definition = match self.definition(mail) {
            Ok(definition) => definition,
            Err(error) => {
                mail.status.set(error.to_string());
                return;
            }
        };
        let request = mail.request_id();
        mail.status.set(text("mail-receiving"));
        mail.run_blocking(
            "Refresh searched mail folders",
            move || search::refresh(&definition),
            move |result| {
                mail.sync_revision.update(|v| *v += 1);
                if mail.request.get_untracked() != request {
                    return;
                }
                mail.fetching.set(false);
                match result {
                    Ok(failures) if failures.is_empty() => {
                        mail.status.set(text("mail-unified-updated"));
                        mail.conversations.notify_new(mail);
                    }
                    Ok(failures) => mail.status.set(failures.join(" · ")),
                    Err(error) => mail.status.set(error.to_string()),
                }
            },
        );
    }

    pub(super) fn unified(self, mail: Mailbox) {
        mail.archive.close();
        self.restore(
            mail,
            Bookmark {
                origin: None,
                saved: None,
                query: String::new(),
                range: Range::All,
                criteria: Criteria::default(),
                unified: true,
                server_limit: None,
                offset: 0,
            },
        );
    }
    fn definition(self, mail: Mailbox) -> anyhow::Result<Definition> {
        let range = self.range.get_untracked();
        let origin = if let Some(pinned) = self.origin.get_untracked() {
            pinned
        } else if self.unified.get_untracked() {
            Origin::All {
                folder: Some("INBOX".into()),
            }
        } else if range == Range::All {
            Origin::All { folder: None }
        } else {
            Origin::Account {
                profile: mail.account.with_value(|a| a.profile_key())?,
                folder: (range == Range::Folder).then(|| mail.active_folder.get_untracked()),
            }
        };
        Ok(Definition {
            phrase: self.query.get_untracked(),
            criteria: self.criteria.get_untracked(),
            origin,
        })
    }

    fn submit(self, mail: Mailbox) {
        mail.archive.close();
        mail.conversations.close();
        mail.profiles.close();
        if !self.open.get_untracked() {
            self.library.active.set(None);
            self.origin.set(None);
        }
        if self.unified.get_untracked() {
            self.range.set(Range::All);
        }
        self.unified.set(false);
        self.open.set(true);
        if self.query.with_untracked(|q| q.trim().is_empty()) {
            self.advanced.set(true);
        }
        self.run(mail, 0, false);
    }

    pub(super) fn bar(self, mail: Mailbox, local: bool) -> AnyView {
        let local = local || !mail.account.with_value(|a| a.has_incoming());
        let phrase = Binding::controlled(
            Signal::derive_local(move || {
                if local {
                    mail.filter.get()
                } else {
                    self.query.get()
                }
            }),
            move |value| {
                if local {
                    mail.filter.set(value);
                    mail.reconcile_filter();
                } else {
                    let empty = value.trim().is_empty();
                    self.query.set(value);
                    self.reset();
                    if empty && self.criteria.get_untracked() == Criteria::default() {
                        self.close();
                    }
                }
            },
        );
        let label = text(if local {
            "mail-filter"
        } else {
            "mail-search-phrase"
        });
        let submit = (!local).then(|| AnyView::new(view! {
            IconButton(size = ButtonSize::IconSm, icon = IconName::ArrowRight, label = text("mail-search-action"),
                on:click = move |_| self.submit(mail))
        }));
        AnyView::new(view! {
            row(class = "mail-toolbar-search", on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if ev.modifiers.is_empty() {
                    if ev.key == Key::Named(NamedKey::Enter) && !local {
                        ev.prevent_default(); self.submit(mail);
                    } else if ev.key == Key::Named(NamedKey::Escape) && self.is_open_untracked() {
                        ev.prevent_default(); self.close();
                    }
                }
            }) {
                InputField(node_ref = self.field, class = "mail-search-phrase", compact = true,
                    clearable = true, leading_icon = IconName::Search,
                    value = phrase, label = label.clone(), placeholder = label) {}
                {submit}
            }
        })
    }

    fn invalidate(self) {
        self.request
            .with_value(|r| r.fetch_add(1, Ordering::Relaxed));
        self.busy.set(false);
    }

    pub(super) fn is_open_untracked(self) -> bool {
        self.open.get_untracked()
    }
    pub(super) fn is_open(self) -> bool {
        self.open.get()
    }

    pub(super) fn close(self) {
        self.invalidate();
        self.open.set(false);
    }

    fn reset(self) {
        self.invalidate();
        self.coverage.set(Coverage::default());
        self.scoped_account.set(None);
        self.found.set(Rc::default());
        self.offset.set(0);
        self.more.set(false);
        self.notice.set(String::new());
    }

    fn run(self, mail: Mailbox, offset: usize, rebuild: bool) {
        self.run_page(mail, offset, rebuild, false)
    }
    fn run_page(self, mail: Mailbox, offset: usize, rebuild: bool, reuse: bool) {
        let previous = self.snapshot.get_untracked();
        let server_limit = self.server_limit.get_untracked();
        let offline = mail.offline.get_untracked();
        self.reset();
        if !reuse {
            self.snapshot.set(Arc::default())
        }
        let query = self.query.get_untracked();
        let unified = self.unified.get_untracked();
        let filters = match self.criteria.get_untracked().filters() {
            Ok(filters) => filters,
            Err(error) => {
                self.notice.set(error.to_string());
                return;
            }
        };
        if !unified && query.trim().is_empty() && filters == Default::default() {
            return;
        }
        let definition = match self.definition(mail) {
            Ok(query) => query,
            Err(error) => {
                self.notice.set(error.to_string());
                return;
            }
        };
        let current = self.request.get_value();
        let generation = current.load(Ordering::Relaxed);
        self.busy.set(true);
        self.notice.set(text(if server_limit.is_some() && !offline {
            "mail-search-server-working"
        } else {
            "mail-search-working"
        }));
        let (tx, mut rx) = tokio::sync::watch::channel(None::<Progress>);
        // Only the newest progress snapshot reaches the GUI if indexing runs ahead of a frame.
        mail.window_owner.with_value(|owner| {
            owner.with(|| {
                drop(zgui::task::spawn_local(async move {
                    while rx.changed().await.is_ok() {
                        let p = *rx.borrow_and_update();
                        if self.request.with_value(|r| r.load(Ordering::Relaxed)) != generation
                            || !self.busy.get_untracked()
                        {
                            break;
                        }
                        if let Some(p) = p.filter(|p| p.pending != 0) {
                            self.notice.set(gds::t_untracked!(
                                "mail-search-progress",
                                done = p.done as i64,
                                total = p.pending.max(p.done) as i64
                            ));
                        }
                    }
                }));
            })
        });
        mail.run_blocking(
            "Search saved mail",
            move || {
                let snapshot = if let Some(limit) = server_limit {
                    if reuse && previous.reusable(&definition, offline, limit) {
                        previous
                    } else {
                        Arc::new(search::server::collect(
                            &definition,
                            offline,
                            limit,
                            || current.load(Ordering::Relaxed) == generation,
                        )?)
                    }
                } else {
                    Arc::default()
                };
                let page = search::page_with_server(
                    &definition,
                    unified,
                    PAGE_SIZE + 1,
                    offset,
                    rebuild,
                    &snapshot,
                    |progress| {
                        tx.send_replace(Some(progress));
                        current.load(Ordering::Relaxed) == generation
                    },
                )?;
                Ok((page, snapshot))
            },
            move |result| {
                if self.request.with_value(|r| r.load(Ordering::Relaxed)) != generation {
                    return;
                }
                self.busy.set(false);
                match result {
                    Err(error) => self
                        .notice
                        .set(format!("{} · {error:#}", text("mail-search-error"))),
                    Ok((page, snapshot)) => {
                        self.snapshot.set(snapshot);
                        let search::Results {
                            mut hits,
                            names,
                            unread: total,
                            coverage,
                            scoped_account,
                        } = page;
                        self.scoped_account.set(scoped_account);
                        self.coverage.set(coverage);
                        self.names.set(names);
                        self.unread.set(total);
                        self.offset.set(offset);
                        self.more.set(hits.len() > PAGE_SIZE);
                        hits.truncate(PAGE_SIZE);
                        self.notice.set(if hits.is_empty() {
                            text("mail-search-empty")
                        } else {
                            gds::t_untracked!(
                                "mail-search-range",
                                first = offset as i64 + 1,
                                last = (offset + hits.len()) as i64
                            )
                        });
                        self.found.set(Rc::new(hits));
                    }
                }
            },
        );
    }

    pub(super) fn view(self, mail: Mailbox) -> AnyView {
        let cancellation = self.request.get_value();
        on_cleanup_local(move || {
            cancellation.fetch_add(1, Ordering::Relaxed);
        });
        let refresh = RenderEffect::new(move |before: Option<(bool, u64)>| {
            let now = (self.open.get(), mail.sync_revision.get());
            if now.0
                && before.is_some_and(|p| p.0 && p.1 != now.1)
                && (self.unified.get_untracked()
                    || !self.query.get_untracked().trim().is_empty()
                    || self.criteria.get_untracked() != Criteria::default())
            {
                self.run(mail, 0, false);
            }
            now
        });
        on_cleanup_local(move || drop(refresh));
        AnyView::new(view! {
            for _search in move || self.open.get().then_some(()), key = |_: &()| () {
                column(class = "mail-search-content", on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if ev.modifiers.is_empty() && ev.key == Key::Named(NamedKey::Escape) {
                        ev.prevent_default(); self.close();
                    }
                }) {
                    PageHeader {
                        IconButton(icon = IconName::ArrowLeft, label = text("mail-back"), on:click = move |_| self.close())
                        PageTitle {{move || self.library.active.with(|v|v.as_ref().map(|s|s.name.clone())).unwrap_or_else(||text(if self.unified.get() { "mail-unified" } else { "mail-search-title" }))}}
                        {move || self.unified.get().then(|| view!{text(class="mail-search-status") {{move || gds::t!("mail-unified-unread",count=self.unread.get() as i64)}}})}
                    }
                    row(class = "mail-search-scopes") {
                        {self.scope_controls(mail)}
                        {self.library.actions(self)}
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,icon=IconName::ListFilter,
                            on:click=move |_|self.advanced.update(|v| *v = !*v)) {{text("mail-search-filters")}}
                        IconButton(size = ButtonSize::IconSm, icon = IconName::RotateCw, label = text("mail-search-rebuild"),
                            disabled = Signal::derive_local(move || self.query.with(|q| q.trim().is_empty()) || self.busy.get()),
                            on:click = move |_| self.run(mail, 0, true))
                    }
                    {move || (!self.unified.get()).then(|| self.server_controls(mail))}
                    {move || (self.range.get()!=Range::All).then(|| {
                        let origin=self.origin.get();
                        let account=self.scoped_account.get().unwrap_or_else(|| {
                            if let Some(Origin::Account{profile,..})=&origin
                                && !mail.account.with_value(|a|a.profile_key().is_ok_and(|id| &id==profile)) {
                                return "…".into();
                            }
                            mail.account.with_value(|a|a.identity()).unwrap_or_default()
                        });
                        let label=if account.is_empty() {text("mail-search-source-unavailable")} else {
                            match origin {
                                Some(Origin::Account{folder:Some(folder),..}) => format!("{account} · {folder}"),
                                _ if self.range.get()==Range::Folder => format!("{account} · {}",mail.active_folder.get()),
                                _ => account,
                            }
                        };
                        view!{text(class="mail-search-status") {{label}}}
                    })}
                    {move || self.advanced.get().then(|| self.filter_panel(mail))}
                    text(class = "mail-search-status", a11y:role = zgui::vocab::Role::Status) {{move || self.notice.get()}}
                    {move || {
                        let coverage=self.coverage.get();
                        let mut details=Vec::new();
                        if coverage.headers_only>0 {details.push(gds::t!("mail-search-missing-bodies",count=coverage.headers_only));}
                        if coverage.missing_headers>0 {details.push(gds::t!("mail-search-missing-headers",count=coverage.missing_headers));}
                        if coverage.unvisited_folders>0 {details.push(gds::t!("mail-search-unvisited",count=coverage.unvisited_folders));}
                        (!details.is_empty()).then(||view!{text(class="mail-search-status") {{details.join(" · ")}}})
                    }}
                    scroll(class = "mail-search-scroll") {
                        column(class = "mail-search-results") {
                            {move || self.found.with(|hits| hits.iter().map(|hit| {
                                let folder = hit.folder.clone();
                                let epoch = hit.uid_validity;
                                let uid = hit.uid;
                                let heading = if hit.subject.is_empty() { text("mail-no-subject") } else { hit.subject.clone() };
                                let name = self.names.with(|labels|labels.get(&hit.account).cloned()).unwrap_or_default();
                                let address = format!("{name} · {} · {}",hit.folder,hit.sender);
                                let account = hit.account.clone();
                                let tags=super::organize::chips(&hit.labels,false);
                                let unread = hit.unread;
                                let flag = unread.then(|| view! { text(class="mail-hit-unread") {{text("mail-search-unread")}} });

                                let mut snippet = if hit.body_cached { hit.excerpt.clone() } else { text("mail-search-header-only") };
                                if hit.server_match {snippet=format!("{} · {snippet}",text("mail-search-server-hit"));}
                                let open = move || {
                                    mail.profiles.previous_search.set(Some(self.bookmark()));
                                    self.close();
                                    mail.locate_message(account.clone(),folder.clone(), epoch, uid);
                                };
                                view! {
                                    column(class = "mail-search-result", tabindex = Focus::Sequential,
                                        a11y:role = zgui::vocab::Role::Button, a11y:label = heading.clone(),
                                        on:click = {let open = open.clone(); move |_| open()},
                                        on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                            if ev.key == Key::Named(NamedKey::Enter) || ev.key.as_str() == Some(" ") {
                                                ev.prevent_default(); open();
                                            }
                                        }) {
                                        row(class="mail-hit-heading") {
                                            {flag}
                                            text(class = "mail-list-subject") {{heading}}
                                        }
                                        text(class = "mail-list-from") {{address}}
                                        {tags}
                                        text(class = "mail-list-excerpt") {{snippet}}
                                    }
                                }.into_view()
                            }).collect::<Vec<_>>())}
                        }
                    }
                    row(class = "mail-search-pagination") {
                        IconButton(icon = IconName::ArrowLeft, label = text("mail-newer"),
                            disabled = Signal::derive_local(move || self.offset.get() == 0 || self.busy.get()),
                            on:click = move |_| self.run_page(mail, self.offset.get_untracked().saturating_sub(PAGE_SIZE), false,true))
                        IconButton(icon = IconName::ArrowRight, label = text("mail-older"),
                            disabled = Signal::derive_local(move || !self.more.get() || self.busy.get()),
                            on:click = move |_| self.run_page(mail, self.offset.get_untracked() + PAGE_SIZE, false,true))
                    }
                }
            }
        })
    }
}
