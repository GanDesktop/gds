//! Shared `MenuEntry` builders and window-owner callback adapters for workspace menus.

use gds::i18n;
use gds::ui::{
    IconName, Shortcut,
    menu::{MenuEntry, MenuIcon},
};
use zgui::reactive::UnsyncCallback;

use crate::{pages::workspace::state::context::Context, shared::ui::actions::Command};

pub(super) fn owner_action(
    ctx: &Context,
    action: impl Fn(&Context) + 'static,
) -> UnsyncCallback<()> {
    let weak = ctx.downgrade();
    UnsyncCallback::new(move |()| {
        if let Some(ctx) = weak.upgrade() {
            ctx.services().owner.with(|| action(&ctx));
        }
    })
}

pub(super) fn owner_toggle(
    ctx: &Context,
    action: impl Fn(&Context) + 'static,
) -> UnsyncCallback<bool> {
    let weak = ctx.downgrade();
    UnsyncCallback::new(move |_| {
        if let Some(ctx) = weak.upgrade() {
            ctx.services().owner.with(|| action(&ctx));
        }
    })
}

pub(super) struct MenuItemBuilder {
    label: String,
    icon: Option<MenuIcon>,
    tooltip: Option<String>,
    shortcut: Option<Shortcut>,
    disabled: bool,
    destructive: bool,
}

impl MenuItemBuilder {
    pub(super) fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            tooltip: None,
            shortcut: None,
            disabled: false,
            destructive: false,
        }
    }

    pub(super) fn localized(label_id: &'static str) -> Self {
        Self::new(i18n::text_untracked(label_id))
    }

    pub(super) fn icon(mut self, icon: impl Into<MenuIcon>) -> Self {
        self.icon = Some(icon.into());
        self
    }

    pub(super) fn maybe_icon(mut self, icon: Option<impl Into<MenuIcon>>) -> Self {
        self.icon = icon.map(Into::into);
        self
    }

    pub(super) fn tooltip(mut self, tooltip: Option<String>) -> Self {
        self.tooltip = tooltip;
        self
    }

    pub(super) fn shortcut(mut self, shortcut: Option<Shortcut>) -> Self {
        self.shortcut = shortcut;
        self
    }

    pub(super) fn command(mut self, command: Option<Command>) -> Self {
        self.shortcut = command.map(Command::shortcut);
        if command == Some(Command::DeletePermanent) {
            self.destructive = true;
        }
        self
    }

    pub(super) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(super) fn destructive(mut self, destructive: bool) -> Self {
        self.destructive = destructive;
        self
    }

    pub(super) fn build(self, ctx: &Context, action: impl Fn(&Context) + 'static) -> MenuEntry {
        self.build_callback(owner_action(ctx, action))
    }

    pub(super) fn build_callback(self, on_select: UnsyncCallback<()>) -> MenuEntry {
        MenuEntry::Item {
            label: self.label,
            icon: self.icon,
            tooltip: self.tooltip,
            shortcut: self.shortcut,
            disabled: self.disabled,
            destructive: self.destructive,
            on_select,
        }
    }
}

pub(super) fn labeled_item(
    ctx: &Context,
    label: String,
    icon: Option<IconName>,
    command: Option<Command>,
    disabled: bool,
    action: impl Fn(&Context) + 'static,
) -> MenuEntry {
    MenuItemBuilder::new(label)
        .maybe_icon(icon)
        .command(command)
        .disabled(disabled)
        .build(ctx, action)
}

pub(super) fn localized_item(
    ctx: &Context,
    label_id: &'static str,
    icon: Option<IconName>,
    command: Option<Command>,
    disabled: bool,
    action: impl Fn(&Context) + 'static,
) -> MenuEntry {
    MenuItemBuilder::localized(label_id)
        .maybe_icon(icon)
        .command(command)
        .disabled(disabled)
        .build(ctx, action)
}
