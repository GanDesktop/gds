//! Open drafts using the same title, table area and leading file icons as Files.
use super::*;
use crate::widgets::collection::{self, MailListProps};
use gds::ui::{IconProps, page::PageTableAreaProps};

impl Draft {
    pub(super) fn folder_view(self) -> AnyView {
        AnyView::new(view! {
            ContentPage(class="mail-compose-page"){
                PageHeader {
                    PageTitle {{text("mail-drafts")}}
                    PageActions {
                        text(class="mail-compose-hint") {{move ||gds::t!("mail-visible-count",count=self.local.entries.with(Vec::len) as i64)}}
                        {self.server_button()}
                    }
                }
                {self.server_notices()}
                {self.compare_dialog()}
                PageTableArea {
                    {move || {
                        if self.local.store.get().is_none() && let Some(error) = self.local.error.get() {
                            return AnyView::new(view! { PageNotice(a11y:role=Role::Alert) {{error}} });
                        }
                        let items=self.local.entries.get();
                        if items.is_empty() {
                            return collection::empty(IconName::FilePen, text("mail-compose-no-drafts"), None);
                        }
                        AnyView::new(view!{column(class="mail-draft-list"){
                            row(class="mail-draft-columns") {
                                text(class="mail-draft-main") {{text("mail-subject")}}
                                text(class="mail-draft-recipient") {{text("mail-to")}}
                            }
                            MailList { {items.into_iter().map(|entry| self.draft_row(entry)).collect::<Vec<_>>()} }
                        }})
                    }}
                }
            }
        })
    }

    fn draft_row(self, entry: Entry) -> AnyView {
        let id = entry.id;
        let fields = entry.fields;
        let title = if fields.subject.trim().is_empty() {
            text("mail-no-subject")
        } else {
            fields.subject
        };
        let snippet = fields
            .body
            .chars()
            .take(180)
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let to = [&fields.to, &fields.cc, &fields.bcc]
            .into_iter()
            .find(|v| !v.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| text("mail-draft-no-address"));
        let attachments = fields.attachments.len();
        AnyView::new(view! {
            Button(variant=ButtonVariant::Ghost,class="mail-draft-item",a11y:label=title.clone(),
                a11y:description=format!("{to} · {snippet}"),on:click=move |_| {
                if let Some(fields)=self.local.entries.with_untracked(|items|
                    items.iter().find(|e|e.id==id).map(|e|e.fields.clone())) {self.activate(id,fields);}
            }){
                Icon(name=IconName::FilePen,size=16.,class="mail-draft-icon")
                column(class="mail-draft-main"){
                    row(class="mail-list-subject-line") {
                        text(class="mail-draft-title") {{title}}
                        {(attachments>0).then(||view!{Icon(name=IconName::Paperclip,size=12.,
                            label=gds::t!("mail-attachments",count=attachments as i64))}.into_view())}
                    }
                    {(!snippet.is_empty()).then(||view!{text(class="mail-draft-preview") {{snippet}}})}
                }
                text(class="mail-draft-recipient") {{to}}
                Icon(name=IconName::ChevronRight,size=14.,class="mail-draft-chevron")
            }
        })
    }
}
