//! Window-local settings and help navigation above the current mailbox.
use super::Mailbox;
use zgui::{
    prelude::*,
    view::{NodeId, current_host, focused_node},
};

#[derive(Clone, Copy, Default)]
pub(super) struct ReturnFocus {
    mailbox: Option<NodeId>,
    settings: Option<NodeId>,
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
pub(super) enum Subpage {
    Settings,
    Help,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Location {
    #[default]
    Mailbox,
    Settings,
    Help {
        from_settings: bool,
    },
}

impl Location {
    pub(super) fn page(self) -> Option<Subpage> {
        match self {
            Self::Mailbox => None,
            Self::Settings => Some(Subpage::Settings),
            Self::Help { .. } => Some(Subpage::Help),
        }
    }

    pub(super) fn has_settings(self) -> bool {
        matches!(
            self,
            Self::Settings
                | Self::Help {
                    from_settings: true
                }
        )
    }
}

impl Mailbox {
    pub(super) fn subpage(self) -> Option<Subpage> {
        self.location.get().page()
    }

    pub(super) fn open_subpage(self, page: Subpage) {
        let current = self.location.get_untracked();
        if current.page() == Some(page) {
            return;
        }
        let focus = focused_node().get_untracked();
        self.return_focus.update_value(|saved| match current {
            Location::Mailbox => saved.mailbox = focus,
            Location::Settings => saved.settings = focus,
            Location::Help { .. } => {}
        });
        self.location.set(match page {
            Subpage::Settings => Location::Settings,
            Subpage::Help => Location::Help {
                from_settings: current.has_settings(),
            },
        });
    }

    pub(super) fn close_subpage(self) {
        if self.location.get_untracked() != Location::Mailbox {
            self.location.set(Location::Mailbox);
        }
    }

    pub(super) fn back_from_subpage(self) {
        let saved = self.return_focus.get_value();
        let focus = match self.location.get_untracked() {
            Location::Mailbox => return,
            Location::Help {
                from_settings: true,
            } => {
                self.location.set(Location::Settings);
                saved.settings
            }
            Location::Settings if self.workspace.back_from_accounts() => return,
            _ => {
                self.close_subpage();
                saved.mailbox
            }
        };
        if let Some(node) = focus
            && let Some(host) = current_host()
        {
            host.focus(node);
        }
    }
}
