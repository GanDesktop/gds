//! A split or narrow pane has no table columns. Keep the same folder-wide sort in its toolbar.
use super::*;
use gds::ui::menu::{AnchoredMenuProps, MenuModel, render_entries};
use zgui::reactive::UnsyncCallback;
use zgui_ui_primitives::{Align, Placement, Side};

impl Mailbox {
    pub(super) fn sort_menu(
        self,
        local: bool,
        account_search: bool,
        compact: Signal<bool, LocalStorage>,
        filtering: RwSignal<bool>,
        toggle_filter: impl Fn() + Copy + 'static,
    ) -> AnyView {
        let anchor = NodeRef::new();
        let open = RwSignal::new_local(false);
        let choices = move || {
            let order = self.listing.order.get();
            let mut menu = MenuModel::new();
            for (column, label) in [
                (Column::Date, "mail-column-date"),
                (Column::Sender, "mail-from"),
                (Column::Subject, "mail-subject"),
            ] {
                menu.checkbox(
                    text(label),
                    order.column == column,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        if self.listing.order.get_untracked().column != column {
                            self.change_order(column, local);
                        }
                    }),
                );
            }
            menu.separator();
            for (descending, label) in [
                (false, "mail-list-ascending"),
                (true, "mail-list-descending"),
            ] {
                menu.checkbox(
                    text(label),
                    order.descending == descending,
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        let current = self.listing.order.get_untracked();
                        if current.descending != descending {
                            self.change_order(current.column, local);
                        }
                    }),
                );
            }
            if account_search && compact.get() {
                menu.separator();
                menu.checkbox(
                    text("mail-filter"),
                    filtering.get(),
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        toggle_filter();
                    }),
                );
            }
            render_entries(menu.entries)
        };
        AnyView::new(view! {
            box(class="mail-inbox-sort") {
                IconButton(node_ref=anchor, icon=IconName::ArrowDownWideNarrow,
                    label=Signal::derive_local(move||text(if compact.get() && account_search {
                        "mail-inbox-sort-filter"
                    }else{"mail-inbox-sort"})),
                    size=ButtonSize::IconSm, active=Signal::derive_local(move||open.get()),
                    a11y:has_popup=zgui::vocab::HasPopup::Menu, a11y:expanded=move||open.get(),
                    on:click=move |_|open.update(|v|*v = !*v))
                AnchoredMenu(anchor=anchor, open=open, placement=Placement::new(Side::Bottom,Align::End)) {{choices()}}
            }
        })
    }
}
