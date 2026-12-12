use super::*;
use gds::ui::{
    IconProps, NavItemProps,
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    navigation::NavItemLabelProps,
    sidebar::{
        SideBarSectionContentProps, SideBarSectionHeaderProps, SideBarSectionProps,
        SideBarSectionTitleProps,
    },
};
use zgui::reactive::UnsyncCallback;

#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct Library {
    entries: RwSignal<Vec<Saved>, LocalStorage>,
    pub(super) active: RwSignal<Option<Saved>, LocalStorage>,
    dialog: RwSignal<bool, LocalStorage>,
    removing: RwSignal<bool>,
    name: RwSignal<String, LocalStorage>,
    busy: RwSignal<bool>,
    error: RwSignal<String>,
}

impl Library {
    pub(super) fn new() -> Self {
        Self {
            entries: RwSignal::new_local(vec![]),
            active: RwSignal::new_local(None),
            dialog: RwSignal::new_local(false),
            removing: RwSignal::new(false),
            name: RwSignal::new_local(String::new()),
            busy: RwSignal::new(false),
            error: RwSignal::new(String::new()),
        }
    }

    pub(in crate::pages::mailbox) fn reload(self, mail: Mailbox) {
        mail.tasks.run_blocking(
            "Read saved searches",
            || search::library()?.list(),
            move |result| match result {
                Ok(entries) => self.entries.set(entries),
                Err(error) => mail.status.set(error.to_string()),
            },
        );
    }

    fn show_saved(self, mail: Mailbox, item: Saved) {
        let query = item.query.clone();
        let range = match &query.origin {
            Origin::All { .. } => Range::All,
            Origin::Account {
                folder: Some(_), ..
            } => Range::Folder,
            Origin::Account { .. } => Range::Account,
        };
        mail.search.restore(
            mail,
            Bookmark {
                focused: None,
                origin: Some(query.origin),
                saved: Some(item),
                query: query.phrase,
                range,
                criteria: query.criteria,
                unified: false,
                server_limit: None,
                offset: 0,
            },
        );
    }

    pub(in crate::pages::mailbox) fn sidebar(self, mail: Mailbox) -> AnyView {
        AnyView::new(move || {
            let entries = self.entries.get();
            if entries.is_empty() {
                return AnyView::new(());
            }
            AnyView::new(view! {
                SideBarSection {
                    SideBarSectionHeader { SideBarSectionTitle {{text("mail-saved-searches")}} }
                    SideBarSectionContent {
                        {entries.into_iter().map(|item| {
                            let id=item.id; let label=item.name.clone();
                            AnyView::new(view!{
                                NavItem(selected=Signal::derive_local(move||mail.search.is_open() && self.active.with(|s|s.as_ref().is_some_and(|v|v.id==id))),
                                    tooltip=label.clone(),icon=AnyView::new(view!{Icon(name=IconName::Bookmark,size=18.)}),
                                    label=AnyView::new(view!{NavItemLabel {{label}}}),on_click=UnsyncCallback::new(move |_| self.show_saved(mail,item.clone()))) {}
                            })
                        }).collect::<Vec<_>>()}
                    }
                }
            })
        })
    }

    fn prompt(self, search: Search, remove: bool) {
        self.removing.set(remove);
        self.error.set(String::new());
        self.name.set(
            self.active
                .with_untracked(|s| s.as_ref().map(|v| v.name.clone()))
                .unwrap_or_else(|| search.query.get_untracked()),
        );
        self.dialog.set(true);
    }

    fn apply(self, mail: Mailbox) {
        if self.busy.get_untracked() {
            return;
        }
        let query = match mail.search.definition(mail) {
            Ok(query) => query,
            Err(e) => {
                self.error.set(e.to_string());
                return;
            }
        };
        let prior = self.active.get_untracked();
        let remove = self.removing.get_untracked();
        let name = self.name.get_untracked();
        self.busy.set(true);
        mail.tasks.run_blocking(
            "Store saved search",
            move || {
                let store = search::library()?;
                let result = if remove {
                    if let Some(prior) = prior {
                        store.remove(&prior)?;
                    }
                    None
                } else {
                    Some(store.save(prior.as_ref(), &name, query)?)
                };
                Ok((result, store.list()?))
            },
            move |result| {
                self.busy.set(false);
                match result {
                    Ok((selected, entries)) => {
                        self.entries.set(entries);
                        mail.search
                            .origin
                            .set(selected.as_ref().map(|v| v.query.origin.clone()));
                        self.active.set(selected);
                        self.dialog.set(false);
                    }
                    Err(error) => {
                        self.error.set(error.to_string());
                        self.reload(mail);
                    }
                }
            },
        );
    }

    pub(super) fn actions(self, search: Search) -> AnyView {
        AnyView::new(view! {
            row(class="mail-search-filter-line") {
                IconButton(icon=IconName::Bookmark,label=text("mail-save-search"),
                    disabled=Signal::derive_local(move||search.query.with(|s|s.trim().is_empty()) && search.criteria.get()==Criteria::default()),
                    on:click=move |_|self.prompt(search,false)) {}
                {move || self.active.with(Option::is_some).then(||AnyView::new(view!{
                    IconButton(icon=IconName::Trash,label=text("mail-remove-search"),on:click=move |_|self.prompt(search,true))
                }))}
            }
        })
    }

    pub(in crate::pages::mailbox) fn dialog(self, mail: Mailbox) -> AnyView {
        AnyView::new(view! {
            ModalDialog(open=self.dialog,size=DialogSize::Sm) {
                column(class="mail-folder-dialog") {
                    DialogTitle {{move || text(if self.removing.get() {"mail-remove-search"} else {"mail-save-search"})}}
                    {move || if self.removing.get() {
                        AnyView::new(view!{text {{self.name.get_untracked()}}})
                    } else {
                        AnyView::new(view!{InputField(label=text("mail-saved-name"),placeholder=text("mail-saved-name"),value=self.name)})
                    }}
                    {move || (!self.error.with(String::is_empty)).then(|| view! {
                        text(class="mail-search-status") {{move || self.error.get()}}
                    })}
                    row(class="mail-search-filter-line") {
                        Button(size=ButtonSize::Sm,variant=ButtonVariant::Ghost,on:click=move |_|self.dialog.set(false)) {{text("mail-close")}}
                        {move || if self.removing.get() {
                            AnyView::new(view! {
                                Button(size=ButtonSize::Sm,variant=ButtonVariant::Destructive,disabled=Signal::derive_local(move||self.busy.get()),
                                    on:click=move |_|self.apply(mail)) {{text("mail-remove-search")}}
                            })
                        } else {
                            AnyView::new(view! {
                                Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||self.busy.get()),
                                    on:click=move |_|self.apply(mail)) {{text("mail-save-search")}}
                            })
                        }}
                    }
                }
            }
        })
    }
}
