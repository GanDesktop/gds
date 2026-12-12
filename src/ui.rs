//! Reusable `zgui` components and their reactive state, events, and rendering helpers.
//!
//! Organized in acyclic dependency layers:
//! `primitives` <- `interaction` <- `controls` <- (`layout`, `forms`) <- `feedback` <- `views`.

pub mod controls;
pub mod feedback;
pub mod forms;
pub mod interaction;
pub mod layout;
pub mod primitives;
pub(crate) mod support;
pub mod views;

pub use controls::{button, disclosure, list, menu, time};
pub use feedback::{
    BannerTone, FooterStatusPopover, FooterStatusPopoverProps, FooterStatusTone, InlineBanner,
    InlineBannerProps, banner, dialog, notifications, status_popover,
};
pub use forms::{
    SegmentedControl, SegmentedControlProps, SegmentedOption, SegmentedSize, ToggleSwitch,
    ToggleSwitchProps, ToggleSwitchSize, field, segmented, settings, switch,
};
pub(crate) use interaction::shortcut;
pub use interaction::{actions, drag, keytips, region};
pub use layout::{frame, navigation, page, sidebar, split, window};
pub(crate) use primitives::metadata;
pub use primitives::{capacity, icon, spinner, styles, themed_icon, tooltip};
pub use views::{about, file_inspection, help, logs, task_manager, terminal, thumbnail};

pub use button::{IconButton, IconButtonProps};
pub use capacity::{CapacityBar, CapacityBarProps, CapacityTone};
pub use dialog::DialogActions;
pub use drag::DragCard;
pub use frame::{
    Frame, FrameContext, FrameFooter, FrameFooterProps, FrameProps, FrameToolbar,
    FrameToolbarProps, FrameWorkspace, FrameWorkspaceProps, WindowDragArea, WindowDragAreaProps,
};
pub use icon::{Icon, IconName, IconProps};
pub use list::ListSurface;
pub use navigation::{
    CornerAction, CornerActionProps, CornerButton, CornerButtonProps, HoverAction,
    HoverActionProps, NavItem, NavItemProps,
};
pub use page::ContentPage;
pub use shortcut::{
    HeldModifier, Shortcut, ShortcutBadge, ShortcutBadgeProps, ShortcutHint, ShortcutHintProps,
};
pub use sidebar::{
    SidebarPresentation, SidebarState, use_sidebar_presentation, use_sidebar_presentation_widths,
};
pub use spinner::{Spinner, SpinnerProps};
pub use themed_icon::{
    IconCandidates, IconThemeRegistry, PathIcon, PathIconProps, ThemedIcon, ThemedIconProps,
};
