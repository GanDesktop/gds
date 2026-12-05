//! Only an explicit open arms the timer. Background synchronization and BODY.PEEK
//! can populate the cache freely. The pending open must still name the visible original.
use super::Mailbox;
use crate::features::{transport::actions, workspace::Timing};
use std::time::Duration;
use zgui::{
    prelude::*,
    reactive::{Memo, RenderEffect, on_cleanup_local},
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    folder: String,
    epoch: u32,
    uid: u32,
    open: u64,
}
#[derive(Clone, PartialEq, Eq)]
enum Read {
    Idle,
    Left,
    Waiting,
    Armed(Target, u16),
}
#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct Seen {
    target: RwSignal<Option<Target>, LocalStorage>,
    flags_request: RwSignal<u64>,
}
impl Seen {
    pub(in crate::pages::mailbox) fn new() -> Self {
        Self {
            target: RwSignal::new_local(None),
            flags_request: RwSignal::new(0),
        }
    }
    pub(in crate::pages::mailbox) fn opened(self, mail: Mailbox, index: usize) {
        let t = mail.reader.messages.with_untracked(|m| {
            let x = m.get(index)?;
            let (epoch, uid) = x.remote_id?;
            Some(Target {
                folder: mail.folder.active.get_untracked(),
                epoch,
                uid,
                open: mail.folder.selection_intent.get_untracked(),
            })
        });
        self.target.set(t);
    }
    fn state(self, mail: Mailbox) -> Read {
        let Some(t) = self.target.get() else {
            return Read::Idle;
        };
        if mail.folder.active.get() != t.folder
            || mail.folder.selection_intent.get() != t.open
            || mail.archive.open.get()
            || mail.search.is_open()
            || mail.conversations.is_open()
            || mail.draft.visible.get()
            || mail.subpage().is_some()
            || (mail.single_pane.get() && !mail.reader.showing_reader.get())
            || !mail.has_matches()
        {
            return Read::Left;
        }
        let p = mail.workspace.layout.get();
        if p.timing == Timing::Manual {
            return Read::Left;
        }
        let state = mail.reader.messages.with(|v| {
            v.get(mail.reader.selected.get()).map(|m| {
                (
                    m.remote_id,
                    m.body_cached,
                    m.flags.iter().any(|f| f.eq_ignore_ascii_case("\\Seen")),
                )
            })
        });
        match state {
            Some((Some(id), ready, seen)) if id == (t.epoch, t.uid) && !seen => {
                if ready {
                    Read::Armed(
                        t,
                        if p.timing == Timing::Delayed {
                            p.seconds
                        } else {
                            0
                        },
                    )
                } else {
                    Read::Waiting
                }
            }
            _ => Read::Left,
        }
    }
    pub(in crate::pages::mailbox) fn observe(self, mail: Mailbox) {
        let state = Memo::new(move |_| self.state(mail));
        let effect = RenderEffect::new(move |_| match state.get() {
            Read::Left => {
                self.target.set(None);
                None
            }
            Read::Armed(t, wait) => Some(zgui::view::time::set_timeout(
                Duration::from_secs(u64::from(wait)),
                move || {
                    if self.state(mail) == Read::Armed(t.clone(), wait) {
                        self.target.set(None);
                        if !gds::ui::keytips::has_active_modal_scope() {
                            self.mark(mail, t);
                        }
                    }
                },
            )),
            _ => None,
        });
        on_cleanup_local(move || drop(effect));
    }
    fn mark(self, mail: Mailbox, t: Target) {
        let account = mail.account.get_value();
        let online = !mail.offline.get_untracked();
        let folder = t.folder.clone();
        mail.tasks.run_blocking(
            "Mark the opened letter as read",
            move || actions::mark_opened(&account, &folder, t.epoch, t.uid, online),
            move |result| {
                if mail.folder.request.try_get_untracked().is_none() {
                    return;
                }
                match result {
                    Ok(()) => {
                        mail.folder.sync_revision.update(|n| *n = n.wrapping_add(1));
                        if mail.folder.active.get_untracked() == t.folder {
                            mail.refresh_read_flags();
                        }
                    }
                    Err(e) => mail.status.set(e.to_string()),
                }
            },
        );
    }
}
impl Mailbox {
    /// Preserve an opened RAM-only original when reloading flags under a zero disk budget.
    fn refresh_read_flags(self) {
        self.seen.flags_request.update(|n| *n = n.wrapping_add(1));
        let flags_request = self.seen.flags_request.get_untracked();
        let request = self.folder.request.get_untracked();
        let folder = self.folder.active.get_untracked();
        let order = self.listing.order.get_untracked();
        let position = self.current_position();
        let account = self.account.get_value();
        self.tasks.run_blocking(
            "Refresh read flags",
            move || crate::features::transport::ordered_page(&account, &folder, order, position),
            move |result| {
                if self.seen.flags_request.try_get_untracked() != Some(flags_request)
                    || self.folder.request.try_get_untracked() != Some(request)
                    || self.listing.order.get_untracked() != order
                    || self.current_position().anchor != position.anchor
                {
                    return;
                }
                if let Ok(Some((mut page, range))) = result {
                    self.reader.messages.with_untracked(|v| {
                        if let Some(m) = v.get(self.reader.selected.get_untracked())
                            && m.body_cached
                            && let Some((epoch, uid)) = m.remote_id
                        {
                            let _ = page.display_original(epoch, uid, &m.raw);
                        }
                    });
                    let status = self.status.get_untracked();
                    let summary = self.folder.sync_summary.get_untracked();
                    self.apply_page(page, range, true);
                    self.folder.sync_summary.set(summary);
                    self.status.set(status);
                }
            },
        );
    }
}
