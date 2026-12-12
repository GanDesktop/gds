//! Search results keep sender and source visible when the same subject occurs in several mailboxes.
use super::*;
use crate::widgets::collection::{self, MailListProps};
use gds::ui::{IconProps, list::ListRowProps, time::Timestamp};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct ResultKey {
    account: String,
    folder: String,
    epoch: u32,
    uid: u32,
}
impl From<&Hit> for ResultKey {
    fn from(hit: &Hit) -> Self {
        Self {
            account: hit.account.clone(),
            folder: hit.folder.clone(),
            epoch: hit.uid_validity,
            uid: hit.uid,
        }
    }
}

impl Search {
    pub(in crate::pages::mailbox) fn focus_first(self) {
        self.focus_result.set(
            self.found
                .with_untracked(|hits| hits.first().map(ResultKey::from)),
        );
    }

    pub(super) fn results(self, mail: Mailbox) -> AnyView {
        let window = try_use_window().map(|window| window.size());
        AnyView::new(view! {
            MailList(class:mail-results-narrow = move || {
                window.is_some_and(|size| {
                    gds::ui::window::WidthTier::from_width(size.get().width.0)
                        != gds::ui::window::WidthTier::Wide
                })
            }) {
                {move || self.found.with(|hits| hits.is_empty()).then(|| self.notice.get())
                    .filter(|notice| !notice.is_empty())
                    .map(|notice| collection::empty(IconName::Search, notice, None))}
                {move || self.found.with(|hits| hits.iter().map(|hit| self.result(mail, hit)).collect::<Vec<_>>())}
            }
        })
    }

    fn result(self, mail: Mailbox, hit: &Hit) -> AnyView {
        let folder = hit.folder.clone();
        let account = hit.account.clone();
        let epoch = hit.uid_validity;
        let uid = hit.uid;
        let heading = if hit.subject.is_empty() {
            text("mail-no-subject")
        } else {
            hit.subject.clone()
        };
        let sender = mailparse::addrparse(&hit.sender)
            .ok()
            .and_then(|addresses| match &addresses[..] {
                [mailparse::MailAddr::Single(address)] => {
                    address.display_name.clone().filter(|s| !s.is_empty())
                }
                _ => None,
            })
            .unwrap_or_else(|| hit.sender.clone());
        let name = self
            .names
            .with(|labels| labels.get(&account).cloned())
            .unwrap_or_default();
        let source = [name.as_str(), &folder]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        let mut snippet = if hit.body_cached {
            hit.excerpt.clone()
        } else {
            text("mail-search-header-only")
        };
        if hit.server_match {
            snippet = format!("{} · {snippet}", text("mail-search-server-hit"));
        }
        let tags = super::super::organize::chips(&hit.labels, false);
        let unread = hit.unread;
        let files = hit.has_attachment == Some(true);
        let date = hit
            .sent_at
            .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
            .map(|t| Timestamp::new(Some(t.into())).into_view());
        let accessible = [heading.as_str(), hit.sender.as_str(), &source].join(" · ");
        let key = ResultKey::from(hit);
        let target = key.clone();
        let row = NodeRef::new();
        let size = row.observe_border_size();
        let effect = RenderEffect::new(move |_| {
            if self
                .focus_result
                .with(|wanted| wanted.as_ref() == Some(&target))
                && size.get().is_some_and(|size| size.height.0 > 0.)
            {
                row.focus();
                row.scroll_to(ScrollTarget::IntoView, ScrollBehavior::Instant);
                self.focus_result.set(None);
            }
        });
        on_cleanup_local(move || drop(effect));
        let open = move || {
            let mut bookmark = self.bookmark();
            bookmark.focused = Some(key.clone());
            mail.profiles.previous_search.set(Some(bookmark));
            self.close();
            mail.locate_message(account.clone(), folder.clone(), epoch, uid);
        };
        let click = open.clone();
        AnyView::new(view! {
            ListRow(node_ref = row, class = "mail-result", class:mail-result-unread = unread, attr:tabindex = "0",
                a11y:role = zgui::vocab::Role::Button, a11y:label = accessible,
                on:click = move |_| click(),
                on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if !mail.keys.composing.get_untracked() && ev.modifiers.held().is_empty() && (ev.key == Key::Named(NamedKey::Enter) || ev.key.as_str() == Some(" ")) {
                        ev.prevent_default(); ev.stop_propagation(); open();
                    }
                }) {
                box(class = "mail-result-state") {
                    {unread.then(|| view!{box(class = "mail-result-dot", a11y:label = text("mail-search-unread")) {}})}
                }
                column(class = "mail-result-origin") {
                    text(class = "mail-result-sender") {{sender}}
                    text(class = "mail-result-source") {{source}}
                }
                column(class = "mail-result-letter") {
                    row(class = "mail-result-headline") {
                        text(class = "mail-result-subject") {{heading}}
                        {files.then(|| view!{Icon(name = IconName::Paperclip, size = 12., label = text("mail-search-with-files"))}.into_view())}
                    }
                    {(!snippet.is_empty()).then(|| view!{text(class = "mail-result-preview") {{snippet}}})}
                    {tags}
                }
                {date.map(|date| view!{box(class = "mail-result-date") {{date}}})}
            }
        })
    }
}
