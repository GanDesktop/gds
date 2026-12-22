//! Account setup and local messages share the suite's empty-workspace layout.
use super::Mailbox;
use gds::{
    i18n::text_untracked as text,
    ui::{
        EmptyStateProps, IconName,
        about::Application,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        page::ContentPageProps,
    },
};
use zgui::prelude::*;

pub(super) fn page(mail: Mailbox) -> AnyView {
    let media = Application::cargo("gds-mail").artwork_svg().map(|svg| {
        AnyView::new(view! {
            vector(
                class = "mail-start-icon",
                prop:svg = zgui::vocab::PropValue::from(svg),
                a11y:hidden = true,
            )
        })
    });
    AnyView::new(view! {
        ContentPage {
            scroll(class="mail-start-content") {
                column(class="mail-start-center") {
                    EmptyState(
                        media = media,
                        title = text("mail-title"),
                        description = text("mail-start-account-hint"),
                    ) {
                        row(class="mail-start-actions") {
                            Button(icon=IconName::User, on:click=move |_| mail.workspace.show_accounts(mail, true)) {{text("mail-welcome-account")}}
                            Button(icon=IconName::FolderOpen, variant=ButtonVariant::Outline,
                                on:click=move |_| mail.open_eml()) {{text("mail-open-eml")}}
                        }
                        row(class="mail-start-actions") {
                            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                                on:click=move |_| mail.migration.show(mail)) {{text("mail-migration-title")}}
                            Button(size=ButtonSize::Sm, variant=ButtonVariant::Ghost,
                                on:click=move |_| mail.guide.show(mail, None)) {{text("mail-guide-open")}}
                        }
                    }
                }
            }
        }
    })
}
