//! Single `48px` top bar reserved for window-level controls: sidebar toggle, back navigation,
//! account sync on the left; split-layout toggle and Compose CTA on the right next to WindowControls.
//! Inbox search/batch triage live inside the Inbox list pane; message actions live in the Reader pane.
use super::Mailbox;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, TagProps, TagSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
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
            IconButton(
                icon = IconName::PanelLeft,
                label = text("mail-sidebar-toggle"),
                on:click = move |_| choice.set(Some(!collapsed.get_untracked())),
            )
        }
    })
}

impl Mailbox {
    pub(super) fn toolbar(
        self,
        local: bool,
        welcome: bool,
        collapsed: Signal<bool, LocalStorage>,
        choice: RwSignal<Option<bool>>,
        rail_only: Signal<bool, LocalStorage>,
    ) -> AnyView {
        let split = self.workspace.split;
        let can_split = self.workspace.can_split;
        let incoming = self.account.with_value(|a| a.has_incoming());
        let receive = move || {
            (incoming && !local && (self.is_mail_folder() || self.search.is_open())).then(|| {
                AnyView::new(view! {
                    IconButton(
                        icon = IconName::RefreshCw,
                        label = text("mail-receive"),
                        loading = Signal::derive_local(move || self.folder.fetching.get()),
                        on:click = move |_| self.receive(),
                    )
                })
            })
        };

        AnyView::new(view! {
            row(class = "mail-toolbar") {
                {sidebar_toggle(collapsed, choice, rail_only)}
                {move || if self.draft.is_editor_reactive()
                    && !self.archive.active(self)
                    && !self.search.is_open()
                    && !self.conversations.is_open()
                {
                    AnyView::new(view! {
                        row(class = "mail-toolbar-compose-mode") {
                            Button(
                                size = ButtonSize::Sm,
                                variant = ButtonVariant::Ghost,
                                icon = IconName::ArrowLeft,
                                on:click = move |_| self.show_inbox(),
                            ) {{text("mail-compose-back-inbox")}}
                            text(class = "mail-toolbar-compose-title") {{move || self.draft.compose_heading()}}
                            {move || self.draft.save_badge().map(|badge| view! {
                                Tag(pill = true, size = TagSize::Sm, outline = true) {{badge}}
                            }.into_view())}
                            WindowDragArea(class = "mail-toolbar-space") {}
                            {move || self.draft.has_reference().then(|| view! {
                                Button(
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    icon = IconName::PanelRight,
                                    toggled = Signal::derive_local(move || self.draft.show_reference.get()),
                                    on:click = move |_| self.draft.show_reference.update(|v| *v = !*v),
                                ) {{text("mail-compose-reference")}}
                            }.into_view())}
                            IconButton(
                                icon = IconName::ArrowUpRight,
                                label = text("mail-compose-popout"),
                                on:click = move |_| self.draft.pop_out(self),
                            )
                        }
                    })
                } else {
                    AnyView::new(view! {
                        row(class = "mail-toolbar-normal") {
                            for _back in move || (self.single_pane.get() && self.reader.showing_reader.get() && self.is_mail_folder()).then_some(()), key = |_: &()| () {
                                IconButton(
                                    icon = IconName::ArrowLeft,
                                    label = text("mail-back-list"),
                                    on:click = move |_| self.show_inbox(),
                                )
                            }
                            {move || (self.profiles.previous_search.with(Option::is_some) && !self.search.is_open() && self.reader.showing_reader.get() && !self.draft.visible.get()).then(|| AnyView::new(view! {
                                IconButton(
                                    icon = IconName::List,
                                    label = text("mail-results-back"),
                                    on:click = move |_| {
                                        if let Some(state) = self.profiles.previous_search.get_untracked() {
                                            self.search.restore(self, state);
                                        }
                                    },
                                )
                            }))}
                            {receive}
                            WindowDragArea(class = "mail-toolbar-space") {}
                            {move || (can_split.get() && (local || incoming)
                                && !self.archive.active(self) && !self.search.is_open() && !self.draft.visible.get() && !self.conversations.is_open()).then(|| view! {
                                Button(
                                    class = "mail-toolbar-split",
                                    icon = IconName::PanelRight,
                                    size = ButtonSize::Sm,
                                    variant = ButtonVariant::Ghost,
                                    tooltip = text("mail-split-reader"),
                                    a11y:label = text("mail-split-reader"),
                                    toggled = Signal::derive_local(move || split.get()),
                                    on:click = move |_| {
                                        self.workspace.change(
                                            self,
                                            crate::features::workspace::Change::Split(Some(!split.get_untracked())),
                                        );
                                    },
                                ) {{text("mail-split-reader")}}
                            }.into_view())}
                            {move || (!welcome && (!self.draft.visible.get() || self.archive.active(self)
                                || self.search.is_open() || self.conversations.is_open() || self.draft.in_folder())).then(|| view! {
                                Button(
                                    class = "mail-toolbar-compose",
                                    class:mail-toolbar-compose-icon = move || !can_split.get(),
                                    icon = IconName::Pencil,
                                    size = ButtonSize::Sm,
                                    tooltip = text("mail-compose"),
                                    a11y:label = text("mail-compose"),
                                    on:click = move |_| self.compose_new(),
                                ) {
                                    {move || can_split.get().then(|| text("mail-compose"))}
                                }
                            }.into_view())}
                        }
                    })
                }}
            }
        })
    }
}
