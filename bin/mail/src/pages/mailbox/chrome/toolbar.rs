//! Commands for the message list, reader and composer.
use super::Mailbox;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName,
        button::{ButtonProps, ButtonSize},
        frame::WindowDragAreaProps,
    },
};
use zgui::prelude::*;

pub(super) fn sidebar_toggle(
    collapsed: Signal<bool, LocalStorage>,
    choice: RwSignal<Option<bool>>,
    rail_only: Signal<bool, LocalStorage>,
) -> AnyView {
    AnyView::new(view! {
        box(class:mail-hidden = move || rail_only.get()) {
                    IconButton(icon = IconName::PanelLeft, label = text("mail-sidebar-toggle"),
                        toggled = Signal::derive_local(move || !collapsed.get()),
                        on:click = move |_| choice.set(Some(!collapsed.get_untracked())))
                }
    })
}

impl Mailbox {
    pub(super) fn toolbar(
        self,
        local: bool,
        collapsed: Signal<bool, LocalStorage>,
        choice: RwSignal<Option<bool>>,
        rail_only: Signal<bool, LocalStorage>,
        split: Signal<bool, LocalStorage>,
        can_split: Signal<bool, LocalStorage>,
    ) -> AnyView {
        let incoming = self.account.with_value(|a| a.has_incoming());
        let search = (local || incoming).then(|| self.search.bar(self, local));
        let receive = move || {
            (incoming && !local && (self.is_mail_folder() || self.search.is_open())).then(|| AnyView::new(view! {
            IconButton(icon = IconName::RefreshCw, label = text("mail-receive"),
                loading = Signal::derive_local(move || self.folder.fetching.get()), on:click = move |_| self.receive())
        }))
        };
        AnyView::new(view! {
            row(class = "mail-toolbar",class:mail-toolbar-has-search=local || incoming) {
                {sidebar_toggle(collapsed, choice, rail_only)}
                for _back in move || (self.single_pane.get() && self.reader.showing_reader.get() && self.is_mail_folder()).then_some(()), key = |_: &()| () {
                    IconButton(icon = IconName::ArrowLeft, label = text("mail-back-list"),
                        on:click = move |_| self.show_inbox())
                }
                {move || (self.profiles.previous_search.with(Option::is_some) && !self.search.is_open() && self.reader.showing_reader.get() && !self.draft.visible.get()).then(|| AnyView::new(view! {
                    IconButton(icon=IconName::List,label=text("mail-results-back"),on:click=move |_| {
                        if let Some(state)=self.profiles.previous_search.get_untracked() { self.search.restore(self,state); }
                    })
                }))}
                {search}
                WindowDragArea(class = "mail-toolbar-space") {}
                {move || (!self.draft.visible.get() || self.archive.active(self)
                    || self.search.is_open() || self.conversations.is_open() || self.draft.in_folder()).then(|| view! {
                    Button(class="mail-toolbar-compose", icon=IconName::Pencil, size=ButtonSize::Sm,
                        tooltip=text("mail-compose"), a11y:label=text("mail-compose"),
                        on:click=move |_| self.compose_new()) {
                        {move || can_split.get().then(||text("mail-compose"))}
                    }
                }.into_view())}
                {receive}
                {move || (can_split.get() && (local || incoming)
                    && !self.archive.active(self) && !self.search.is_open() && !self.draft.visible.get() && !self.conversations.is_open()).then(|| view! {
                    IconButton(icon = IconName::PanelRight, label = text("mail-split-reader"),
                        toggled = Signal::derive_local(move || split.get()),
                        on:click = move |_| {
                            self.workspace.change(self, crate::features::workspace::Change::Split(Some(!split.get_untracked())));
                        })
                }.into_view())}
            }
        })
    }
}
