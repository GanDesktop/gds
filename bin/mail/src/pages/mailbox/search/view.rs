use super::*;
use gds::ui::page::{ContentPageProps, PageHeaderProps, PageTableAreaProps, PageTitleProps};

impl Search {
    fn source_label(self, mail: Mailbox) -> Option<String> {
        let range = self.range.get();
        if range == Range::All {
            return None;
        }
        let origin = self.origin.get();
        let account = self.scoped_account.get().unwrap_or_else(|| {
            if let Some(Origin::Account { profile, .. }) = &origin
                && !mail
                    .account
                    .with_value(|a| a.profile_key().is_ok_and(|id| &id == profile))
            {
                return "…".into();
            }
            mail.account
                .with_value(|a| a.identity())
                .unwrap_or_default()
        });
        Some(if account.is_empty() {
            text("mail-search-source-unavailable")
        } else {
            match origin {
                Some(Origin::Account {
                    folder: Some(folder),
                    ..
                }) => format!("{account} · {folder}"),
                _ if range == Range::Folder => {
                    format!("{account} · {}", mail.folder.active.get())
                }
                _ => account,
            }
        })
    }

    fn coverage_label(self) -> Option<String> {
        let coverage = self.coverage.get();
        let mut details = Vec::new();
        if coverage.headers_only > 0 {
            details.push(gds::t!(
                "mail-search-missing-bodies",
                count = coverage.headers_only
            ));
        }
        if coverage.missing_headers > 0 {
            details.push(gds::t!(
                "mail-search-missing-headers",
                count = coverage.missing_headers
            ));
        }
        if coverage.unvisited_folders > 0 {
            details.push(gds::t!(
                "mail-search-unvisited",
                count = coverage.unvisited_folders
            ));
        }
        (!details.is_empty()).then(|| details.join(" · "))
    }

    fn controls(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            scroll(class = "mail-search-controls") {
                column(class = "mail-search-options") {
                    row(class = "mail-search-scopes") {
                        {self.scope_controls(mail)}
                        {move || (!self.unified.get() || self.advanced.get()).then(|| self.library.actions(self))}
                        Button(size = ButtonSize::Sm, variant = ButtonVariant::Outline, icon = IconName::ListFilter,
                            toggled = Signal::derive_local(move || self.advanced.get()),
                            on:click = move |_| self.advanced.update(|v| *v = !*v)) {{text("mail-search-filters")}}
                        {move || (!self.unified.get() && self.advanced.get()).then(|| view! {
                            IconButton(size = ButtonSize::IconSm, icon = IconName::RotateCw, label = text("mail-search-rebuild"),
                                disabled = Signal::derive_local(move || self.query.with(|q| q.trim().is_empty()) || self.busy.get()),
                                on:click = move |_| self.run(mail, 0, true))
                        }.into_view())}
                    }
                    {move || (!self.unified.get()).then(|| self.server_controls(mail))}
                    {move || self.source_label(mail).map(|label| view! {text(class = "mail-search-status") {{label}}})}
                    {move || self.advanced.get().then(|| self.filter_panel(mail))}
                    {move || self.coverage_label().map(|label| view! {text(class = "mail-search-status") {{label}}})}
                }
            }
        })
    }

    pub(in crate::pages::mailbox) fn view(self, mail: Mailbox) -> AnyView {
        let cancellation = self.request.get_value();
        on_cleanup_local(move || {
            cancellation.fetch_add(1, Ordering::Relaxed);
        });
        let refresh = RenderEffect::new(move |before: Option<(bool, u64)>| {
            let now = (self.open.get(), mail.folder.sync_revision.get());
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
                ContentPage(on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if !mail.keys.composing.get_untracked() && ev.modifiers.held().is_empty() && ev.key == Key::Named(NamedKey::Escape) {
                        ev.prevent_default();
                        ev.stop_propagation();
                        self.close();
                    }
                }) {
                    PageHeader {
                        IconButton(icon = IconName::ArrowLeft, label = text("mail-back"), on:click = move |_| self.close())
                        PageTitle {{move || self.library.active.with(|saved| saved.as_ref().map(|s| s.name.clone()))
                            .unwrap_or_else(|| text(if self.unified.get() { "mail-unified" } else { "mail-search-title" }))}}
                        {move || self.unified.get().then(|| view! {
                            text(class = "mail-search-status") {{move || gds::t!("mail-unified-unread", count = self.unread.get() as i64)}}
                        })}
                    }
                    {self.controls(mail)}
                    PageTableArea {{self.results(mail)}}
                    for _footer in move || (!self.found.with(|hits| hits.is_empty()) || self.offset.get() > 0 || self.more.get()).then_some(()), key = |_: &()| () {
                        row(class = "mail-search-pagination") {
                            text(class = "mail-search-status", a11y:role = zgui::vocab::Role::Status) {{move || {
                                self.found.with(|hits| (!hits.is_empty()).then(|| self.notice.get())).unwrap_or_default()
                            }}}
                            box(class = "mail-list-spacer") {}
                            for _pages in move || (self.offset.get() > 0 || self.more.get()).then_some(()), key = |_: &()| () {
                                row {
                                    IconButton(icon = IconName::ArrowLeft, label = text("mail-newer"),
                                        disabled = Signal::derive_local(move || self.offset.get() == 0 || self.busy.get()),
                                        on:click = move |_| self.run_page(mail, self.offset.get_untracked().saturating_sub(PAGE_SIZE), false, true))
                                    IconButton(icon = IconName::ArrowRight, label = text("mail-older"),
                                        disabled = Signal::derive_local(move || !self.more.get() || self.busy.get()),
                                        on:click = move |_| self.run_page(mail, self.offset.get_untracked() + PAGE_SIZE, false, true))
                                }
                            }
                        }
                    }
                }
            }
        })
    }
}
