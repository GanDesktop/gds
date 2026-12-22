//! Interactive GDS UI Component Browser modeled after GPUI Kit's Story Gallery.
//!
//! Run with:
//! `nix develop --impure --expr 'import ./shell.nix' --command cargo run --example component-browser --features ui`

mod catalog;
mod stories;

use std::process::ExitCode;
use std::rc::Rc;

use anyhow::Context as _;
use gds::{
    app::{
        Gds, ProcessResources,
        bootstrap::{self, Application, EventLoopConfig, UiBootstrap},
    },
    appearance::{
        theme::{Appearance, BuiltinTheme, ModePreference, Source},
        typography,
    },
    i18n::{Catalog, Language},
    service::logs,
    ui::{
        CommandPaletteProps, EmptyStateProps, FrameFooterProps, FrameProps, FrameToolbarProps,
        FrameWorkspaceProps, IconButtonProps, IconName, IconProps, KbdGroupProps, KbdProps,
        NavItemProps, SegmentedControlProps, SegmentedOption, SegmentedSize, SelectFieldProps,
        SelectOption, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
        keytips::KeytipHostProps,
        notifications::NotificationHostProps,
        window::workspace_options,
    },
};
use zgui::{
    include_css,
    prelude::*,
    reactive::UnsyncCallback,
    view,
    view::{Scoped, install_stylesheet},
    vocab::{Key, Role},
};
use zgui_ui_primitives::Binding;

use catalog::{
    STORIES, StoryCategory, StoryId, find_by_slug, matches_query, meta_of, palette_items_for,
};
use stories::{StoryCtx, render_story};

const APP_ID: &str = "io.github.GanDesktop.GdsComponentBrowser";
const SHEET: &str = "gds-component-browser";
const CSS: &str = include_css!("browser.css");
const SIDEBAR_WIDTH: f32 = 248.0;

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("component-browser: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> anyhow::Result<()> {
    let logs = logs::Session::start("warn,gds=info", false)?;
    let process = Rc::new(
        ProcessResources::new(false, logs.store())
            .context("Start Component Browser task supervisor")?,
    );
    let desktop = process.desktop_appearance.clone();
    process
        .supervisor
        .block_on_named("Prime desktop appearance", desktop.prime())?;
    let catalog = Catalog::new(Language::detect(), &[])?;

    process.run_scoped(|process| {
        let app = BrowserApp {
            process: process.clone(),
            catalog,
        };
        bootstrap::enter(app)
    })
}

struct BrowserApp {
    process: Rc<ProcessResources>,
    catalog: Catalog,
}

impl Application for BrowserApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(APP_ID)
    }

    fn process(&self) -> &ProcessResources {
        &self.process
    }

    fn mount(self, gds: &Gds) -> anyhow::Result<()> {
        let mut appearance = Appearance {
            source: Source::Builtin,
            builtin: BuiltinTheme::Bamboo,
            mode: ModePreference::System,
            ..Appearance::default()
        };
        let font = typography::Preferences::default();

        bootstrap::setup_ui(
            gds,
            UiBootstrap {
                catalog: self.catalog,
                logs: None,
                settings_load_error: None,
                appearance: &mut appearance,
                font: &font,
                animations_enabled: Some(true),
            },
        )?;

        let windows = use_windows();
        let options = workspace_options("GDS Component Browser", Some(APP_ID));
        windows.open(options, move || mount_window(appearance.clone()));
        Ok(())
    }
}

fn theme_key(theme: BuiltinTheme) -> &'static str {
    match theme {
        BuiltinTheme::Bamboo => "bamboo",
        BuiltinTheme::Retro => "retro",
        BuiltinTheme::Neon => "neon",
        BuiltinTheme::Macaron => "macaron",
        BuiltinTheme::HighContrast => "high_contrast",
        BuiltinTheme::Aero => "aero",
    }
}

fn theme_label(theme: BuiltinTheme) -> &'static str {
    match theme {
        BuiltinTheme::Bamboo => "Bamboo",
        BuiltinTheme::Retro => "Retro",
        BuiltinTheme::Neon => "Neon",
        BuiltinTheme::Macaron => "Macaron",
        BuiltinTheme::HighContrast => "High Contrast",
        BuiltinTheme::Aero => "Aero",
    }
}

fn theme_from_key(key: &str) -> BuiltinTheme {
    match key {
        "retro" => BuiltinTheme::Retro,
        "neon" => BuiltinTheme::Neon,
        "macaron" => BuiltinTheme::Macaron,
        "high_contrast" => BuiltinTheme::HighContrast,
        "aero" => BuiltinTheme::Aero,
        _ => BuiltinTheme::Bamboo,
    }
}

fn mode_key(mode: ModePreference) -> &'static str {
    match mode {
        ModePreference::Light => "light",
        ModePreference::Dark => "dark",
        ModePreference::System => "system",
    }
}

fn mode_from_key(key: &str) -> ModePreference {
    match key {
        "light" => ModePreference::Light,
        "dark" => ModePreference::Dark,
        _ => ModePreference::System,
    }
}

fn apply_live_appearance(appearance: RwSignal<Appearance, LocalStorage>, ctx: StoryCtx) {
    let snap = appearance.get_untracked();
    if let Err(err) = Gds::current().appearance().theme().apply(&snap) {
        ctx.log(format!("Theme apply error: {err}"));
    } else {
        ctx.log(format!(
            "Theme → {} ({})",
            theme_label(snap.builtin),
            mode_key(snap.mode)
        ));
    }
}

#[allow(clippy::too_many_lines)]
fn mount_window(initial_appearance: Appearance) -> AnyView {
    install_stylesheet(SHEET, CSS);

    let active_story = RwSignal::new_local(StoryId::Welcome);
    let sidebar_open = RwSignal::new_local(true);
    let sidebar_filter = RwSignal::new_local(String::new());
    let palette_open = RwSignal::new_local(false);
    let palette_gen = RwSignal::new_local(0_u64);
    let palette_query = RwSignal::new_local(String::new());
    let status_log = RwSignal::new_local(format!(
        "Ready — {} component stories · Press Ctrl+K to search",
        STORIES.len()
    ));
    let appearance = RwSignal::new_local(initial_appearance);

    let ctx = StoryCtx {
        active_story,
        palette_open,
        palette_gen,
        status_log,
    };

    let sidebar_width = Signal::derive_local(move || {
        if sidebar_open.get() {
            SIDEBAR_WIDTH
        } else {
            0.0
        }
    });

    let filter_bind = Binding::controlled(
        Signal::derive_local(move || sidebar_filter.get()),
        move |v: String| sidebar_filter.set(v),
    );
    let theme_bind = Binding::controlled(
        Signal::derive_local(move || theme_key(appearance.with(|a| a.builtin)).to_owned()),
        move |val: String| {
            let next = theme_from_key(&val);
            appearance.update(|a| {
                a.source = Source::Builtin;
                a.builtin = next;
            });
            apply_live_appearance(appearance, ctx);
        },
    );
    let mode_value = Signal::derive_local(move || mode_key(appearance.with(|a| a.mode)).to_owned());

    let theme_options = Signal::stored_local(
        BuiltinTheme::ALL
            .iter()
            .map(|&t| SelectOption::new(theme_key(t), theme_label(t)))
            .collect::<Vec<_>>(),
    );
    let mode_options = Signal::stored_local(vec![
        SegmentedOption::new("light", "Light"),
        SegmentedOption::new("dark", "Dark"),
        SegmentedOption::new("system", "Auto"),
    ]);

    let palette_open_bind = Binding::controlled(
        Signal::derive_local(move || palette_open.get()),
        move |next: bool| palette_open.set(next),
    );
    let palette_query_bind = Binding::controlled(
        Signal::derive_local(move || palette_query.get()),
        move |next: String| palette_query.set(next),
    );
    let palette_items = Signal::derive_local(move || palette_items_for(&palette_query.get()));

    let toolbar_menu = AnyView::new(view! {
        row(class = "cb-toolbar-lead") {
            IconButton(
                icon = IconName::PanelLeft,
                size = ButtonSize::IconSm,
                label = "Toggle Sidebar".to_owned(),
                toggled = Signal::derive_local(move || sidebar_open.get()),
                on:click = move |_| sidebar_open.update(|o| *o = !*o),
            )
            text(class = "cb-toolbar-title") {
                {move || meta_of(active_story.get()).title}
            }
        }
    });

    let toolbar_controls = AnyView::new(view! {
        row(class = "cb-toolbar-actions") {
            Button(
                variant = ButtonVariant::Outline,
                size = ButtonSize::Sm,
                icon = IconName::Search,
                on:click = move |_| ctx.open_palette(),
            ) {
                text { {"Jump…"} }
                KbdGroup {
                    Kbd { {"Ctrl"} }
                    Kbd { {"K"} }
                }
            }
            box(class = "cb-theme-select") {
                SelectField(
                    value = theme_bind,
                    compact = true,
                    options = theme_options,
                    label = "Theme".to_owned(),
                )
            }
            SegmentedControl(
                size = SegmentedSize::Sm,
                value = mode_value,
                options = mode_options,
                label = Signal::stored_local("Color Mode".to_owned()),
                on_change = UnsyncCallback::new(move |val: String| {
                    appearance.update(|a| a.mode = mode_from_key(&val));
                    apply_live_appearance(appearance, ctx);
                }),
            )
        }
    });

    let sidebar_slot = AnyView::new(view! {
        column(class = "cb-sidebar") {
            InputField(
                class = "cb-sidebar__search",
                value = filter_bind,
                compact = true,
                clearable = true,
                leading_icon = IconName::Search,
                placeholder = Signal::stored_local("Filter components…".to_owned()),
                label = Signal::stored_local("Filter components".to_owned()),
                on_clear = UnsyncCallback::new(move |()| sidebar_filter.set(String::new())),
            )
            scroll(class = "cb-sidebar__scroll") {
                column(class = "cb-sidebar__groups") {
                    {move || {
                        let q = sidebar_filter.get();
                        let current = active_story.get();
                        let mut sections = Vec::new();
                        for category in StoryCategory::ALL {
                            let items: Vec<_> = STORIES
                                .iter()
                                .filter(|m| m.category == category && matches_query(m, &q))
                                .collect();
                            if items.is_empty() {
                                continue;
                            }
                            let rows: Vec<AnyView> = items
                                .into_iter()
                                .map(|meta| {
                                    let id = meta.id;
                                    let is_selected = id == current;
                                    AnyView::new(view! {
                                        NavItem(
                                            selected = Signal::stored_local(is_selected),
                                            icon = AnyView::new(view! {
                                                Icon(name = meta.icon, size = 15.0)
                                            }),
                                            label = AnyView::new(view! {
                                                text { {meta.title} }
                                            }),
                                            on_click = UnsyncCallback::new(move |()| ctx.navigate(id)),
                                        )
                                    })
                                })
                                .collect();
                            sections.push(AnyView::new(view! {
                                column(class = "cb-sidebar__group") {
                                    text(class = "cb-sidebar__group-label") {
                                        {category.title()}
                                    }
                                    {rows}
                                }
                            }));
                        }
                        if sections.is_empty() {
                            return vec![AnyView::new(view! {
                                EmptyState(
                                    icon = IconName::Search,
                                    description = Signal::stored_local("No matching components.".to_owned()),
                                    compact = true,
                                )
                            })];
                        }
                        sections
                    }}
                }
            }
        }
    });

    let sidebar_footer = AnyView::new(view! {
        row(class = "cb-row") {
            Tag(tone = TagTone::Primary, size = TagSize::Xs) { {"gds::ui"} }
            text(class = "cb-footer-text") { {format!("{} stories", STORIES.len())} }
        }
    });

    let footer_status = AnyView::new(view! {
        text(class = "cb-footer-text", a11y:role = Role::Status) {
            {move || status_log.get()}
        }
    });

    AnyView::new(view! {
        box(class = "cb-shell") {
            KeytipHost {
                NotificationHost {
                    Frame(sidebar_width = sidebar_width) {
                        column(
                            class = "cb-window",
                            tabindex = Focus::Programmatic,
                            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                                if ev.modifiers.control()
                                    && matches!(&ev.key, Key::Character(c) if c.eq_ignore_ascii_case("k"))
                                {
                                    ev.prevent_default();
                                    ev.stop_propagation();
                                    if palette_open.get_untracked() {
                                        palette_open.set(false);
                                    } else {
                                        ctx.open_palette();
                                    }
                                }
                            },
                        ) {
                            FrameToolbar(menu = toolbar_menu, controls = toolbar_controls)
                            FrameWorkspace(sidebar = sidebar_slot) {
                                scroll(class = "cb-stage-scroll") {
                                    for story_id in move || [active_story.get()], key = |id: &StoryId| *id {
                                        {Scoped::new(move || render_story(story_id, ctx))}
                                    }
                                }
                            }
                            FrameFooter(sidebar_status = sidebar_footer, status = footer_status)
                        }
                    }
                    CommandPalette(
                        open = palette_open_bind,
                        generation = Signal::derive_local(move || palette_gen.get()),
                        title = Signal::stored_local("Component Palette".to_owned()),
                        description = Signal::stored_local(
                            "Search GDS UI primitives, controls, forms, fields, and feedback overlays.".to_owned(),
                        ),
                        placeholder = Signal::stored_local("Type a component name (e.g. tabs, color, popover)…".to_owned()),
                        empty_text = Signal::stored_local("No matching component stories.".to_owned()),
                        footer_hint = Signal::stored_local("↑↓ Navigate · Enter Open · Esc Close".to_owned()),
                        query = palette_query_bind,
                        items = palette_items,
                        on_select = UnsyncCallback::new(move |slug: String| {
                            if let Some(id) = find_by_slug(&slug) {
                                ctx.navigate(id);
                            }
                            palette_open.set(false);
                        }),
                    )
                }
            }
        }
    })
}
