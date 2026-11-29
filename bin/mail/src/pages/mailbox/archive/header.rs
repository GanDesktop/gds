//! Local folder navigation and file operations within the suite page header.
use super::{commands::Task, *};
use gds::ui::{
    IconButtonProps, IconName,
    button::{ButtonProps, ButtonSize, ButtonVariant},
    dialog::{DialogSize, DialogTitleProps, ModalDialogProps},
    field::InputFieldProps,
    menu::{AnchoredMenuProps, MenuModel, render_entries},
    page::{PageHeaderProps, PageTitleProps},
};
use zgui::reactive::UnsyncCallback;
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::{Align, Binding, Placement, Side};

impl LocalFolders {
    fn file_menu(self, mail: Mailbox) -> AnyView {
        let open = RwSignal::new_local(false);
        let anchor = NodeRef::new();
        let entries = move || {
            let mut model = MenuModel::new();
            let unavailable = self.busy.get() || self.loading.get();
            for (task, icon) in [
                (Task::Eml, IconName::Upload),
                (Task::Mbox, IconName::Upload),
                (Task::Backup, IconName::Archive),
                (Task::Restore, IconName::ArchiveRestore),
            ] {
                if matches!(task, Task::Backup) {
                    model.separator();
                }
                let export = matches!(task, Task::Eml | Task::Mbox);
                model.item(
                    text(task.label()),
                    Some(icon),
                    None,
                    unavailable || export && self.selected.with(String::is_empty),
                    false,
                    UnsyncCallback::new(move |_| {
                        open.set(false);
                        self.choose(mail, task);
                    }),
                );
            }
            render_entries(model.entries)
        };
        AnyView::new(view! { box{
            IconButton(node_ref=anchor, icon=IconName::Ellipsis, label=text("mail-local-file-actions"),size=ButtonSize::IconSm,
                active=Signal::derive_local(move ||open.get()), a11y:has_popup=zgui::vocab::HasPopup::Menu, a11y:expanded=move ||open.get(),
                on:click=move |_|open.update(|v|*v = !*v)) {}
            AnchoredMenu(anchor=anchor, open=open, placement=Placement::new(Side::Bottom,Align::End)) {{entries}}
        }})
    }

    fn folder_picker(self, mail: Mailbox) -> AnyView {
        let selected = Binding::controlled(
            Signal::derive_local(move || self.selected.get()),
            move |id| {
                if id != self.selected.get_untracked() {
                    self.reload(mail, id, 0);
                }
            },
        );
        AnyView::new(view! {Select(value=selected){
            SelectTrigger(class="mail-local-picker",label=text("mail-local-choose-folder")){SelectValue()}
            SelectContent{
                {move ||self.folders.get().into_iter().map(|f| {
                    let label = f.name;
                    view! {SelectItem(value=f.id,text=label.clone()) {{label}}}.into_view()
                }).collect::<Vec<_>>()}
            }
        }})
    }

    pub(super) fn header(self, mail: Mailbox) -> AnyView {
        let naming = RwSignal::new_local(false);
        let invalid = Signal::derive_local(move || {
            self.busy.get()
                || self.name.with(|s| {
                    s.trim().is_empty()
                        || self
                            .folders
                            .with(|fs| fs.iter().any(|f| f.name == s.trim()))
                })
        });
        let create = move || {
            if !invalid.get_untracked() {
                self.create(mail);
                naming.set(false);
            }
        };
        AnyView::new(view! {column(class="mail-folder-header"){
            PageHeader(class="mail-folder-heading"){
                PageTitle {{text("mail-local-title")}}
                box(class="mail-list-spacer"){}
                Button(icon=IconName::FolderPlus,variant=ButtonVariant::Ghost,size=ButtonSize::Sm,disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get()),on:click=move |_|{
                    self.name.set(String::new());naming.set(true);
                }){{text("mail-local-create")}}
                {self.file_menu(mail)}
            }
            {move ||self.folders.with(|fs|!fs.is_empty()).then(||view!{
                row(class="mail-local-location"){
                    {self.folder_picker(mail)}
                    box(class="mail-list-spacer"){}
                    Button(icon=IconName::FolderInput,variant=ButtonVariant::Outline,size=ButtonSize::Sm,
                        disabled=Signal::derive_local(move ||self.busy.get() || self.loading.get() || self.selected.with(String::is_empty)),
                        on:click=move |_|self.choose(mail,Task::Import)){{text(Task::Import.label())}}
                }
            })}
            ModalDialog(open=naming,size=DialogSize::Sm){
                column(class="mail-local-create-form"){
                    DialogTitle {{text("mail-local-create")}}
                    box(on:key_down=move |ev: &mut EventCx<'_, events::KeyDown>|{
                        if ev.key == Key::Named(NamedKey::Enter) {ev.prevent_default(); create();}
                    }) {
                        InputField(value=self.name,label=text("mail-local-name"),placeholder=text("mail-local-name"))
                    }
                    row(class="mail-local-form-actions"){
                        Button(variant=ButtonVariant::Ghost,size=ButtonSize::Sm,on:click=move |_|naming.set(false)){{text("mail-file-cancel")}}
                        Button(size=ButtonSize::Sm,disabled=invalid,on:click=move |_|create()){{text("mail-local-create")}}
                    }
                }
            }
        }})
    }
}
