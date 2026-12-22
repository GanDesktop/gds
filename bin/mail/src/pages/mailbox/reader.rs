use super::Mode;
use crate::entities::message::Message;
pub(super) use crate::shared::clipboard::copy;
pub(super) use crate::widgets::message_body::{plain, simplified};
use gds::{
    i18n::text_untracked as text,
    ui::{
        BannerTone, CopyButtonProps, InlineBannerProps,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use std::rc::Rc;
use url::Url;
use zgui::{prelude::*, reactive::UnsyncCallback};
pub(super) type LinkTarget = RwSignal<Option<String>>;

pub(super) fn link_bar(
    reading: Reading,
    url: String,
    status: RwSignal<String>,
    follow: impl Fn(Url) + 'static,
) -> impl IntoView {
    use crate::features::links::Notice;
    let opening = url::Url::parse(&url).ok();
    let notice = opening.as_ref().and_then(|url| {
        let host = url.host_str()?.to_owned();
        reading.link_notice(url).map(|reason| match reason {
            Notice::DifferentHost(shown) => {
                gds::t_untracked!("mail-link-different-host", shown = shown, host = host)
            }
            Notice::UserInfo => gds::t_untracked!("mail-link-user-info", host = host),
            Notice::InternationalDomain => gds::t_untracked!("mail-link-idn", host = host),
        })
    });
    let copying = url.clone();
    let open = move |_: &mut EventCx<'_, events::Click>| {
        reading.target.set(None);
        if let Some(url) = opening.clone() {
            follow(url);
        }
    };
    let tone = if notice.is_some() {
        BannerTone::Warning
    } else {
        BannerTone::Info
    };
    let actions = AnyView::new(view! {
        Button(size = ButtonSize::Sm, on:click = open) {{text("mail-open")}}
        CopyButton(
            value = copying,
            label = text("mail-copy-link"),
            variant = ButtonVariant::Ghost,
            size = ButtonSize::Sm,
            on_copied = UnsyncCallback::new(move |_| status.set(text("mail-copied"))),
            on_error = UnsyncCallback::new(move |()| status.set(text("mail-clipboard-error"))),
        )
        Button(size = ButtonSize::Sm, variant = ButtonVariant::Ghost,
            on:click = move |_| reading.target.set(None)) {{text("mail-close")}}
    });
    view! {
        box(class = "mail-link-review") {
            InlineBanner(
                tone = tone,
                compact = true,
                summary = notice.map(Signal::stored_local),
                actions = actions,
            ) {
                text(class = "mail-url") {{url}}
            }
        }
    }
}

#[derive(Clone, Copy, Hash, Eq, PartialEq)]
pub(super) struct PageKey {
    revision: u64,
    selected_key: Selection,
    policy_generation: u64,
}

// The active view survives a refresh that shifts its row in the inbox.
#[derive(Clone, Copy, Hash, Eq, PartialEq)]
enum Selection {
    Local(usize),
    Imap(u32, u32),
}

#[derive(Clone, Copy)]
pub(super) struct Reading {
    pub(super) messages: RwSignal<Rc<Vec<Message>>, LocalStorage>,
    pub(super) revision: RwSignal<u64>,
    pub(super) selected: RwSignal<usize>,
    pub(super) mode: RwSignal<Mode>,
    pub(super) zoom: RwSignal<u16>,
    pub(super) find_shortcut: RwSignal<u64>,
    pub(super) showing_reader: RwSignal<bool>,
    pub(super) links: RwSignal<bool>,
    pub(super) target: LinkTarget,
    pub(super) archived: bool,
    pub(super) render_notice: RwSignal<Option<String>>,
    pub(super) dark_paper_sheet: RwSignal<bool>,
}

impl Reading {
    pub(super) fn new(
        messages: Rc<Vec<Message>>,
        layout: &crate::entities::workspace::Layout,
    ) -> Self {
        Self {
            messages: RwSignal::new_local(messages),
            revision: RwSignal::new(0),
            selected: RwSignal::new(0),
            mode: RwSignal::new(layout.mode),
            zoom: RwSignal::new(layout.zoom),
            find_shortcut: RwSignal::new(0),
            showing_reader: RwSignal::new(false),
            links: RwSignal::new(false),
            target: RwSignal::new(None),
            archived: false,
            render_notice: RwSignal::new(None),
            dark_paper_sheet: RwSignal::new(layout.dark_paper_sheet),
        }
    }
    pub(super) fn archive(
        self,
        messages: Rc<Vec<Message>>,
        layout: &crate::entities::workspace::Layout,
    ) -> Self {
        let reading = Self {
            find_shortcut: self.find_shortcut,
            archived: true,
            ..Self::new(messages, layout)
        };
        reading.showing_reader.set(true);
        reading
    }

    pub(super) fn in_workspace(self, archive_open: bool) -> bool {
        self.archived == archive_open
    }

    pub(super) fn select(self, index: usize) {
        self.render_notice.set(None);
        self.links.set(false);
        self.target.set(None);
        self.selected.set(index);
    }
    /// Returns true when the displayed original changed and its transfers should be cancelled.
    pub(super) fn replace_messages(self, messages: Vec<Message>) -> bool {
        let old = self.messages.get_untracked();
        let previous = self.selected.get_untracked();
        let current = old.get(previous);
        let keep = current
            .and_then(|m| m.remote_id)
            .and_then(|id| messages.iter().position(|m| m.remote_id == Some(id)));
        let same_body = keep
            .zip(current)
            .is_some_and(|(i, m)| messages[i].raw == m.raw);
        // zgui flushes these signal writes together on its next frame.
        let selected = keep.unwrap_or_else(|| previous.min(messages.len().saturating_sub(1)));
        if same_body {
            self.selected.set(selected);
        } else {
            self.select(selected);
            self.revision.update(|generation| *generation += 1);
        }
        self.messages.set(Rc::new(messages));
        !same_body
    }

    pub(super) fn link_notice(self, url: &Url) -> Option<crate::features::links::Notice> {
        self.messages.with_untracked(|messages| {
            let document = messages
                .get(self.selected.get_untracked())
                .and_then(|m| m.html.as_ref());
            crate::features::links::inspect(url, document)
        })
    }

    pub(super) fn render_failed(self, reason: String) {
        eprintln!("Failed to render original message: {reason}");
        if self.mode.get_untracked() == Mode::Original {
            self.mode.set(Mode::Simple);
            self.render_notice.set(Some(text("mail-render-fallback")));
        }
        // The next click on Original mounts a new session. Hidden and superseded pages
        // must never switch the active message or lose an open draft.
        self.revision.update(|n| *n += 1);
    }

    pub(super) fn key(self, policy_generation: u64) -> PageKey {
        let i = self.selected.get();
        let selected_key = self
            .messages
            .with(|messages| messages.get(i).and_then(|m| m.remote_id))
            .map(|(epoch, uid)| Selection::Imap(epoch, uid))
            .unwrap_or(Selection::Local(i));
        PageKey {
            revision: self.revision.get(),
            selected_key,
            policy_generation,
        }
    }
}
