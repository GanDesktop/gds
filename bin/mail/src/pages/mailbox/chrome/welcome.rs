//! Accounts and local mail use the same page and action rows as GDS settings.
use super::Mailbox;
use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        page::{ContentPageProps, PageHeaderProps, PageTitleProps},
        settings::{
            SettingActionsProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps,
        },
    },
};
use zgui::prelude::*;

pub(super) fn page(mail: Mailbox) -> AnyView {
    let row = move |title, description, action, icon, variant, activate: fn(Mailbox)| {
        AnyView::new(view! {
            SettingRow {
                SettingLabel {
                    text {{text(title)}}
                    SettingDescription {{text(description)}}
                }
                SettingActions {
                    Button(icon=icon, size=ButtonSize::Sm, variant=variant,
                        on:click=move |_| activate(mail)) {{text(action)}}
                }
            }
        })
    };
    AnyView::new(view! {
        ContentPage {
            PageHeader { PageTitle {{text("mail-nav-home")}} }
            scroll(class="mail-start-content") {
                column(class="mail-start-rows") {
                    {row("mail-start-account","mail-start-account-hint","mail-welcome-account",
                        IconName::User,ButtonVariant::Default,|mail| mail.profiles.show(true))}
                    {row("mail-local-files","mail-start-file-hint","mail-open-eml",
                        IconName::FolderOpen,ButtonVariant::Outline,Mailbox::open_eml)}
                    {row("mail-migration-title","mail-start-import-hint","mail-start-import",
                        IconName::FolderInput,ButtonVariant::Outline,|mail| mail.migration.show(mail))}
                    {row("mail-guide-title","mail-guide-welcome-hint","mail-guide-open",
                        IconName::BookOpen,ButtonVariant::Ghost,|mail|mail.guide.show(None))}
                }
            }
        }
    })
}
