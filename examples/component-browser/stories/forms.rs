//! Layer 4 Forms stories: Checkbox/Switch, Select/SearchChoice, Radio/ToggleGroup, SegmentedControl, ColorPicker.

use gds::ui::{
    CheckboxGroupOption, CheckboxGroupOrientation, CheckboxGroupProps, CheckboxProps, CheckboxSize,
    CheckboxState, ColorPickerProps, ColorSwatchGroupProps, FormFieldProps, IconName,
    RadioGroupProps, RadioOption, RadioOrientation, RgbColor, SegmentedControlProps,
    SegmentedOption, SegmentedSize, SelectFieldProps, SelectOption, TagProps, TagSize,
    ToggleGroupProps, ToggleGroupSelection, ToggleOption, ToggleSwitchProps, ToggleSwitchSize,
    checkbox::bool_binding,
    field::{
        InputFieldProps, MultiSelectFieldProps, MultiSelectOption, SearchChoiceFieldProps,
        SearchOption,
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback, view};
use zgui_ui_primitives::Binding;

use crate::stories::{StoryCtx, story_card};

pub fn render_checkbox_and_switch(ctx: StoryCtx) -> AnyView {
    let opt_sync = RwSignal::new_local(true);
    let opt_alerts = RwSignal::new_local(false);
    let tri_state = RwSignal::new_local(CheckboxState::Mixed);
    let compact_mode = RwSignal::new_local(true);
    let reduce_motion = RwSignal::new_local(false);

    let sync_bind = bool_binding(
        Signal::derive_local(move || opt_sync.get()),
        move |v: bool| {
            opt_sync.set(v);
            ctx.log(format!("Background Sync checkbox → {v}"));
        },
    );
    let alerts_bind = bool_binding(
        Signal::derive_local(move || opt_alerts.get()),
        move |v: bool| {
            opt_alerts.set(v);
            ctx.log(format!("Desktop Alerts checkbox → {v}"));
        },
    );
    let tri_bind = Binding::controlled(
        Signal::derive_local(move || tri_state.get()),
        move |next: CheckboxState| {
            tri_state.set(next);
            ctx.log(format!("Tri-state checkbox → {next:?}"));
        },
    );
    let compact_bind = Binding::controlled(
        Signal::derive_local(move || compact_mode.get()),
        move |v: bool| {
            compact_mode.set(v);
            ctx.log(format!("Compact Density switch → {v}"));
        },
    );
    let motion_bind = Binding::controlled(
        Signal::derive_local(move || reduce_motion.get()),
        move |v: bool| {
            reduce_motion.set(v);
            ctx.log(format!("Reduce Motion switch → {v}"));
        },
    );

    let notify_channels = RwSignal::new_local(vec!["desktop".to_owned(), "sound".to_owned()]);
    let channels_bind = Binding::controlled(
        Signal::derive_local(move || notify_channels.get()),
        move |next: Vec<String>| {
            ctx.log(format!("CheckboxGroup → {}", next.join(", ")));
            notify_channels.set(next);
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "Checkbox (Boolean, Description & Three-State Mixed)",
                "Accessible GDS Checkbox wrapping zgui_ui::Checkbox with Sm/Md tiers and tri-state support.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        Checkbox(
                            checked = sync_bind,
                            label = Signal::stored_local("Enable background CalDAV sync".to_owned()),
                            description = Signal::stored_local(
                                "Uses RFC 6578 sync-token incremental pulls every 15 minutes.".to_owned(),
                            ),
                        )
                        Checkbox(
                            checked = alerts_bind,
                            size = CheckboxSize::Sm,
                            label = Signal::stored_local("Play subtle reminder chime".to_owned()),
                        )
                        Checkbox(
                            checked = tri_bind,
                            label = Signal::stored_local("Select all visible calendars (starts Mixed)".to_owned()),
                        )
                        Checkbox(
                            checked = Binding::controlled(
                                Signal::stored_local(CheckboxState::Yes),
                                |_| {},
                            ),
                            disabled = Signal::stored_local(true),
                            label = Signal::stored_local("Disabled checked option".to_owned()),
                        )
                    }
                }),
            )}
            {story_card(
                "CheckboxGroup (Multi-Value Selection)",
                "Coordinated multi-select checkbox list binding directly to `Vec<String>`.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        CheckboxGroup(
                            values = channels_bind,
                            orientation = CheckboxGroupOrientation::Vertical,
                            label = Signal::stored_local("Reminder delivery".to_owned()),
                            options = Signal::stored_local(vec![
                                CheckboxGroupOption::new("desktop", "Desktop Notification")
                                    .description("Native freedesktop D-Bus notification banner."),
                                CheckboxGroupOption::new("sound", "Subtle Chime")
                                    .description("Short non-intrusive acoustic alert."),
                                CheckboxGroupOption::new("email", "Email Digest")
                                    .description("Daily morning agenda summary."),
                                CheckboxGroupOption::new("sms", "SMS Gateway (unavailable)")
                                    .disabled(true),
                            ]),
                        )
                        box(class = "cb-readout") {
                            {move || format!("Active channels: [{}]", notify_channels.get().join(", "))}
                        }
                    }
                }),
            )}
            {story_card(
                "ToggleSwitch",
                "Immediate binary toggle switch in Sm and Md sizes.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        ToggleSwitch(
                            checked = compact_bind,
                            size = ToggleSwitchSize::Md,
                            label = "Compact density".to_owned(),
                        )
                        text { {move || if compact_mode.get() { "Compact density: On" } else { "Compact density: Off" }} }
                        ToggleSwitch(
                            checked = motion_bind,
                            size = ToggleSwitchSize::Sm,
                            label = "Reduce motion".to_owned(),
                        )
                        text { {move || if reduce_motion.get() { "Reduce motion: On" } else { "Reduce motion: Off" }} }
                    }
                }),
            )}
        }
    })
}

pub fn render_form_field(ctx: StoryCtx) -> AnyView {
    let title = RwSignal::new_local("".to_owned());
    let server_url = RwSignal::new_local("http://caldav.local".to_owned());

    let title_bind = Binding::controlled(
        Signal::derive_local(move || title.get()),
        move |v: String| {
            ctx.log(format!("FormField title → \"{v}\""));
            title.set(v);
        },
    );
    let url_bind = Binding::controlled(
        Signal::derive_local(move || server_url.get()),
        move |v: String| {
            ctx.log(format!("FormField URL → \"{v}\""));
            server_url.set(v);
        },
    );

    let title_error = Signal::derive_local(move || {
        title
            .with(|s| s.trim().is_empty())
            .then(|| "Event title is required before saving.".to_owned())
    });
    let title_invalid = Signal::derive_local(move || title_error.with(Option::is_some));

    let url_error = Signal::derive_local(move || {
        server_url.with(|s| {
            (!s.starts_with("https://"))
                .then(|| "CalDAV URLs must use HTTPS for credential safety.".to_owned())
        })
    });
    let url_invalid = Signal::derive_local(move || url_error.with(Option::is_some));

    AnyView::new(view! {
        {story_card(
            "FormField (Required Marker, Description, Trailing Slot & Live Validation Alert)",
            "Type into either field to watch the inline Role::Alert validation error clear live.",
            AnyView::new(view! {
                row(class = "cb-field-grid") {
                    box(class = "cb-field-cell") {
                        FormField(
                            label = Signal::stored_local("Event Title".to_owned()),
                            description = Signal::stored_local("Displayed across month, week, and agenda views.".to_owned()),
                            required = true,
                            error = title_error,
                            trailing = AnyView::new(view! {
                                Tag(size = TagSize::Xs, tabular = true) {
                                    {move || format!("{} chars", title.with(String::len))}
                                }
                            }),
                        ) {
                            InputField(
                                value = title_bind,
                                compact = true,
                                invalid = title_invalid,
                                placeholder = Signal::stored_local("e.g. Architecture Review".to_owned()),
                                label = Signal::stored_local("Event Title".to_owned()),
                            )
                        }
                    }
                    box(class = "cb-field-cell") {
                        FormField(
                            label = Signal::stored_local("CalDAV Server URL".to_owned()),
                            description = Signal::stored_local("Change http:// to https:// to clear validation.".to_owned()),
                            required = true,
                            error = url_error,
                        ) {
                            InputField(
                                value = url_bind,
                                compact = true,
                                invalid = url_invalid,
                                leading_icon = IconName::Globe,
                                label = Signal::stored_local("CalDAV Server URL".to_owned()),
                            )
                        }
                    }
                }
            }),
        )}
    })
}

pub fn render_multi_select(ctx: StoryCtx) -> AnyView {
    let selected = RwSignal::new_local(vec!["work".to_owned(), "wayland".to_owned()]);
    let bind = Binding::controlled(
        Signal::derive_local(move || selected.get()),
        move |next: Vec<String>| {
            ctx.log(format!(
                "MultiSelectField ({}) → {}",
                next.len(),
                next.join(", ")
            ));
            selected.set(next);
        },
    );
    let opts = Signal::stored_local(vec![
        MultiSelectOption::new("work", "Work")
            .swatch("var(--gds-primary)")
            .keywords(["office", "team"]),
        MultiSelectOption::new("wayland", "Wayland OSS")
            .swatch("var(--gds-warning)")
            .keywords(["linux", "compositor"]),
        MultiSelectOption::new("personal", "Personal")
            .swatch("var(--gds-success)")
            .keywords(["home", "family"]),
        MultiSelectOption::new("design", "Design System")
            .icon(IconName::Palette)
            .keywords(["ui", "tokens"]),
        MultiSelectOption::new("release", "Release Blocker")
            .icon(IconName::TriangleAlert)
            .keywords(["p0", "urgent"]),
        MultiSelectOption::new("archived", "Archived (disabled)")
            .icon(IconName::Archive)
            .disabled(true),
    ]);

    AnyView::new(view! {
        {story_card(
            "MultiSelectField (Searchable + Swatches + Creatable Chips)",
            "Type to filter options, press Enter to toggle or create a brand new tag, or Backspace on empty input to remove the last chip.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    MultiSelectField(
                        values = bind,
                        options = opts,
                        creatable = true,
                        max_values = 5,
                        compact = true,
                        placeholder = Signal::stored_local("Filter or create labels…".to_owned()),
                        label = Signal::stored_local("Labels".to_owned()),
                    )
                    box(class = "cb-readout") {
                        {move || format!("Selected (max 5): [{}]", selected.get().join(", "))}
                    }
                }
            }),
        )}
    })
}

pub fn render_select_and_search(ctx: StoryCtx) -> AnyView {
    let calendar = RwSignal::new_local("work".to_owned());
    let repeat = RwSignal::new_local("weekly".to_owned());
    let tz = RwSignal::new_local("Asia/Shanghai".to_owned());

    let cal_bind = Binding::controlled(
        Signal::derive_local(move || calendar.get()),
        move |v: String| {
            ctx.log(format!("Calendar Select → {v}"));
            calendar.set(v);
        },
    );
    let rep_bind = Binding::controlled(
        Signal::derive_local(move || repeat.get()),
        move |v: String| {
            ctx.log(format!("Repeat Select → {v}"));
            repeat.set(v);
        },
    );
    let tz_bind = Binding::controlled(Signal::derive_local(move || tz.get()), move |v: String| {
        ctx.log(format!("Timezone SearchChoice → {v}"));
        tz.set(v);
    });

    let cal_options = Signal::stored_local(vec![
        SelectOption::new("work", "Work").swatch("var(--gds-primary)"),
        SelectOption::new("personal", "Personal").swatch("var(--gds-success)"),
        SelectOption::new("oss", "Wayland OSS").swatch("var(--gds-warning)"),
        SelectOption::new("holidays", "Holidays (read-only)")
            .icon(IconName::Lock)
            .disabled(true),
    ]);
    let repeat_options = Signal::stored_local(vec![
        SelectOption::new("none", "Does not repeat"),
        SelectOption::new("daily", "Every day").icon(IconName::RefreshCw),
        SelectOption::new("weekly", "Every week").icon(IconName::RefreshCw),
        SelectOption::new("monthly", "Every month").icon(IconName::RefreshCw),
    ]);
    let tz_options = Signal::stored_local(vec![
        SearchOption::new("Asia/Shanghai", "Asia / Shanghai (UTC+8)")
            .with_keywords(["china", "cst"]),
        SearchOption::new("Asia/Tokyo", "Asia / Tokyo (UTC+9)").with_keywords(["japan", "jst"]),
        SearchOption::new("Europe/Berlin", "Europe / Berlin (CET)").with_keywords(["germany"]),
        SearchOption::new("Europe/London", "Europe / London (GMT)").with_keywords(["uk"]),
        SearchOption::new("America/New_York", "America / New York (EST)")
            .with_keywords(["us", "nyc"]),
        SearchOption::new("America/Los_Angeles", "America / Los Angeles (PST)")
            .with_keywords(["pacific"]),
        SearchOption::new("UTC", "Coordinated Universal Time (UTC)").with_keywords(["utc", "gmt"]),
    ]);

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "SelectField (Swatches, Icons & Disabled Items)",
                "Data-driven single-select dropdown wrapping zgui_ui::Select.",
                AnyView::new(view! {
                    row(class = "cb-field-grid") {
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Calendar (clearable + swatches)"} }
                            SelectField(
                                value = cal_bind,
                                compact = true,
                                clearable = true,
                                placeholder = "Choose a calendar…".to_owned(),
                                on_clear = UnsyncCallback::new(move |()| {
                                    ctx.log("Cleared Calendar SelectField");
                                }),
                                options = cal_options,
                                label = "Calendar".to_owned(),
                            )
                        }
                        column(class = "cb-field-cell") {
                            text(class = "cb-field-label") { {"Recurrence Preset"} }
                            SelectField(
                                value = rep_bind,
                                compact = true,
                                options = repeat_options,
                                label = "Repeat".to_owned(),
                            )
                        }
                    }
                }),
            )}
            {story_card(
                "SearchChoiceField (Searchable Combobox)",
                "Filterable option list with keyword matching and keyboard scrolling.",
                AnyView::new(view! {
                    column(class = "cb-field-cell") {
                        text(class = "cb-field-label") { {"Timezone"} }
                        SearchChoiceField(
                            value = tz_bind,
                            options = tz_options,
                            label = Signal::stored_local("Timezone".to_owned()),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_radio_and_toggle_group(ctx: StoryCtx) -> AnyView {
    let scope = RwSignal::new_local("occurrence".to_owned());
    let weekdays = RwSignal::new_local(vec!["MO".to_owned(), "WE".to_owned(), "FR".to_owned()]);
    let align = RwSignal::new_local(vec!["left".to_owned()]);

    let scope_bind = Binding::controlled(
        Signal::derive_local(move || scope.get()),
        move |v: String| {
            ctx.log(format!("RadioGroup → {v}"));
            scope.set(v);
        },
    );
    let days_bind = Binding::controlled(
        Signal::derive_local(move || weekdays.get()),
        move |next: Vec<String>| {
            ctx.log(format!("Weekdays → {}", next.join(", ")));
            weekdays.set(next);
        },
    );
    let align_bind = Binding::controlled(
        Signal::derive_local(move || align.get()),
        move |next: Vec<String>| {
            ctx.log(format!("Single ToggleGroup → {}", next.join(", ")));
            align.set(next);
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "RadioGroup",
                "Mutually exclusive vertical radio options with optional descriptions.",
                AnyView::new(view! {
                    RadioGroup(
                        value = scope_bind,
                        orientation = RadioOrientation::Vertical,
                        label = "Edit scope".to_owned(),
                        options = Signal::stored_local(vec![
                            RadioOption::new("occurrence", "This occurrence only")
                                .description("Creates a RECURRENCE-ID override without altering siblings."),
                            RadioOption::new("following", "This and following occurrences")
                                .description("Splits the RRULE with UNTIL and starts a new series."),
                            RadioOption::new("series", "Entire recurring series")
                                .description("Updates the master VEVENT across all dates."),
                        ]),
                    )
                }),
            )}
            {story_card(
                "ToggleGroup (Multiple & Single Selection)",
                "Keyboard-roving toggle chips modeled after GPUI Kit ToggleGroup.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        text(class = "cb-field-label") { {"Multi-select weekdays (BYDAY)"} }
                        ToggleGroup(
                            values = days_bind,
                            selection = ToggleGroupSelection::Multiple,
                            label = "Weekdays".to_owned(),
                            options = Signal::stored_local(vec![
                                ToggleOption::new("MO", "Mon"),
                                ToggleOption::new("TU", "Tue"),
                                ToggleOption::new("WE", "Wed"),
                                ToggleOption::new("TH", "Thu"),
                                ToggleOption::new("FR", "Fri"),
                                ToggleOption::new("SA", "Sat"),
                                ToggleOption::new("SU", "Sun"),
                            ]),
                        )
                        box(class = "cb-readout") {
                            {move || format!("Selected BYDAY: {}", weekdays.get().join(", "))}
                        }
                        text(class = "cb-field-label") { {"Single-select icon chips"} }
                        ToggleGroup(
                            values = align_bind,
                            selection = ToggleGroupSelection::Single,
                            label = "Layout".to_owned(),
                            options = Signal::stored_local(vec![
                                ToggleOption::new("left", "List").icon(IconName::List),
                                ToggleOption::new("grid", "Grid").icon(IconName::Grid2x2),
                                ToggleOption::new("tree", "Tree").icon(IconName::FolderTree),
                            ]),
                        )
                    }
                }),
            )}
        }
    })
}

pub fn render_segmented_control(ctx: StoryCtx) -> AnyView {
    let view_mode = RwSignal::new_local("week".to_owned());

    AnyView::new(view! {
        {story_card(
            "SegmentedControl (Sm & Md with Badges)",
            "Mutually exclusive horizontal control with tabular badge counters.",
            AnyView::new(view! {
                column(class = "cb-col") {
                    SegmentedControl(
                        size = SegmentedSize::Md,
                        value = Signal::derive_local(move || view_mode.get()),
                        options = Signal::stored_local(vec![
                            SegmentedOption::new("month", "Month"),
                            SegmentedOption::new("week", "Week").badge("7"),
                            SegmentedOption::new("day", "Day"),
                            SegmentedOption::new("agenda", "Agenda").badge("12"),
                        ]),
                        label = Signal::stored_local("Calendar view".to_owned()),
                        on_change = UnsyncCallback::new(move |val: String| {
                            view_mode.set(val.clone());
                            ctx.log(format!("SegmentedControl → {val}"));
                        }),
                    )
                    box(class = "cb-readout") {
                        {move || format!("Active segment: {}", view_mode.get())}
                    }
                }
            }),
        )}
    })
}

pub fn render_color_picker(ctx: StoryCtx) -> AnyView {
    let primary_color = RwSignal::new_local(RgbColor::from_u32(0x8B5CF6));
    let swatch_color = RwSignal::new_local(RgbColor::from_u32(0x10B981));

    let picker_bind = Binding::controlled(
        Signal::derive_local(move || primary_color.get()),
        move |rgb: RgbColor| {
            primary_color.set(rgb);
            ctx.log(format!("ColorPicker → {}", rgb.to_hex()));
        },
    );
    let swatch_bind = Binding::controlled(
        Signal::derive_local(move || swatch_color.get()),
        move |rgb: RgbColor| {
            swatch_color.set(rgb);
            ctx.log(format!("ColorSwatchGroup → {}", rgb.to_hex()));
        },
    );

    AnyView::new(view! {
        column(class = "cb-col") {
            {story_card(
                "ColorPicker (WGSL HSV Hue Ring + Rotating SV Triangle + Hex)",
                "Click the color trigger to open the floating GPU color wheel, drag the ring or triangle, or type a hex code.",
                AnyView::new(view! {
                    row(class = "cb-row") {
                        ColorPicker(
                            value = picker_bind,
                            label = Signal::stored_local("Accent color".to_owned()),
                        )
                        box(class = "cb-readout") {
                            {move || {
                                let c = primary_color.get();
                                format!("Hex: {} · RGB({}, {}, {})", c.to_hex(), c.r, c.g, c.b)
                            }}
                        }
                    }
                }),
            )}
            {story_card(
                "ColorSwatchGroup (Preset Strip + Custom Wheel Orb)",
                "Inline preset color strip with an optional rainbow orb button opening the custom wheel.",
                AnyView::new(view! {
                    column(class = "cb-col") {
                        ColorSwatchGroup(
                            value = swatch_bind,
                            allow_custom = true,
                        )
                        box(class = "cb-readout") {
                            {move || format!("Selected swatch: {}", swatch_color.get().to_hex())}
                        }
                    }
                }),
            )}
        }
    })
}
