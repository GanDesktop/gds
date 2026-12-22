//! Story catalog metadata, categories, search filtering, and command palette projection.

use gds::ui::{CommandPaletteItem, IconName};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StoryCategory {
    Overview,
    Primitives,
    Controls,
    Layout,
    Forms,
    Fields,
    Feedback,
}

impl StoryCategory {
    pub const ALL: [Self; 7] = [
        Self::Overview,
        Self::Primitives,
        Self::Controls,
        Self::Layout,
        Self::Forms,
        Self::Fields,
        Self::Feedback,
    ];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Primitives => "Primitives",
            Self::Controls => "Controls",
            Self::Layout => "Layout",
            Self::Forms => "Forms",
            Self::Fields => "Fields",
            Self::Feedback => "Feedback",
        }
    }

    #[must_use]
    pub const fn layer_tag(self) -> &'static str {
        match self {
            Self::Overview => "GDS UI",
            Self::Primitives => "Layer 0 · Primitives",
            Self::Controls => "Layer 2 · Controls",
            Self::Layout => "Layer 3 · Layout",
            Self::Forms => "Layer 4 · Forms",
            Self::Fields => "Layer 4 · Fields",
            Self::Feedback => "Layer 5 · Feedback",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StoryId {
    #[default]
    Welcome,
    AvatarAndGroup,
    BadgeAndTag,
    CardAndGroupBox,
    EmptyState,
    KbdAndSeparator,
    Link,
    ProgressAndRing,
    SkeletonAndOverlay,
    SpinnerAndCapacity,
    Icons,
    Accordion,
    ButtonsAndClipboard,
    HoverCard,
    SelectableAndMarkdown,
    OverflowToolbar,
    Tabs,
    Popover,
    TreeView,
    DescriptionList,
    DisclosureAndMenus,
    ResizablePanels,
    CheckboxAndSwitch,
    FormField,
    MultiSelect,
    SelectAndSearchChoice,
    RadioAndToggleGroup,
    SegmentedControl,
    ColorPicker,
    InputAndPassword,
    NumberInput,
    TimeAndDatePickers,
    CalendarPickers,
    TagsAndTextarea,
    AlertDialog,
    CommandPalette,
    ModalAndConfirm,
    Sheet,
    BannerAndToasts,
    StatusPopover,
}

#[derive(Clone, Copy, Debug)]
pub struct StoryMeta {
    pub id: StoryId,
    pub slug: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub category: StoryCategory,
    pub icon: IconName,
    pub keywords: &'static str,
}

pub const STORIES: &[StoryMeta] = &[
    StoryMeta {
        id: StoryId::Welcome,
        slug: "welcome",
        title: "Welcome & Tokens",
        subtitle: "GDS design system layers, live semantic palette swatches, and quick jumps",
        category: StoryCategory::Overview,
        icon: IconName::Sparkles,
        keywords: "overview theme palette tokens colors architecture",
    },
    // Primitives
    StoryMeta {
        id: StoryId::AvatarAndGroup,
        slug: "avatar-group",
        title: "Avatar & AvatarGroup",
        subtitle: "Monogram initials, presence badges, and overlapping +N attendee stacks",
        category: StoryCategory::Primitives,
        icon: IconName::User,
        keywords: "avatar initials monogram badge group attendees profile",
    },
    StoryMeta {
        id: StoryId::BadgeAndTag,
        slug: "badge-tag",
        title: "Badge & Tag",
        subtitle: "Count/dot/icon badges and semantic status or closable tag pills",
        category: StoryCategory::Primitives,
        icon: IconName::Tag,
        keywords: "badge tag pill chip status count dot closable",
    },
    StoryMeta {
        id: StoryId::CardAndGroupBox,
        slug: "card-groupbox",
        title: "Card & GroupBox",
        subtitle: "Structured Card header/content/footer slots and desktop GroupBox sections",
        category: StoryCategory::Primitives,
        icon: IconName::LayoutTemplate,
        keywords: "card groupbox panel container section header footer",
    },
    StoryMeta {
        id: StoryId::EmptyState,
        slug: "empty-state",
        title: "EmptyState",
        subtitle: "Centered empty placeholders with icon media, guidance, and action slots",
        category: StoryCategory::Primitives,
        icon: IconName::CircleQuestionMark,
        keywords: "empty placeholder zero state onboarding",
    },
    StoryMeta {
        id: StoryId::KbdAndSeparator,
        slug: "kbd-separator",
        title: "Kbd & Separator",
        subtitle: "Keyboard shortcut keycaps, groups, and horizontal/vertical hairline dividers",
        category: StoryCategory::Primitives,
        icon: IconName::Type,
        keywords: "kbd keycap shortcut separator divider hairline",
    },
    StoryMeta {
        id: StoryId::Link,
        slug: "link",
        title: "Link",
        subtitle: "Accessible interactive hyperlinks with Primary/Muted/Danger tones and external icon",
        category: StoryCategory::Primitives,
        icon: IconName::ExternalLink,
        keywords: "link anchor hyperlink url external navigation",
    },
    StoryMeta {
        id: StoryId::SpinnerAndCapacity,
        slug: "spinner-capacity",
        title: "Spinner & CapacityBar",
        subtitle: "GPU-rendered loading spinners and determinate/indeterminate capacity meters",
        category: StoryCategory::Primitives,
        icon: IconName::LoaderCircle,
        keywords: "spinner progress loading capacity meter bar storage",
    },
    StoryMeta {
        id: StoryId::ProgressAndRing,
        slug: "progress-ring",
        title: "Progress & RingProgress",
        subtitle: "Determinate/indeterminate linear progress bars and analytical SDF circular rings",
        category: StoryCategory::Primitives,
        icon: IconName::LoaderCircle,
        keywords: "progress bar ring circular determinate indeterminate percent loading",
    },
    StoryMeta {
        id: StoryId::SkeletonAndOverlay,
        slug: "skeleton-overlay",
        title: "Skeleton & LoadingOverlay",
        subtitle: "Pulsing content placeholders and scoped translucent loading scrims",
        category: StoryCategory::Feedback,
        icon: IconName::Sparkles,
        keywords: "skeleton shimmer placeholder loading overlay scrim busy spinner",
    },
    StoryMeta {
        id: StoryId::SelectableAndMarkdown,
        slug: "selectable-markdown",
        title: "SelectableText & MarkdownView",
        subtitle: "Native drag-selectable read-only text and safe GFM Markdown with copyable code and tables",
        category: StoryCategory::Controls,
        icon: IconName::FileText,
        keywords: "selectable text markdown gfm rich code table copy link",
    },
    StoryMeta {
        id: StoryId::Icons,
        slug: "icons",
        title: "Icon Gallery",
        subtitle: "Searchable catalog of all embedded Lucide/Tabler SVG icons with click-to-copy",
        category: StoryCategory::Primitives,
        icon: IconName::LayoutGrid,
        keywords: "icon icons lucide svg glyph vector",
    },
    // Controls
    StoryMeta {
        id: StoryId::Accordion,
        slug: "accordion",
        title: "Accordion",
        subtitle: "Single and multi-expand collapsible sections with animated disclosure chevrons",
        category: StoryCategory::Controls,
        icon: IconName::List,
        keywords: "accordion collapsible fold expand single multiple faq",
    },
    StoryMeta {
        id: StoryId::ButtonsAndClipboard,
        slug: "buttons-clipboard",
        title: "Button & CopyButton",
        subtitle: "Variants, sizes, loading/toggled states, icon buttons, and Wayland clipboard copy",
        category: StoryCategory::Controls,
        icon: IconName::ClipboardCopy,
        keywords: "button iconbutton clipboard copy action primary outline ghost destructive",
    },
    StoryMeta {
        id: StoryId::HoverCard,
        slug: "hover-card",
        title: "HoverCard",
        subtitle: "Delayed hover-triggered floating preview cards for contacts, events, and links",
        category: StoryCategory::Controls,
        icon: IconName::Sparkles,
        keywords: "hover card preview popover tooltip contact profile",
    },
    StoryMeta {
        id: StoryId::OverflowToolbar,
        slug: "overflow-toolbar",
        title: "OverflowToolbar",
        subtitle: "Action toolbar that automatically folds excess buttons into a ... overflow menu",
        category: StoryCategory::Controls,
        icon: IconName::Ellipsis,
        keywords: "overflow toolbar actions menu responsive collapse",
    },
    StoryMeta {
        id: StoryId::Tabs,
        slug: "tabs",
        title: "Tabs",
        subtitle: "Underline, Pill, Outline, and Segmented tab bars with badges and keyboard roving",
        category: StoryCategory::Controls,
        icon: IconName::LayoutTemplate,
        keywords: "tabs tabbar underline pill outline segmented panel",
    },
    StoryMeta {
        id: StoryId::Popover,
        slug: "popover",
        title: "Popover",
        subtitle: "Element-anchored AnchoredPopover and coordinate-anchored RectPopover surfaces",
        category: StoryCategory::Controls,
        icon: IconName::MessageSquare,
        keywords: "popover anchored rect floating overlay tooltip card",
    },
    StoryMeta {
        id: StoryId::TreeView,
        slug: "tree-view",
        title: "TreeView",
        subtitle: "Hierarchical tree with swatches, WAI-ARIA keyboard navigation, and tri-state cascading checkboxes",
        category: StoryCategory::Controls,
        icon: IconName::FolderTree,
        keywords: "tree treeview hierarchy folder outline keyboard checkbox cascade",
    },
    StoryMeta {
        id: StoryId::DescriptionList,
        slug: "description-list",
        title: "DescriptionList",
        subtitle: "Structured key-value metadata inspection rows in horizontal and vertical layouts",
        category: StoryCategory::Controls,
        icon: IconName::List,
        keywords: "description list metadata key value inspector properties",
    },
    StoryMeta {
        id: StoryId::DisclosureAndMenus,
        slug: "disclosure-menus",
        title: "Disclosure & Menus",
        subtitle: "Animated disclosure chevrons, collapsible sections, and right-click ContextMenuHost",
        category: StoryCategory::Controls,
        icon: IconName::Menu,
        keywords: "disclosure collapsible chevron menu contextmenu popup",
    },
    // Layout
    StoryMeta {
        id: StoryId::ResizablePanels,
        slug: "resizable-panels",
        title: "ResizablePanelGroup",
        subtitle: "Multi-pane horizontal and nested vertical split panels with drag handles and double-click reset",
        category: StoryCategory::Layout,
        icon: IconName::Columns3Cog,
        keywords: "resizable split pane layout handle drag panel workspace",
    },
    // Forms
    StoryMeta {
        id: StoryId::CheckboxAndSwitch,
        slug: "checkbox-switch",
        title: "Checkbox, Group & Switch",
        subtitle: "Three-state Checkbox, multi-value CheckboxGroup, and ToggleSwitch controls",
        category: StoryCategory::Forms,
        icon: IconName::ListTodo,
        keywords: "checkbox checkboxgroup switch toggle boolean indeterminate mixed",
    },
    StoryMeta {
        id: StoryId::FormField,
        slug: "form-field",
        title: "FormField",
        subtitle: "Unified form wrapper with required marker, description, trailing slot, and live alert errors",
        category: StoryCategory::Forms,
        icon: IconName::ShieldCheck,
        keywords: "form field validation error label required helper description",
    },
    StoryMeta {
        id: StoryId::MultiSelect,
        slug: "multi-select",
        title: "MultiSelectField",
        subtitle: "Searchable multi-select combobox with removable Tag chips, swatches, and creatable values",
        category: StoryCategory::Forms,
        icon: IconName::Tag,
        keywords: "multiselect combobox chips tags searchable creatable filter",
    },
    StoryMeta {
        id: StoryId::SelectAndSearchChoice,
        slug: "select-search",
        title: "Select & SearchChoice",
        subtitle: "Clearable SelectField with swatches/icons and searchable SearchChoiceField combobox",
        category: StoryCategory::Forms,
        icon: IconName::ChevronDown,
        keywords: "select clearable dropdown combobox search choice swatch",
    },
    StoryMeta {
        id: StoryId::RadioAndToggleGroup,
        slug: "radio-toggle-group",
        title: "Radio & ToggleGroup",
        subtitle: "Exclusive RadioGroup options and single/multi-select ToggleGroup chip bars",
        category: StoryCategory::Forms,
        icon: IconName::CircleCheck,
        keywords: "radio radiogroup togglegroup multi select chips weekdays",
    },
    StoryMeta {
        id: StoryId::SegmentedControl,
        slug: "segmented",
        title: "SegmentedControl",
        subtitle: "Compact mutually exclusive option switchers with icons and numeric badges",
        category: StoryCategory::Forms,
        icon: IconName::Columns3Cog,
        keywords: "segmented control switcher view",
    },
    StoryMeta {
        id: StoryId::ColorPicker,
        slug: "color-picker",
        title: "ColorPicker & Swatches",
        subtitle: "WGSL HSV hue-ring + rotating SV-triangle color picker, Hex editor, and swatch strip",
        category: StoryCategory::Forms,
        icon: IconName::Palette,
        keywords: "color picker swatch wheel hsv hex palette",
    },
    // Fields
    StoryMeta {
        id: StoryId::InputAndPassword,
        slug: "input-password",
        title: "Input & PasswordField",
        subtitle: "Single-line text inputs (clearable, icons, invalid) and revealable PasswordField",
        category: StoryCategory::Fields,
        icon: IconName::Lock,
        keywords: "input text password secret reveal lock field",
    },
    StoryMeta {
        id: StoryId::NumberInput,
        slug: "number-input",
        title: "NumberInputField",
        subtitle: "Spinbutton numeric entry with steppers, arrow/PageUp/Home/End stepping, and affixes",
        category: StoryCategory::Fields,
        icon: IconName::Gauge,
        keywords: "number numeric stepper spinbutton min max precision prefix suffix",
    },
    StoryMeta {
        id: StoryId::TimeAndDatePickers,
        slug: "time-date-pickers",
        title: "TimeField & Date/Time Pickers",
        subtitle: "Segmented keyboard TimeField alongside floating DatePickerField and TimePickerField",
        category: StoryCategory::Fields,
        icon: IconName::Clock,
        keywords: "time date calendar picker segmented keyboard 24h 12h",
    },
    StoryMeta {
        id: StoryId::CalendarPickers,
        slug: "calendar-pickers",
        title: "DateTime, MiniCalendar & Period",
        subtitle: "Unified DateTimePickerField, standalone MiniCalendar with week numbers/dots, MonthPicker & YearPicker",
        category: StoryCategory::Fields,
        icon: IconName::Calendar,
        keywords: "datetime minicalendar monthpicker yearpicker decade week numbers calendar",
    },
    StoryMeta {
        id: StoryId::TagsAndTextarea,
        slug: "tags-textarea",
        title: "TagsInput & Textarea",
        subtitle: "Multi-chip TagsInputField with comma/Enter commit and auto-sized TextareaField",
        category: StoryCategory::Fields,
        icon: IconName::FileText,
        keywords: "tags chips multi input textarea notes multiline",
    },
    // Feedback
    StoryMeta {
        id: StoryId::AlertDialog,
        slug: "alert-dialog",
        title: "AlertDialog",
        subtitle: "High-attention confirmation modal where outside scrim presses never accidentally dismiss",
        category: StoryCategory::Feedback,
        icon: IconName::TriangleAlert,
        keywords: "alert dialog destructive warning confirm modal",
    },
    StoryMeta {
        id: StoryId::CommandPalette,
        slug: "command-palette",
        title: "CommandPalette",
        subtitle: "Spotlight Ctrl+K modal launcher with keyboard navigation, categories, and keycaps",
        category: StoryCategory::Feedback,
        icon: IconName::Search,
        keywords: "command palette spotlight ctrl+k launcher search",
    },
    StoryMeta {
        id: StoryId::ModalAndConfirm,
        slug: "modal-confirm",
        title: "ModalDialog & Confirm",
        subtitle: "Focus-trapped modal dialogs, confirmation prompts, and destructive delete flows",
        category: StoryCategory::Feedback,
        icon: IconName::ShieldCheck,
        keywords: "modal dialog confirm destructive alert overlay",
    },
    StoryMeta {
        id: StoryId::Sheet,
        slug: "sheet",
        title: "Sheet (Slide-Over Drawer)",
        subtitle: "Edge-anchored Left, Right, and Bottom slide-over drawers with scrollable body and footer",
        category: StoryCategory::Feedback,
        icon: IconName::PanelRight,
        keywords: "sheet drawer slide over panel sidebar inspector right left bottom",
    },
    StoryMeta {
        id: StoryId::BannerAndToasts,
        slug: "banner-toasts",
        title: "InlineBanner & Toasts",
        subtitle: "Flat 3px-accented inline banners and live non-blocking toast notifications",
        category: StoryCategory::Feedback,
        icon: IconName::Bell,
        keywords: "banner alert toast notification info warning error success",
    },
    StoryMeta {
        id: StoryId::StatusPopover,
        slug: "status-popover",
        title: "FooterStatusPopover",
        subtitle: "Compact 24px status capsule anchored to an upward opaque progress/status popover",
        category: StoryCategory::Feedback,
        icon: IconName::Activity,
        keywords: "footer status popover sync progress offline attention",
    },
];

#[must_use]
pub fn meta_of(id: StoryId) -> &'static StoryMeta {
    STORIES.iter().find(|m| m.id == id).unwrap_or(&STORIES[0])
}

#[must_use]
pub fn find_by_slug(slug: &str) -> Option<StoryId> {
    STORIES.iter().find(|m| m.slug == slug).map(|m| m.id)
}

#[must_use]
pub fn matches_query(meta: &StoryMeta, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    meta.title.to_ascii_lowercase().contains(&q)
        || meta.subtitle.to_ascii_lowercase().contains(&q)
        || meta.category.title().to_ascii_lowercase().contains(&q)
        || meta.keywords.to_ascii_lowercase().contains(&q)
}

#[must_use]
pub fn palette_items_for(query: &str) -> Vec<CommandPaletteItem> {
    STORIES
        .iter()
        .filter(|m| matches_query(m, query))
        .map(|m| {
            CommandPaletteItem::new(m.slug, m.title)
                .subtitle(m.subtitle)
                .category(m.category.title())
                .icon(m.icon)
        })
        .collect()
}
