//! Search the current account's offline cache without disturbing its open document.
use std::{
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
use crate::features::search::{self, Hit, Progress, Scope};

const PAGE_SIZE: usize = 20;

#[derive(Clone, Copy)]
pub(super) struct Search {
    field: NodeRef,
    open: RwSignal<bool>,
    query: RwSignal<String>,
    folder_only: RwSignal<bool>,
    found: RwSignal<Rc<Vec<Hit>>, LocalStorage>,
    offset: RwSignal<usize>,
    more: RwSignal<bool>,
    busy: RwSignal<bool>,
    notice: RwSignal<String>,
    request: StoredValue<Arc<AtomicU64>, LocalStorage>,
}

impl Search {
    pub(super) fn new() -> Self {
        Self {
            field: NodeRef::new(),
            open: RwSignal::new(false),
            query: RwSignal::new(String::new()),
            folder_only: RwSignal::new(false),
            found: RwSignal::new_local(Rc::default()),
            offset: RwSignal::new(0),
            more: RwSignal::new(false),
            busy: RwSignal::new(false),
            notice: RwSignal::new(String::new()),
            request: StoredValue::new_local(Arc::default()),
        }
    }

    pub(super) fn focus(self) {
        self.field.focus();
        self.field.select_all();
    }
    fn submit(self, mail: Mailbox) {
        if !self.query.with_untracked(|q| q.trim().is_empty()) {
            mail.profiles.close();
            self.open.set(true);
            self.run(mail, 0, false);
        }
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
                    if empty {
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
                disabled = Signal::derive_local(move || self.query.with(|q| q.trim().is_empty())),
                on:click = move |_| self.submit(mail))
        }));
        AnyView::new(view! {
            row(class = "mail-toolbar-search", on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if ev.modifiers.is_empty() {
                    if ev.key == Key::Named(NamedKey::Enter) && !local {
                        ev.prevent_default(); self.submit(mail);
                    } else if ev.key == Key::Named(NamedKey::Escape) && self.is_open() {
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

    pub(super) fn is_open(self) -> bool {
        self.open.get()
    }

    pub(super) fn close(self) {
        self.invalidate();
        self.open.set(false);
    }

    fn reset(self) {
        self.invalidate();
        self.found.set(Rc::default());
        self.offset.set(0);
        self.more.set(false);
        self.notice.set(String::new());
    }

    fn run(self, mail: Mailbox, offset: usize, rebuild: bool) {
        self.reset();
        let query = self.query.get_untracked();
        if query.trim().is_empty() {
            return;
        }
        let account = match mail.account.with_value(|a| a.incoming_key()) {
            Ok(account) => account,
            Err(error) => {
                self.notice.set(error.to_string());
                return;
            }
        };
        let scope = Scope {
            account: Some(account),
            folder: self
                .folder_only
                .get_untracked()
                .then(|| mail.active_folder.get_untracked()),
        };
        let current = self.request.get_value();
        let generation = current.load(Ordering::Relaxed);
        self.busy.set(true);
        self.notice.set(text("mail-search-working"));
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
                search::find(&query, &scope, PAGE_SIZE + 1, offset, rebuild, |progress| {
                    tx.send_replace(Some(progress));
                    current.load(Ordering::Relaxed) == generation
                })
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
                    Ok(mut hits) => {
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
                && !self.query.get_untracked().trim().is_empty()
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
                        PageTitle {{text("mail-search-title")}}
                    }
                    row(class = "mail-search-scopes") {
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, icon = IconName::FolderOpen,
                            on:click = move |_| { self.folder_only.update(|v| *v = !*v); self.run(mail, 0, false); }) {
                            {move || if self.folder_only.get() {
                                gds::t!("mail-search-folder", folder = mail.active_folder.get())
                            } else { text("mail-search-all-folders") }}
                        }
                        IconButton(size = ButtonSize::IconSm, icon = IconName::RotateCw, label = text("mail-search-rebuild"),
                            disabled = Signal::derive_local(move || self.query.with(|q| q.trim().is_empty()) || self.busy.get()),
                            on:click = move |_| self.run(mail, 0, true))
                    }
                    text(class = "mail-search-status", a11y:role = zgui::vocab::Role::Status) {{move || self.notice.get()}}
                    scroll(class = "mail-search-scroll") {
                        column(class = "mail-search-results") {
                            {move || self.found.with(|hits| hits.iter().map(|hit| {
                                let folder = hit.folder.clone();
                                let epoch = hit.uid_validity;
                                let uid = hit.uid;
                                let heading = if hit.subject.is_empty() { text("mail-no-subject") } else { hit.subject.clone() };
                                let address = format!("{} · {}", hit.folder, hit.sender);
                                let snippet = if hit.body_cached { hit.excerpt.clone() } else { text("mail-search-header-only") };
                                let open = move || {
                                    self.close();
                                    mail.open_cached_hit(folder.clone(), epoch, uid);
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
                                        text(class = "mail-list-subject") {{heading}}
                                        text(class = "mail-list-from") {{address}}
                                        text(class = "mail-list-excerpt") {{snippet}}
                                    }
                                }.into_view()
                            }).collect::<Vec<_>>())}
                        }
                    }
                    row(class = "mail-search-pagination") {
                        IconButton(icon = IconName::ArrowLeft, label = text("mail-newer"),
                            disabled = Signal::derive_local(move || self.offset.get() == 0 || self.busy.get()),
                            on:click = move |_| self.run(mail, self.offset.get_untracked().saturating_sub(PAGE_SIZE), false))
                        IconButton(icon = IconName::ArrowRight, label = text("mail-older"),
                            disabled = Signal::derive_local(move || !self.more.get() || self.busy.get()),
                            on:click = move |_| self.run(mail, self.offset.get_untracked() + PAGE_SIZE, false))
                    }
                }
            }
        })
    }
}
