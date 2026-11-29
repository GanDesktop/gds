//! Search the active reading mode. Servo replies are scoped to a single request and page.
use gds::{
    i18n::text_untracked as text,
    ui::{IconButtonProps, IconName, button::ButtonSize, field::InputFieldProps},
};
use zgui::{
    prelude::*,
    reactive::{RenderEffect, on_cleanup_local},
};
use zgui_ui_primitives::Binding;

use super::super::{Mailbox, Mode};

#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct Find {
    pub(in crate::pages::mailbox) open: RwSignal<bool>,
    query: RwSignal<String, LocalStorage>,
    ordinal: RwSignal<usize>,
    revision: RwSignal<u64>,
    counts: RwSignal<(usize, usize)>,
    pub(in crate::pages::mailbox) ready: RwSignal<bool>,
    pub(in crate::pages::mailbox) loaded: RwSignal<bool>,
    pub(super) launcher: NodeRef,
    field: NodeRef,
}

impl Find {
    pub(super) fn new(mail: Mailbox, searchable: bool) -> Self {
        let mode = mail.mode;
        let find = Self {
            open: RwSignal::new(false),
            query: RwSignal::new_local(String::new()),
            ordinal: RwSignal::new(0),
            revision: RwSignal::new(0),
            counts: RwSignal::new((0, 0)),
            ready: RwSignal::new(false),
            loaded: RwSignal::new(false),
            launcher: NodeRef::new(),
            field: NodeRef::new(),
        };
        let focus = RenderEffect::new(move |_| {
            if find.field.get().is_some() && find.open.get_untracked() {
                find.field.focus();
            }
        });
        on_cleanup_local(move || drop(focus));
        let watch = RenderEffect::new(move |previous: Option<u64>| {
            let stamp = mail.find_shortcut.get();
            if searchable
                && previous.is_some_and(|old| old != stamp)
                && !mail.archive.open.get_untracked()
            {
                find.show();
            }
            stamp
        });
        on_cleanup_local(move || drop(watch));
        let changed = RenderEffect::new(move |previous: Option<Mode>| {
            let current = mode.get();
            if previous.is_some_and(|old| old != current) && find.open.get_untracked() {
                find.ordinal.set(0);
                find.counts.set((0, 0));
                find.revision.update(|n| *n = n.wrapping_add(1));
            }
            current
        });
        on_cleanup_local(move || drop(changed));
        find
    }
    pub(super) fn show(self) {
        self.open.set(true);
        self.field.focus();
        self.field.select_all();
    }
    fn close(self) {
        self.launcher.focus();
        self.open.set(false);
        self.change(String::new());
    }
    fn change(self, query: String) {
        self.counts.set((0, 0));
        self.ordinal.set(0);
        self.query.set(query);
        self.revision.update(|n| *n = n.wrapping_add(1));
    }
    fn step(self, forward: bool) {
        let (_, total) = self.counts.get_untracked();
        if total == 0 {
            return;
        }
        self.ordinal.update(|n| {
            *n = if forward {
                (*n + 1) % total
            } else {
                (*n + total - 1) % total
            }
        });
        self.revision.update(|n| *n = n.wrapping_add(1));
    }
    pub(in crate::pages::mailbox) fn request(self) -> (u64, String, usize) {
        (self.revision.get(), self.query.get(), self.ordinal.get())
    }
    pub(in crate::pages::mailbox) fn result(self, revision: u64, current: usize, total: usize) {
        if self.revision.get_untracked() == revision
            && self.counts.get_untracked() != (current, total)
        {
            self.counts.set((current, total));
        }
    }
    pub(super) fn bar(self, mode: RwSignal<Mode>, composing: RwSignal<bool>) -> AnyView {
        let value = Binding::controlled(Signal::derive_local(move || self.query.get()), move |v| {
            self.change(v)
        });
        let disabled = Signal::derive_local(move || self.counts.get().1 == 0);
        let status = move || {
            if self.query.with(String::is_empty) {
                return String::new();
            }
            if mode.get() == Mode::Original && !self.ready.get() {
                return text(if self.loaded.get() {
                    "mail-find-legacy"
                } else {
                    "mail-find-wait"
                });
            }
            let (current, total) = self.counts.get();
            if total == 0 {
                text("mail-find-none")
            } else {
                format!("{current} / {total}")
            }
        };
        AnyView::new(view! {
            row(class="mail-find-bar",
                on:key_down=move|ev:&mut EventCx<'_,events::KeyDown>|{
                    if composing.get_untracked() { return; }
                    if ev.modifiers.held().is_empty() && ev.key==Key::Named(NamedKey::Escape) {ev.prevent_default();ev.stop_propagation();self.close();}
                    else if (ev.modifiers.held().is_empty() || ev.modifiers.held() == Modifiers::SHIFT) && ev.key==Key::Named(NamedKey::Enter) && self.field.contains(ev.target) {
                        ev.prevent_default();ev.stop_propagation();self.step(!ev.modifiers.shift());
                    }
                }) {
                InputField(node_ref=self.field,class="mail-find-field",label=text("mail-find-in-document"),
                    placeholder=text("mail-find-in-document"),compact=true,value=value)
                text(class="mail-status mail-find-count") {{status}}
                IconButton(icon=IconName::ChevronUp,size=ButtonSize::IconSm,label=text("mail-find-previous"),
                    disabled=disabled,on:click=move |_|self.step(false))
                IconButton(icon=IconName::ChevronDown,size=ButtonSize::IconSm,label=text("mail-find-next"),
                    disabled=disabled,on:click=move |_|self.step(true))
                IconButton(icon=IconName::X,size=ButtonSize::IconSm,label=text("mail-close"),on:click=move |_|self.close())
            }
        })
    }
}
