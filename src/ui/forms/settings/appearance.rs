use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use crate::ui::field::{FieldLabelProps, SearchChoiceFieldProps, SearchOption};
use crate::ui::settings::{
    SettingActionsProps, SettingControlProps, SettingLabelProps, SettingResetProps, SettingRowProps,
};
use crate::{
    app::Gds,
    appearance::{
        icon_theme::{self, IconThemeSummary, Source as IconSource, SourceKind as IconSourceKind},
        theme::{self, Source, SourceKind},
    },
    i18n, t,
};
use zgui::prelude::*;
use zgui::reactive::{
    LocalStorage, Memo, Owner, RenderEffect, RwSignal, Task, UnsyncCallback, on_cleanup_local,
};
use zgui::view::install_stylesheet;
use zgui::{component, css, view};
use zgui_ui::{
    SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SelectValueProps,
};
use zgui_ui_primitives::Binding;

use super::{PERCENTAGE_RANGE, form::Editor, number_setting, reset_button, toggle_setting};
use crate::appearance::typography;

type Entries = Vec<theme::provider::custom::Entry>;

const APPEARANCE_SHEET: &str = "gds-settings-appearance";
const APPEARANCE_CSS: &str = css!(
    r#"
    .gds-settings-appearance {
        display: flex;
        flex-direction: column;
        width: 100%;
        min-width: 0;
    }

    .gds-settings-appearance__sample {
        padding: 16px 0;
        border-bottom: 1px solid var(--gds-border);
        color: var(--gds-muted-foreground);
        font-size: calc(18px * var(--gds-font-scale, 1));
        overflow: hidden;
        text-overflow: ellipsis;
        white-space: nowrap;
    }
    "#
);

fn system_option_disabled(system_available: Option<bool>) -> bool {
    matches!(system_available, Some(false))
}

fn effective_source_kind(
    source: &Source,
    custom_pending: bool,
    system_available: Option<bool>,
) -> SourceKind {
    if custom_pending {
        SourceKind::Custom
    } else {
        match source {
            Source::System if system_available == Some(false) => SourceKind::Builtin,
            other => SourceKind::from(other),
        }
    }
}

#[derive(Clone)]
pub struct Themes {
    system_available: RwSignal<Option<bool>, LocalStorage>,
    catalogue: RwSignal<Result<Entries, String>, LocalStorage>,
    custom_pending: RwSignal<bool, LocalStorage>,
    last_custom_path: RwSignal<Option<PathBuf>, LocalStorage>,
    icon_themes: RwSignal<Vec<IconThemeSummary>, LocalStorage>,
    detected_icon_theme: RwSignal<Option<String>, LocalStorage>,
    icon_custom_pending: RwSignal<bool, LocalStorage>,
    last_custom_icon_theme: RwSignal<Option<String>, LocalStorage>,
    scan_generation: Rc<Cell<u64>>,
    owner: Option<Owner>,
    scope: Rc<RefCell<Option<crate::service::task_manager::Scope>>>,
    delivery_task: Rc<RefCell<Option<Task>>>,
}

impl Themes {
    pub fn new(source: &Source) -> Self {
        let initial_custom = match source {
            Source::Custom(path) if !path.as_os_str().is_empty() => Some(path.clone()),
            _ => None,
        };
        let owner = Owner::current();
        let scope = Rc::new(RefCell::new(
            Gds::try_current().map(|gds| gds.tasks().owner_scope("Theme discovery")),
        ));
        let scan_generation = Rc::new(Cell::new(0u64));
        let delivery_task: Rc<RefCell<Option<Task>>> = Rc::new(RefCell::new(None));
        if owner.is_some() {
            let gen_for_cleanup = Rc::clone(&scan_generation);
            let task_for_cleanup = Rc::clone(&delivery_task);
            on_cleanup_local(move || {
                gen_for_cleanup.set(gen_for_cleanup.get().wrapping_add(1));
                if let Some(task) = task_for_cleanup.borrow_mut().take() {
                    task.cancel();
                }
            });
        }
        Self {
            system_available: RwSignal::new_local(None),
            catalogue: RwSignal::new_local(Ok(Vec::new())),
            custom_pending: RwSignal::new_local(false),
            last_custom_path: RwSignal::new_local(initial_custom),
            icon_themes: RwSignal::new_local(Vec::new()),
            detected_icon_theme: RwSignal::new_local(None),
            icon_custom_pending: RwSignal::new_local(false),
            last_custom_icon_theme: RwSignal::new_local(None),
            scan_generation,
            owner,
            scope,
            delivery_task,
        }
    }

    pub fn refresh(&self) {
        let generation = self.scan_generation.get().wrapping_add(1);
        self.scan_generation.set(generation);
        if let Some(previous) = self.delivery_task.borrow_mut().take() {
            previous.cancel();
        }
        let Some(gds) = Gds::try_current() else {
            return;
        };
        let scope = {
            let existing = self.scope.borrow().clone();
            match existing {
                Some(scope) => scope,
                None => {
                    let created = match &self.owner {
                        Some(owner) => owner.with(|| gds.tasks().owner_scope("Theme discovery")),
                        None => gds.tasks().owner_scope("Theme discovery"),
                    };
                    *self.scope.borrow_mut() = Some(created.clone());
                    created
                }
            }
        };
        let generation_check = Rc::clone(&self.scan_generation);
        let weak_task = Rc::downgrade(&self.delivery_task);
        let available = self.system_available;
        let catalogue = self.catalogue;
        let icon_themes = self.icon_themes;
        let detected_icon = self.detected_icon_theme;
        let desktop = gds.appearance().desktop().snapshot();
        let work = scope.spawn_blocking_named("Discover themes", move || {
            (
                Source::system_available_with_snapshot(desktop.mode(), &desktop),
                theme::provider::custom::catalog(),
                icon_theme::available_themes(),
                icon_theme::detect_system_icon_theme_with_portal(desktop.icon_theme()),
            )
        });
        let deliver = move || {
            gds.tasks().deliver_ui(work, move |result| {
                if generation_check.get() != generation {
                    return;
                }
                if let Some(slot) = weak_task.upgrade() {
                    let _ = slot.borrow_mut().take();
                }
                match result {
                    Ok((system, entries, installed_icons, active_icon_theme)) => {
                        if available.try_with_untracked(|cur| *cur != Some(system)) == Some(true) {
                            let _ = available.try_set(Some(system));
                        }
                        let next = entries.map_err(|error| error.to_string());
                        if catalogue.try_with_untracked(|cur| *cur != next) == Some(true) {
                            let _ = catalogue.try_set(next);
                        }
                        if icon_themes.try_with_untracked(|cur| *cur != installed_icons)
                            == Some(true)
                        {
                            let _ = icon_themes.try_set(installed_icons);
                        }
                        let next_detected =
                            (!active_icon_theme.is_empty()).then_some(active_icon_theme);
                        if detected_icon.try_with_untracked(|cur| *cur != next_detected)
                            == Some(true)
                        {
                            let _ = detected_icon.try_set(next_detected);
                        }
                    }
                    Err(crate::service::task_manager::Error::Closed(_)) => {}
                    Err(error) => {
                        let msg = error.to_string();
                        if catalogue.try_with_untracked(|cur| cur.as_ref().err() != Some(&msg))
                            == Some(true)
                        {
                            let _ = catalogue.try_set(Err(msg));
                        }
                    }
                }
            })
        };
        let task = match &self.owner {
            Some(owner) => owner.with(deliver),
            None => deliver(),
        };
        if self.scan_generation.get() == generation {
            *self.delivery_task.borrow_mut() = Some(task);
        } else {
            task.cancel();
        }
    }

    pub fn normalize_source(&self, source: &mut Source) {
        if self.system_available.try_get_untracked().flatten() == Some(false)
            && *source == Source::System
        {
            *source = Source::Builtin;
        }
    }
}

#[derive(Clone)]
struct SelectOption {
    value: String,
    label_id: &'static str,
    disabled: bool,
}

fn select_option_view(option: SelectOption) -> AnyView {
    let label = i18n::text_untracked(option.label_id);
    let label_id = option.label_id;
    AnyView::new(view! {
        SelectItem(
            value = option.value,
            text = label,
            disabled = option.disabled,
        ) {
            {move || i18n::text(label_id)}
        }
    })
}

fn sync_last_custom<T: PartialEq + Clone + 'static>(
    current_custom: Signal<Option<T>, LocalStorage>,
    last_custom: RwSignal<Option<T>, LocalStorage>,
    pending: RwSignal<bool, LocalStorage>,
) {
    let fx = RenderEffect::new(move |_| {
        if let Some(value) = current_custom.get() {
            if last_custom.with_untracked(|cur| cur.as_ref() != Some(&value)) {
                last_custom.set(Some(value));
            }
            if pending.get_untracked() {
                pending.set(false);
            }
        }
    });
    on_cleanup_local(move || drop(fx));
}

fn select_setting_row(
    label_id: &'static str,
    placeholder_id: &'static str,
    description: Option<AnyView>,
    reset: AnyView,
    value: Signal<String, LocalStorage>,
    options: Signal<Vec<SelectOption>, LocalStorage>,
    on_pick: UnsyncCallback<String>,
) -> AnyView {
    let title_ref = NodeRef::new();

    AnyView::new(view! {
        SettingRow {
            SettingLabel {
                FieldLabel(node_ref = title_ref) {{move || i18n::text(label_id)}}
                {description}
            }
            SettingActions {
                {reset}
                SettingControl {
                    Select(value = Binding::controlled(value, move |key| on_pick.run(key))) {
                        SelectTrigger(
                            labelled_by = Some(title_ref),
                            a11y:label = move || i18n::text(label_id),
                        ) {
                            SelectValue(placeholder = i18n::text_untracked(placeholder_id))
                        }
                        SelectContent {
                            for opt in move || {
                                let _ = Gds::current().i18n().language();
                                options.get()
                            }, key = |opt| (opt.value.clone(), i18n::text_untracked(opt.label_id), opt.disabled) {
                                {select_option_view(opt)}
                            }
                        }
                    }
                }
            }
        }
    })
}

#[allow(clippy::too_many_arguments)]
#[component]
fn SourceSelector(
    label_id: &'static str,
    placeholder_id: &'static str,
    reset_testid: &'static str,
    focus: NodeRef,
    modified: Signal<bool, LocalStorage>,
    on_reset: UnsyncCallback<()>,
    selected_kind: Signal<String, LocalStorage>,
    kind_options: Signal<Vec<SelectOption>, LocalStorage>,
    on_pick_kind: UnsyncCallback<String>,
    show_custom: Signal<bool, LocalStorage>,
    custom_label_id: &'static str,
    custom_placeholder_id: &'static str,
    custom_empty_id: &'static str,
    custom_selected: Signal<String, LocalStorage>,
    custom_options: Signal<Vec<SearchOption>, LocalStorage>,
    on_pick_custom: UnsyncCallback<String>,
    #[prop(optional)] custom_error: Option<Signal<Option<String>, LocalStorage>>,
    #[prop(optional)] description: Option<AnyView>,
    #[prop(optional)] extra_row: Option<AnyView>,
) -> impl IntoView {
    let header = select_setting_row(
        label_id,
        placeholder_id,
        description,
        reset_button(modified, focus, Some(reset_testid), move || {
            on_reset.run(());
        }),
        selected_kind,
        kind_options,
        on_pick_kind,
    );

    let show_custom = Memo::new(move |_| show_custom.get());
    let custom_row = move || {
        if !show_custom.get() {
            return None;
        }
        let picker_title_ref = NodeRef::new();
        Some(
            view! {
                SettingRow {
                    SettingLabel {
                        FieldLabel(node_ref = picker_title_ref) {{move || i18n::text(custom_label_id)}}
                        {custom_error.map(|err_sig| {
                            move || {
                                err_sig.get().map(|message| {
                                    view! {
                                        text(class = "gds-setting-error") {{message}}
                                    }
                                })
                            }
                        })}
                    }
                    SettingActions {
                        SettingReset {}
                        SettingControl {
                            SearchChoiceField(
                                value = Binding::controlled(
                                    custom_selected,
                                    move |key: String| on_pick_custom.run(key),
                                ),
                                options = custom_options,
                                placeholder = Signal::derive_local(move || {
                                    i18n::text(custom_placeholder_id)
                                }),
                                empty_text = Signal::derive_local(move || i18n::text(custom_empty_id)),
                                label = Signal::derive_local(move || i18n::text(custom_label_id)),
                                labelled_by = Some(picker_title_ref),
                            )
                        }
                    }
                }
            }
            .into_view(),
        )
    };

    view! {
        column(class = "gds-settings-appearance") {
            {header}
            {extra_row}
            {custom_row}
        }
    }
}

#[derive(Clone)]
pub struct AppearanceEditor {
    appearance: Binding<theme::Appearance>,
    font: Binding<typography::Preferences>,
    animations: Binding<Option<bool>>,
    icon_theme: Option<Binding<IconSource>>,
    themes: Themes,
    focus: NodeRef,
}

impl AppearanceEditor {
    pub fn new(
        appearance: Binding<theme::Appearance>,
        font: Binding<typography::Preferences>,
        animations: Binding<Option<bool>>,
        themes: Themes,
        focus: NodeRef,
    ) -> Self {
        Self {
            appearance,
            font,
            animations,
            icon_theme: None,
            themes,
            focus,
        }
    }

    #[must_use]
    pub fn with_icon_theme(mut self, icon_theme: Binding<IconSource>) -> Self {
        self.icon_theme = Some(icon_theme);
        self
    }

    fn field<T: Clone + PartialEq + 'static>(
        &self,
        get: fn(&theme::Appearance) -> T,
        set: fn(&mut theme::Appearance, T),
    ) -> Binding<T> {
        let prefs = self.appearance;
        Binding::controlled(
            Signal::derive_local(move || get(&prefs.get().unwrap_or_default())),
            move |value| {
                if let Some(mut current) = prefs.get_untracked() {
                    set(&mut current, value);
                    prefs.write(current);
                }
            },
        )
    }

    fn set_source(&self, source: Source) {
        if let Some(mut appearance) = self.appearance.get_untracked() {
            appearance.source = source;
            self.appearance.write(appearance);
        }
    }

    fn select_row(
        &self,
        label_id: &'static str,
        placeholder_id: &'static str,
        reset: AnyView,
        value: Signal<String, LocalStorage>,
        options: Signal<Vec<SelectOption>, LocalStorage>,
        on_pick: impl Fn(String) + 'static,
    ) -> AnyView {
        select_setting_row(
            label_id,
            placeholder_id,
            None,
            reset,
            value,
            options,
            UnsyncCallback::new(on_pick),
        )
    }

    fn theme_source(&self) -> AnyView {
        let preferences = self.appearance;
        let themes = self.themes.clone();
        let available_sig = themes.system_available;
        let pending = themes.custom_pending;
        let last_custom = themes.last_custom_path;
        let catalogue_sig = themes.catalogue;

        sync_last_custom(
            Signal::derive_local(move || match preferences.get().map(|p| p.source) {
                Some(Source::Custom(path)) if !path.as_os_str().is_empty() => Some(path),
                _ => None,
            }),
            last_custom,
            pending,
        );

        // Resolve disabled state inside the `SelectContent` `for` loop so each `SelectItem` holds
        // a static stored bool rather than a derived signal read by `Listbox`'s event handlers.
        let kind_options = Signal::derive_local(move || {
            vec![
                SelectOption {
                    value: source_kind_key(SourceKind::System).to_owned(),
                    label_id: "theme-system",
                    disabled: system_option_disabled(available_sig.get()),
                },
                SelectOption {
                    value: source_kind_key(SourceKind::Builtin).to_owned(),
                    label_id: "theme-builtin",
                    disabled: false,
                },
                SelectOption {
                    value: source_kind_key(SourceKind::Custom).to_owned(),
                    label_id: "theme-custom",
                    disabled: false,
                },
            ]
        });

        let active_kind = Signal::derive_local(move || {
            let source = preferences.get().unwrap_or_default().source;
            effective_source_kind(&source, pending.get(), available_sig.get())
        });
        let selected_kind =
            Signal::derive_local(move || source_kind_key(active_kind.get()).to_owned());
        let is_builtin = Memo::new(move |_| active_kind.get() == SourceKind::Builtin);
        let is_custom = Signal::derive_local(move || active_kind.get() == SourceKind::Custom);

        let modified = Signal::derive_local(move || {
            pending.get() || preferences.get().unwrap_or_default().source != Source::default()
        });

        let reset_view = self.clone();
        let on_reset = UnsyncCallback::new(move |()| {
            pending.set(false);
            reset_view.set_source(Source::default());
        });

        let apply_view = self.clone();
        let on_pick_kind = UnsyncCallback::new(move |key: String| match parse_source_kind(&key) {
            SourceKind::System => {
                pending.set(false);
                apply_view.set_source(Source::System);
            }
            SourceKind::Builtin => {
                pending.set(false);
                apply_view.set_source(Source::Builtin);
            }
            SourceKind::Custom => {
                if let Some(path) = last_custom.get_untracked() {
                    pending.set(false);
                    apply_view.set_source(Source::Custom(path));
                } else {
                    pending.set(true);
                }
            }
        });

        let custom_selected = Signal::derive_local(move || {
            let source = preferences.get().unwrap_or_default().source;
            catalogue_sig.with(|catalogue| custom_theme_selected_key(&source, catalogue))
        });
        let custom_options = Signal::derive_local(move || {
            let locale = Gds::current().i18n().language().locale();
            let source = preferences.get().unwrap_or_default().source;
            catalogue_sig.with(|catalogue| custom_theme_options(&source, catalogue, locale))
        });
        let custom_error = Signal::derive_local(move || {
            catalogue_sig.with(|entries| entries.as_ref().err().cloned())
        });

        let custom_view = self.clone();
        let on_pick_custom = UnsyncCallback::new(move |key: String| {
            let current_source = preferences.get_untracked().unwrap_or_default().source;
            let chosen = catalogue_sig.with_untracked(|catalogue| {
                resolve_custom_theme_key(&key, &current_source, catalogue)
            });
            if let Some(chosen) = chosen {
                last_custom.set(Some(chosen.clone()));
                pending.set(false);
                custom_view.set_source(Source::Custom(chosen));
            }
        });

        let builtin_view = self.clone();
        let extra_row = AnyView::new(move || {
            if !is_builtin.get() {
                return AnyView::new(());
            }
            let builtin_options = theme::BuiltinTheme::ALL
                .into_iter()
                .map(|entry| SelectOption {
                    value: serde_json::to_string(&entry).unwrap_or_default(),
                    label_id: entry.label_id(),
                    disabled: false,
                })
                .collect();
            builtin_view.palette_choice(
                "theme-builtin-selection",
                |p| p.builtin,
                |p, v| p.builtin = v,
                builtin_options,
            )
        });

        AnyView::new(view! {
            SourceSelector(
                label_id = "theme-source",
                placeholder_id = "theme-custom",
                reset_testid = "theme-source-reset",
                focus = self.focus,
                modified = modified,
                on_reset = on_reset,
                selected_kind = selected_kind,
                kind_options = kind_options,
                on_pick_kind = on_pick_kind,
                show_custom = is_custom,
                custom_label_id = "theme-custom-selection",
                custom_placeholder_id = "theme-search",
                custom_empty_id = "form-no-matches",
                custom_selected = custom_selected,
                custom_options = custom_options,
                on_pick_custom = on_pick_custom,
                custom_error = custom_error,
                extra_row = extra_row,
            )
        })
    }

    fn palette_choice<T>(
        &self,
        label_id: &'static str,
        get: fn(&theme::Appearance) -> T,
        set: fn(&mut theme::Appearance, T),
        options: Vec<SelectOption>,
    ) -> AnyView
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Clone + PartialEq + 'static,
    {
        let value = self.field(get, set);
        let default = get(&theme::Appearance::default());
        let modified = Signal::derive_local(move || {
            value
                .get()
                .is_some_and(|v| v != get(&theme::Appearance::default()))
        });
        self.select_row(
            label_id,
            label_id,
            reset_button(modified, self.focus, None, move || {
                value.write(default.clone())
            }),
            Signal::derive_local(move || serde_json::to_string(&value.get()).unwrap_or_default()),
            Signal::stored_local(options),
            move |raw| {
                if let Ok(parsed) = serde_json::from_str::<T>(&raw) {
                    value.write(parsed);
                }
            },
        )
    }

    fn icon_theme_section(&self, icon_binding: Binding<IconSource>) -> AnyView {
        let themes = self.themes.clone();
        let pending = themes.icon_custom_pending;
        let last_custom = themes.last_custom_icon_theme;
        let detected = themes.detected_icon_theme;
        let installed = themes.icon_themes;

        sync_last_custom(
            Signal::derive_local(move || match icon_binding.get() {
                Some(IconSource::Custom(id)) if !id.trim().is_empty() => Some(id),
                _ => None,
            }),
            last_custom,
            pending,
        );

        let active_kind = Signal::derive_local(move || {
            if pending.get() {
                IconSourceKind::Custom
            } else {
                icon_binding.get().unwrap_or_default().kind()
            }
        });
        let selected_kind =
            Signal::derive_local(move || icon_source_kind_key(active_kind.get()).to_owned());
        let is_custom = Signal::derive_local(move || active_kind.get() == IconSourceKind::Custom);
        let kind_options = Signal::stored_local(vec![
            SelectOption {
                value: icon_source_kind_key(IconSourceKind::Lucide).to_owned(),
                label_id: "icon-theme-lucide",
                disabled: false,
            },
            SelectOption {
                value: icon_source_kind_key(IconSourceKind::System).to_owned(),
                label_id: "icon-theme-system",
                disabled: false,
            },
            SelectOption {
                value: icon_source_kind_key(IconSourceKind::Custom).to_owned(),
                label_id: "icon-theme-custom",
                disabled: false,
            },
        ]);

        let modified = Signal::derive_local(move || {
            pending.get() || icon_binding.get().unwrap_or_default() != IconSource::default()
        });
        let on_reset = UnsyncCallback::new(move |()| {
            pending.set(false);
            icon_binding.write(IconSource::default());
        });
        let on_pick_kind =
            UnsyncCallback::new(move |key: String| match parse_icon_source_kind(&key) {
                IconSourceKind::System => {
                    pending.set(false);
                    icon_binding.write(IconSource::System);
                }
                IconSourceKind::Lucide => {
                    pending.set(false);
                    icon_binding.write(IconSource::Lucide);
                }
                IconSourceKind::Custom => {
                    if let Some(id) = last_custom.get_untracked() {
                        pending.set(false);
                        icon_binding.write(IconSource::Custom(id));
                    } else {
                        pending.set(true);
                    }
                }
            });

        let description = AnyView::new(move || match active_kind.get() {
            IconSourceKind::System => detected.get().map(|name| {
                view! {
                    text(class = "gds-setting-description") {
                        {t!("icon-theme-following", name = name)}
                    }
                }
            }),
            IconSourceKind::Lucide => Some(view! {
                text(class = "gds-setting-description") {
                    {i18n::text("icon-theme-lucide-help")}
                }
            }),
            IconSourceKind::Custom => None,
        });

        let custom_selected = Signal::derive_local(move || match icon_binding.get() {
            Some(IconSource::Custom(id)) => id,
            _ => String::new(),
        });
        let custom_options = Signal::derive_local(move || {
            let mut items: Vec<SearchOption> = installed.with(|list| {
                list.iter()
                    .map(|entry| {
                        let label = if entry.display_name.eq_ignore_ascii_case(&entry.id) {
                            entry.display_name.clone()
                        } else {
                            format!("{} ({})", entry.display_name, entry.id)
                        };
                        SearchOption::new(entry.id.clone(), label)
                    })
                    .collect()
            });
            let current_id = custom_selected.get();
            if !current_id.is_empty() && !items.iter().any(|item| item.value == current_id) {
                items.push(SearchOption::new(current_id.clone(), current_id));
            }
            items
        });
        let on_pick_custom = UnsyncCallback::new(move |chosen: String| {
            let trimmed = chosen.trim().to_owned();
            if !trimmed.is_empty() {
                last_custom.set(Some(trimmed.clone()));
                pending.set(false);
                icon_binding.write(IconSource::Custom(trimmed));
            }
        });

        AnyView::new(view! {
            SourceSelector(
                label_id = "icon-theme-source",
                placeholder_id = "icon-theme-lucide",
                reset_testid = "icon-theme-reset",
                focus = self.focus,
                modified = modified,
                on_reset = on_reset,
                selected_kind = selected_kind,
                kind_options = kind_options,
                on_pick_kind = on_pick_kind,
                show_custom = is_custom,
                custom_label_id = "icon-theme-selection",
                custom_placeholder_id = "icon-theme-search",
                custom_empty_id = "icon-theme-none-installed",
                custom_selected = custom_selected,
                custom_options = custom_options,
                on_pick_custom = on_pick_custom,
                description = description,
            )
        })
    }

    pub fn view(&self) -> AnyView {
        install_stylesheet(APPEARANCE_SHEET, APPEARANCE_CSS);
        let mode_options = vec![
            SelectOption {
                value: serde_json::to_string(&theme::ModePreference::System).unwrap_or_default(),
                label_id: "theme-mode-system",
                disabled: false,
            },
            SelectOption {
                value: serde_json::to_string(&theme::ModePreference::Light).unwrap_or_default(),
                label_id: "theme-light",
                disabled: false,
            },
            SelectOption {
                value: serde_json::to_string(&theme::ModePreference::Dark).unwrap_or_default(),
                label_id: "theme-dark",
                disabled: false,
            },
        ];
        let defaults = theme::Appearance::default();
        let font = Editor::new(self.font).reset_focus(self.focus).view();
        let animations = self.animations;
        let motion = Binding::controlled(
            Signal::derive_local(move || animations.get().flatten().unwrap_or(true)),
            move |v| animations.write(Some(v)),
        );
        let opacity = |label,
                       get: fn(&theme::Appearance) -> f32,
                       set: fn(&mut theme::Appearance, f32)| {
            let fraction = self.field(get, set);
            let percent = Binding::controlled(
                Signal::derive_local(move || {
                    f64::from(PERCENTAGE_RANGE.quantize(fraction.get().unwrap_or_default() * 100.0))
                }),
                move |v: f64| fraction.write(PERCENTAGE_RANGE.quantize(v as f32) / 100.0),
            );
            number_setting(
                label,
                None,
                percent,
                PERCENTAGE_RANGE,
                "%",
                f64::from(PERCENTAGE_RANGE.quantize(get(&defaults) * 100.0)),
                self.focus,
            )
        };
        let icon_theme_view = self
            .icon_theme
            .map(|binding| self.icon_theme_section(binding));
        AnyView::new(view! {
            column(class = "gds-settings-appearance") {
                {self.theme_source()}
                {self.palette_choice("theme-mode", |p| p.mode, |p,v| p.mode=v, mode_options)}
                {icon_theme_view}
                {toggle_setting("appearance-rounded-corners", None,
                    self.field(|p|p.rounded_corners, |p,v|p.rounded_corners=v), defaults.rounded_corners, self.focus)}
                {super::toggle_with_reset("appearance-animations", Some("appearance-animations-help"), motion, true, self.focus, move || animations.write(None))}
                {opacity("theme-opacity", |p| p.content_opacity, |p,v| p.content_opacity=v)}
                {opacity("sidebar-opacity", |p| p.sidebar_opacity, |p,v| p.sidebar_opacity=v)}
                {font}
                text(class = "gds-settings-appearance__sample") {{move || i18n::text("font-sample")}}
            }
        })
    }
}

const CURRENT_CUSTOM_OPTION_KEY: &str = "current";

fn catalog_option_key(index: usize) -> String {
    format!("catalog:{index}")
}

fn custom_theme_selected_key(
    source: &Source,
    catalogue: &Result<Vec<theme::provider::custom::Entry>, String>,
) -> String {
    let Source::Custom(active) = source else {
        return String::new();
    };
    if let Ok(entries) = catalogue
        && let Some(index) = entries.iter().position(|entry| entry.path == *active)
    {
        return catalog_option_key(index);
    }
    if active.as_os_str().is_empty() {
        String::new()
    } else {
        CURRENT_CUSTOM_OPTION_KEY.to_owned()
    }
}

fn custom_theme_options(
    source: &Source,
    catalogue: &Result<Vec<theme::provider::custom::Entry>, String>,
    locale: &str,
) -> Vec<SearchOption> {
    let mut items = Vec::new();
    let mut active_in_catalogue = false;
    if let Ok(entries) = catalogue {
        for (index, entry) in entries.iter().enumerate() {
            if matches!(source, Source::Custom(active) if *active == entry.path) {
                active_in_catalogue = true;
            }
            let name = entry.metadata.display_name(locale).to_owned();
            items.push(
                SearchOption::new(catalog_option_key(index), name)
                    .with_keywords([entry.path.display().to_string()]),
            );
        }
    }
    if let Source::Custom(active) = source
        && !active.as_os_str().is_empty()
        && !active_in_catalogue
    {
        items.push(SearchOption::new(
            CURRENT_CUSTOM_OPTION_KEY,
            active.display().to_string(),
        ));
    }
    items
}

fn resolve_custom_theme_key(
    key: &str,
    current_source: &Source,
    catalogue: &Result<Vec<theme::provider::custom::Entry>, String>,
) -> Option<PathBuf> {
    if key == CURRENT_CUSTOM_OPTION_KEY {
        return match current_source {
            Source::Custom(path) if !path.as_os_str().is_empty() => Some(path.clone()),
            _ => None,
        };
    }
    let index: usize = key.strip_prefix("catalog:")?.parse().ok()?;
    catalogue
        .as_ref()
        .ok()?
        .get(index)
        .map(|entry| entry.path.clone())
}

fn icon_source_kind_key(kind: IconSourceKind) -> &'static str {
    match kind {
        IconSourceKind::System => "system",
        IconSourceKind::Lucide => "lucide",
        IconSourceKind::Custom => "custom",
    }
}

fn parse_icon_source_kind(key: &str) -> IconSourceKind {
    match key {
        "system" => IconSourceKind::System,
        "custom" => IconSourceKind::Custom,
        _ => IconSourceKind::Lucide,
    }
}

fn source_kind_key(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::System => "system",
        SourceKind::Builtin => "builtin",
        SourceKind::Custom => "custom",
    }
}

fn parse_source_kind(key: &str) -> SourceKind {
    match key {
        "system" => SourceKind::System,
        "custom" => SourceKind::Custom,
        _ => SourceKind::Builtin,
    }
}

#[cfg(test)]
mod tests;
