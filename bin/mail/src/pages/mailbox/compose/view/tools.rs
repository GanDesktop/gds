use super::super::{recipients::Completion, snippets::Picker, spelling::Checker};
use super::*;
use gds::ui::menu::{AnchoredMenuProps, MenuModel, render_entries};
use gds::ui::window::WidthTier;
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::{Align, Placement, Side};

impl Draft {
    pub(super) fn editor_options(self, mail: Mailbox, completion: Completion) -> AnyView {
        let anchor = NodeRef::new();
        let open = RwSignal::new_local(false);
        let entries = move || {
            let mut menu = MenuModel::new();
            menu.item(
                text("mail-contacts"),
                Some(IconName::Users),
                None,
                false,
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    completion.close();
                    mail.contacts.show(mail);
                }),
            );
            if self
                .account
                .with_value(|account| account.sender_address().is_some())
            {
                menu.item(
                    text("mail-identities"),
                    Some(IconName::User),
                    None,
                    false,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        completion.close();
                        self.manage_identities();
                    }),
                );
            }
            menu.item(
                text("mail-cloud-title"),
                None,
                None,
                self.sending.get(),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    completion.close();
                    self.cloud.show(mail);
                }),
            );
            menu.separator();
            menu.item(
                text("mail-compose-discard"),
                Some(IconName::Trash),
                None,
                self.sending.get() || self.importing.get().is_some(),
                true,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    completion.close();
                    self.confirm.set(Some(Confirm::Discard));
                }),
            );
            render_entries(menu.entries)
        };
        AnyView::new(view! {
            box {
                IconButton(node_ref=anchor,icon=IconName::Ellipsis, label=text("mail-compose-options"), size=ButtonSize::IconSm,
                    active=Signal::derive_local(move ||open.get()), a11y:has_popup=zgui::vocab::HasPopup::Menu, a11y:expanded=move ||open.get(),
                    on:click=move |_|open.update(|value| *value = !*value))
                AnchoredMenu(anchor=anchor, open=open, placement=Placement::new(Side::Bottom, Align::End)) {{entries()}}
            }
        })
    }
}

pub(super) fn writing_tools(snippets: Picker, spelling: Checker) -> AnyView {
    let size = try_use_window().map(|window| window.size());
    let compact = Signal::derive_local(move || {
        size.is_some_and(|s| WidthTier::from_width(s.get().width.0) == WidthTier::Micro)
    });
    AnyView::new(move || {
        if !compact.get() {
            return AnyView::new(view! {row(class="mail-editor-tool-list") {
                {snippets.launcher()} {spelling.launcher()}
            }});
        }
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut menu = MenuModel::new();
            menu.item(
                text("mail-templates"),
                Some(IconName::FileText),
                None,
                snippets.unavailable(),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    snippets.show();
                }),
            );
            menu.item(
                text("mail-spell"),
                Some(IconName::BookOpen),
                None,
                spelling.unavailable(),
                false,
                UnsyncCallback::new(move |_| {
                    open.set(false);
                    spelling.show();
                }),
            );
            render_entries(menu.entries)
        };
        AnyView::new(view! {box {
            Button(node_ref=anchor, size=ButtonSize::Sm, variant=ButtonVariant::Ghost, icon=IconName::ChevronDown,
                active=Signal::derive_local(move ||open.get()), a11y:has_popup=zgui::vocab::HasPopup::Menu, a11y:expanded=move ||open.get(),
                on:click=move |_|open.update(|v|*v = !*v)) {{text("mail-compose-tools")}}
            AnchoredMenu(anchor=anchor, open=open, placement=Placement::new(Side::Top,Align::Start)) {{entries()}}
        }})
    })
}
