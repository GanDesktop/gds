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
pub mod support;
pub mod views;

pub use controls::{
    accordion, button, clipboard, description_list, disclosure, hover_card, list, markdown, menu,
    overflow_toolbar, popover, tabs, time, tree,
};
pub use feedback::{
    AlertDialog, AlertDialogProps, AlertDialogSize, AlertTone, BannerTone, CommandPalette,
    CommandPaletteItem, CommandPaletteProps, FooterStatusPopover, FooterStatusPopoverProps,
    FooterStatusTone, InlineBanner, InlineBannerProps, LoadingOverlay, LoadingOverlayProps, Sheet,
    SheetProps, SheetSide, SheetSize, alert_dialog, banner, command_palette, dialog,
    loading_overlay, notifications, sheet, status_popover,
};
pub use forms::{
    Checkbox, CheckboxGroup, CheckboxGroupOption, CheckboxGroupOrientation, CheckboxGroupProps,
    CheckboxProps, CheckboxSize, CheckboxState, ColorPicker, ColorPickerProps, ColorSwatchGroup,
    ColorSwatchGroupProps, ColorSwatchOption, FormField, FormFieldOrientation, FormFieldProps,
    RadioGroup, RadioGroupProps, RadioOption, RadioOrientation, RgbColor, SegmentedControl,
    SegmentedControlProps, SegmentedOption, SegmentedSize, SelectField, SelectFieldProps,
    SelectOption, ToggleGroup, ToggleGroupProps, ToggleGroupSelection, ToggleOption, ToggleSwitch,
    ToggleSwitchProps, ToggleSwitchSize, checkbox, color_picker, field, form_field, radio,
    segmented, select, settings, switch, toggle_group,
};
pub(crate) use interaction::shortcut;
pub use interaction::{actions, drag, ime, keytips, region};
pub use layout::{frame, navigation, page, resizable, sidebar, split, window};
pub(crate) use primitives::metadata;
pub use primitives::{
    avatar, badge, capacity, card, empty, icon, kbd, link, progress, selectable_text, separator,
    skeleton, spinner, styles, themed_icon, tooltip,
};
pub use views::{about, file_inspection, help, logs, task_manager, terminal, thumbnail};

pub use accordion::{
    Accordion, AccordionContent, AccordionContentProps, AccordionItem, AccordionItemProps,
    AccordionProps, AccordionSelection, AccordionTrigger, AccordionTriggerProps,
};
pub use avatar::{
    Avatar, AvatarBadge, AvatarBadgeProps, AvatarGroup, AvatarGroupCount, AvatarGroupCountProps,
    AvatarGroupProps, AvatarProps, AvatarSize, initials_for_name,
};
pub use badge::{Badge, BadgeProps, BadgeVariant, Tag, TagProps, TagSize, TagTone};
pub use button::{IconButton, IconButtonProps};
pub use capacity::{CapacityBar, CapacityBarProps, CapacityTone};
pub use card::{
    Card, CardAction, CardActionProps, CardContent, CardContentProps, CardDescription,
    CardDescriptionProps, CardFooter, CardFooterProps, CardHeader, CardHeaderProps, CardProps,
    CardTitle, CardTitleProps, GroupBox, GroupBoxProps,
};
pub use clipboard::{CopyButton, CopyButtonProps};
pub use description_list::{
    DescriptionLayout, DescriptionList, DescriptionListProps, DescriptionRow, DescriptionRowProps,
    DescriptionSize, DescriptionValueAlign,
};
pub use dialog::DialogActions;
pub use drag::DragCard;
pub use empty::{EmptyState, EmptyStateProps};
pub use frame::{
    Frame, FrameContext, FrameFooter, FrameFooterProps, FrameProps, FrameToolbar,
    FrameToolbarProps, FrameWorkspace, FrameWorkspaceProps, WindowDragArea, WindowDragAreaProps,
};
pub use hover_card::{
    HoverCard, HoverCardContent, HoverCardContentProps, HoverCardProps, HoverCardTrigger,
    HoverCardTriggerProps,
};
pub use icon::{Icon, IconName, IconProps};
pub use ime::ImeComposition;
pub use kbd::{Kbd, KbdGroup, KbdGroupProps, KbdProps};
pub use link::{Link, LinkProps, LinkTone};
pub use list::ListSurface;
pub use markdown::{MarkdownView, MarkdownViewProps, is_safe_markdown_url, parse_gfm_blocks};
pub use navigation::{
    CornerAction, CornerActionProps, CornerButton, CornerButtonProps, HoverAction,
    HoverActionProps, NavItem, NavItemProps,
};
pub use overflow_toolbar::{OverflowAction, OverflowToolbar, OverflowToolbarProps};
pub use page::ContentPage;
pub use popover::{
    AnchoredPopover, AnchoredPopoverProps, PopoverRect, RectPopover, RectPopoverProps,
};
pub use progress::{
    Progress, ProgressProps, ProgressSize, ProgressTone, RingProgress, RingProgressProps,
};
pub use resizable::{
    ResizableHandle, ResizableHandleProps, ResizableOrientation, ResizablePanel,
    ResizablePanelGroup, ResizablePanelGroupProps, ResizablePanelProps,
};
pub use selectable_text::{SelectableText, SelectableTextProps};
pub use separator::{Separator, SeparatorOrientation, SeparatorProps};
pub use shortcut::{
    HeldModifier, Shortcut, ShortcutBadge, ShortcutBadgeProps, ShortcutHint, ShortcutHintProps,
};
pub use sidebar::{
    SidebarPresentation, SidebarState, use_sidebar_presentation, use_sidebar_presentation_widths,
};
pub use skeleton::{Skeleton, SkeletonProps, SkeletonText, SkeletonTextProps, SkeletonVariant};
pub use spinner::{Spinner, SpinnerProps};
pub use tabs::{
    Tabs, TabsActivation, TabsContent, TabsContentProps, TabsList, TabsListProps, TabsProps,
    TabsSize, TabsTrigger, TabsTriggerProps, TabsVariant,
};
pub use themed_icon::{
    IconCandidates, IconThemeRegistry, PathIcon, PathIconProps, ThemedIcon, ThemedIconProps,
};
pub use tree::{
    TreeCheckState, TreeEntry, TreeItem, TreeKeyAction, TreeView, TreeViewProps,
    compute_check_states, toggle_tree_check,
};
