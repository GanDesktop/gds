//! Directory filter input, continuous search scope bar, alert strip, and micro-tier controls.

use gds::i18n;
use gds::ui::button::{ButtonSize, IconButtonProps};
use gds::ui::field::InputFieldProps;
use gds::ui::interaction::keytips::{self, HintPlacement};
use gds::ui::page::PageNoticeProps;
use gds::ui::segmented::{SegmentedControlProps, SegmentedOption, SegmentedSize};
use gds::ui::window::{HeightTier, WidthTier};
use gds::ui::{
    BannerTone, IconName, IconProps, InlineBannerProps, SeparatorOrientation, SeparatorProps,
    SpinnerProps,
};
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, on_cleanup_local};
use zgui::view::{events, install_stylesheet as install_sheet};
use zgui::vocab::{PointerButton, Role};
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

use super::{Chrome, install_chrome_stylesheets, node_contains_focus, track_language};
use crate::pages::workspace::{
    navigation::Navigator,
    projection::{Geometry, Rows, UiState},
    shell::collections::Collections,
    state::{
        context::{FilterFocusMode, local_memo},
        model::SearchStatus,
    },
};
use crate::shared::ui::actions::Command;

const FILTER_SHEET: &str = "gds-files-chrome-filter";
const COMPACT_SCOPE_BAR_WIDTH: f32 = 480.0;

const FILTER_CSS: &str = include_css!("filter.css");

pub(super) fn install_stylesheet() {
    install_sheet(FILTER_SHEET, FILTER_CSS);
}

fn prevent_focus_steal(ev: &mut EventCx<'_, events::PointerDown>) {
    if ev.button == Some(PointerButton::Primary) {
        ev.prevent_default();
    }
}

fn format_scope_badge(count: usize) -> String {
    if count > 999 {
        "999+".to_owned()
    } else {
        count.to_string()
    }
}

impl Chrome<'_> {
    pub(in crate::pages::workspace) fn folder_filter(&self) -> AnyView {
        install_chrome_stylesheets();
        let filter_sig = self.0.inputs().filter;
        let recursive_sig = self.0.inputs().recursive_search;
        let filter_focused = self.0.inputs().filter_focused;
        let filter_node = self.0.focus().filter;
        let scope_bar_node = self.0.focus().scope_bar;
        let focus_req = self.0.inputs().filter_focus_request;
        let available_ctx = self.0.clone();
        let change_ctx = self.0.clone();
        let wrap_ref = NodeRef::new();

        let visible = local_memo(move || UiState(&available_ctx).filter_available());
        let placeholder = Signal::derive_local(move || {
            track_language();
            if recursive_sig.get() {
                i18n::text("search-placeholder")
            } else {
                i18n::text("filter-placeholder")
            }
        });
        let label = Signal::derive_local(move || {
            track_language();
            if recursive_sig.get() {
                i18n::text("recursive-search")
            } else {
                i18n::text("filter")
            }
        });
        let leading_icon = Signal::derive_local(move || {
            if recursive_sig.get() {
                IconName::Search
            } else {
                IconName::ListFilter
            }
        });
        keytips::stage_shortcut(
            wrap_ref,
            Command::Filter.shortcut(),
            HintPlacement::Trailing,
            visible,
        );

        AnyView::new(view! {
            Show(when = move || visible.get()) {
                row(node_ref = wrap_ref, class = "gds-files-filter-wrap") {
                    {{
                        attach_filter_focus_effect(filter_node, filter_sig, focus_req);
                        let change_c = change_ctx.clone();
                        let leading = AnyView::new(view! {
                            Icon(name = leading_icon, size = 16.0)
                        });
                        view! {
                            InputField(
                                node_ref = filter_node,
                                value = Binding::from(filter_sig),
                                placeholder = placeholder,
                                label = label,
                                leading = Some(leading),
                                clearable = true,
                                compact = true,
                                class = "gds-files-filter-field",
                                on_change = UnsyncCallback::new(move |value: String| {
                                    Navigator(&change_c).filter(value);
                                }),
                                on:focus_in = move |_| {
                                    filter_focused.set(true);
                                },
                                on:focus_out = move |_| {
                                    if !node_contains_focus(filter_node)
                                        && !node_contains_focus(scope_bar_node)
                                    {
                                        filter_focused.set(false);
                                    }
                                },
                            )
                        }
                    }}
                }
            }
        })
    }

    /// Continuous scope switcher bar mounted directly above the file list/tree on local folders.
    ///
    /// Appears while the filter input (or scope bar) holds focus, while a query is non-empty, or
    /// while recursive subfolder search is active. Houses the icon+count `Folder`/`FolderTree`
    /// scope switcher, inline scanning progress/stop, tree expand/collapse icon buttons, and the
    /// unified close button.
    pub(in crate::pages::workspace) fn search_scope_bar(&self) -> AnyView {
        install_chrome_stylesheets();
        let ctx = self.0.clone();
        let filter_sig = self.0.inputs().filter;
        let recursive_sig = self.0.inputs().recursive_search;
        let filter_focused = self.0.inputs().filter_focused;
        let footer_open = self.0.inputs().footer_filter_open;
        let filter_node = self.0.focus().filter;
        let scope_bar_node = self.0.focus().scope_bar;

        let avail_ctx = self.0.clone();
        let visible = local_memo(move || {
            UiState(&avail_ctx).recursive_search_available()
                && (filter_focused.get()
                    || !filter_sig.get().is_empty()
                    || recursive_sig.get()
                    || footer_open.get())
        });

        let compact_ctx = self.0.clone();
        let compact = local_memo(move || {
            let geom = Geometry(&compact_ctx);
            geom.width_tier() == WidthTier::Micro
                || compact_ctx.chrome().content_width.get() < COMPACT_SCOPE_BAR_WIDTH
        });
        let micro_height_ctx = self.0.clone();
        let micro_height =
            local_memo(move || Geometry(&micro_height_ctx).height_tier() == HeightTier::Micro);

        let scope_value = Signal::derive_local(move || {
            if recursive_sig.get() {
                "recursive".to_owned()
            } else {
                "current".to_owned()
            }
        });

        let stats_ctx = self.0.clone();
        let search_meta = local_memo(move || {
            let query = filter_sig.get();
            let current_count = Rows(&stats_ctx).current_folder_filtered_count();
            let (
                is_recursive,
                is_searching,
                scanned,
                matched,
                has_foldable,
                any_collapsed,
                all_collapsed,
            ) = stats_ctx.read(|state| {
                let tab = state.tab();
                let root = tab.navigation.path();
                let cached_matched = root.and_then(|dir| {
                    tab.search
                        .as_ref()
                        .and_then(|session| session.count_for(dir, &query))
                });
                let Some(session) = tab.active_search() else {
                    return (false, false, 0, cached_matched, false, false, false);
                };
                let active_query = session.has_active_query();
                let searching = active_query && session.status == SearchStatus::Searching;
                let matched = active_query
                    .then_some(session.matched_count)
                    .or(cached_matched);
                (
                    true,
                    searching,
                    session.stats.scanned,
                    matched,
                    active_query && session.has_foldable_dirs(),
                    session.any_collapsed(),
                    session.all_collapsed(),
                )
            });
            (
                current_count,
                is_recursive,
                is_searching,
                scanned,
                matched,
                has_foldable,
                any_collapsed,
                all_collapsed,
            )
        });

        let options = Signal::derive_local(move || {
            track_language();
            let (current_count, _, _, _, recursive_matched, _, _, _) = search_meta.get();
            let mut current_opt =
                SegmentedOption::new("current", i18n::text("search-scope-current"))
                    .icon(IconName::Folder)
                    .icon_only()
                    .shortcut(Command::Filter.shortcut());
            current_opt = match current_count {
                Some(count) => current_opt.badge(format_scope_badge(count)),
                None => current_opt.badge_muted("—"),
            };
            let mut recursive_opt =
                SegmentedOption::new("recursive", i18n::text("search-scope-subfolders"))
                    .icon(IconName::FolderTree)
                    .icon_only()
                    .shortcut(Command::RecursiveSearch.shortcut());
            recursive_opt = match recursive_matched {
                Some(count) => recursive_opt.badge(format_scope_badge(count)),
                None => recursive_opt.badge_muted("—"),
            };
            vec![current_opt, recursive_opt]
        });

        let is_searching = local_memo(move || search_meta.get().2);
        let show_tree_controls = local_memo(move || {
            let (_, is_recursive, _, _, _, has_foldable, _, _) = search_meta.get();
            is_recursive && has_foldable
        });
        let expand_disabled = Signal::derive_local(move || !search_meta.get().6);
        let collapse_disabled = Signal::derive_local(move || search_meta.get().7);
        let scan_label = Signal::derive_local(move || {
            track_language();
            let (_, _, _, scanned, matched, _, _, _) = search_meta.get();
            gds::t!(
                "search-scanning-compact",
                scanned = scanned as i64,
                matched = matched.unwrap_or(0) as i64
            )
        });
        let show_sep = Signal::derive_local(move || is_searching.get() || show_tree_controls.get());

        AnyView::new(view! {
            Show(when = move || visible.get()) {
                {{
                    let switch_ctx = ctx.clone();
                    let stop_ctx = ctx.clone();
                    let expand_ctx = ctx.clone();
                    let collapse_ctx = ctx.clone();
                    let close_ctx = ctx.clone();
                    view! {
                        row(
                            node_ref = scope_bar_node,
                            class = "gds-files-scope-bar",
                            attr:data-compact = move || compact.get().then(|| "true".to_owned()),
                            attr:data-micro-height = move || micro_height.get().then(|| "true".to_owned()),
                            on:focus_in = move |_| {
                                filter_focused.set(true);
                            },
                            on:focus_out = move |_| {
                                if !node_contains_focus(filter_node)
                                    && !node_contains_focus(scope_bar_node)
                                {
                                    filter_focused.set(false);
                                    if filter_sig.get_untracked().is_empty()
                                        && !recursive_sig.get_untracked()
                                    {
                                        footer_open.set(false);
                                    }
                                }
                            }
                        ) {
                            SegmentedControl(
                                options = options,
                                value = scope_value,
                                size = SegmentedSize::Sm,
                                preserve_focus = true,
                                label = Signal::derive_local(|| {
                                    track_language();
                                    i18n::text("search-scope-group")
                                }),
                                class = "gds-files-scope-segmented",
                                on_change = UnsyncCallback::new(move |next: String| {
                                    let filter_was_focused =
                                        node_contains_focus(switch_ctx.focus().filter);
                                    if next == "recursive" {
                                        if filter_was_focused {
                                            Navigator(&switch_ctx).enable_recursive_search();
                                        } else {
                                            Navigator(&switch_ctx).activate_recursive_search();
                                        }
                                    } else {
                                        Navigator(&switch_ctx).exit_recursive_search(false);
                                        if !filter_was_focused
                                            && switch_ctx.inputs().filter.get_untracked().is_empty()
                                        {
                                            UiState(&switch_ctx).activate_filter();
                                        }
                                    }
                                }),
                            )
                            row(class = "gds-files-scope-bar__actions") {
                                Show(when = move || is_searching.get()) {
                                    {{
                                        let stop_c = stop_ctx.clone();
                                        view! {
                                            row(class = "gds-files-scope-bar__scanning") {
                                                Spinner(size = 13.0, label = scan_label)
                                                Show(when = move || !compact.get()) {
                                                    text(class = "gds-files-scope-bar__scanning-text") {
                                                        {move || scan_label.get()}
                                                    }
                                                }
                                                IconButton(
                                                    icon = IconName::Square,
                                                    size = ButtonSize::IconXs,
                                                    label = Signal::derive_local(|| {
                                                        track_language();
                                                        i18n::text("search-stop")
                                                    }),
                                                    a11y:role = Role::Button,
                                                    class = "gds-files-scope-bar__stop",
                                                    on:pointer_down = prevent_focus_steal,
                                                    on:click = move |_| Navigator(&stop_c).cancel_recursive_search(),
                                                )
                                            }
                                        }
                                    }}
                                }
                                Show(when = move || show_tree_controls.get()) {
                                    {{
                                        let exp_c = expand_ctx.clone();
                                        let col_c = collapse_ctx.clone();
                                        view! {
                                            row(class = "gds-files-scope-bar__tree-actions") {
                                                IconButton(
                                                    icon = IconName::UnfoldVertical,
                                                    size = ButtonSize::IconXs,
                                                    label = Signal::derive_local(|| {
                                                        track_language();
                                                        i18n::text("search-expand-all")
                                                    }),
                                                    disabled = expand_disabled,
                                                    a11y:role = Role::Button,
                                                    on:pointer_down = prevent_focus_steal,
                                                    on:click = move |_| Navigator(&exp_c).expand_all_search_tree(),
                                                )
                                                IconButton(
                                                    icon = IconName::FoldVertical,
                                                    size = ButtonSize::IconXs,
                                                    label = Signal::derive_local(|| {
                                                        track_language();
                                                        i18n::text("search-collapse-all")
                                                    }),
                                                    disabled = collapse_disabled,
                                                    a11y:role = Role::Button,
                                                    on:pointer_down = prevent_focus_steal,
                                                    on:click = move |_| Navigator(&col_c).collapse_all_search_tree(),
                                                )
                                            }
                                        }
                                    }}
                                }
                                Show(when = move || show_sep.get()) {
                                    Separator(
                                        orientation = SeparatorOrientation::Vertical,
                                        class = "gds-files-scope-bar__sep",
                                    )
                                }
                                IconButton(
                                    icon = IconName::X,
                                    size = ButtonSize::IconXs,
                                    label = Signal::derive_local(|| {
                                        track_language();
                                        i18n::text("search-exit")
                                    }),
                                    shortcut = Some(Command::Cancel.shortcut()),
                                    a11y:role = Role::Button,
                                    on:click = move |_| Navigator(&close_ctx).close_filter_and_search(),
                                )
                            }
                        }
                    }
                }}
            }
        })
    }

    /// Slim alert strip mounted ONLY when recursive search hits its result cap or fails.
    ///
    /// Normal scanning progress lives inline inside [`Self::search_scope_bar`] so narrow/micro
    /// windows never stack two banners or jump vertically on every debounce.
    pub(in crate::pages::workspace) fn search_alert_notice(&self) -> Option<AnyView> {
        install_chrome_stylesheets();
        Collections::install_surfaces_stylesheet();
        let (tone, message) = self.0.read(|state| {
            let search = state.tab().active_search()?;
            if !search.has_active_query() {
                return None;
            }
            match search.status {
                SearchStatus::Done if search.stats.truncated => Some((
                    BannerTone::Warning,
                    gds::t!("search-truncated", matched = search.matched_count as i64),
                )),
                SearchStatus::Failed => Some((
                    BannerTone::Error,
                    gds::t!(
                        "search-failed",
                        error = search.error.clone().unwrap_or_default()
                    ),
                )),
                SearchStatus::Idle | SearchStatus::Searching | SearchStatus::Done => None,
            }
        })?;
        Some(AnyView::new(view! {
            PageNotice {
                InlineBanner(
                    tone = tone,
                    compact = true,
                    summary = Signal::stored_local(message),
                    class = "gds-files-collection-notice gds-files-search-notice",
                )
            }
        }))
    }

    /// Subordinate `24px` directory filter used in `HeightTier::Micro` (`H < 520px`), mounted
    /// either inside the `32px` footer's status slot (`floating = false`) or as a bottom-left
    /// floating pill when Save-picker mode occupies the footer status slot (`floating = true`).
    pub(in crate::pages::workspace) fn micro_filter(&self, floating: bool) -> AnyView {
        install_chrome_stylesheets();
        let filter_sig = self.0.inputs().filter;
        let recursive_sig = self.0.inputs().recursive_search;
        let filter_focused = self.0.inputs().filter_focused;
        let filter_node = self.0.focus().filter;
        let scope_bar_node = self.0.focus().scope_bar;
        let footer_open = self.0.inputs().footer_filter_open;
        let focus_req = self.0.inputs().filter_focus_request;
        let open_ctx = self.0.clone();
        let change_ctx = self.0.clone();
        let clear_ctx = self.0.clone();
        let expanded = local_memo(move || {
            footer_open.get()
                || filter_focused.get()
                || !filter_sig.get().is_empty()
                || recursive_sig.get()
        });
        let placeholder = Signal::derive_local(move || {
            track_language();
            if recursive_sig.get() {
                i18n::text("search-placeholder")
            } else {
                i18n::text("filter-placeholder")
            }
        });
        let label = Signal::derive_local(move || {
            track_language();
            if recursive_sig.get() {
                i18n::text("recursive-search")
            } else {
                i18n::text("filter")
            }
        });
        let leading_icon = Signal::derive_local(move || {
            if recursive_sig.get() {
                IconName::Search
            } else {
                IconName::ListFilter
            }
        });

        AnyView::new(view! {
            row(
                class = "gds-files-micro-filter",
                attr:data-floating = floating.then(|| "true".to_owned()),
            ) {
                {{move || {
                    if expanded.get() {
                        let wrap_ref = NodeRef::new();
                        keytips::stage_shortcut(
                            wrap_ref,
                            Command::Filter.shortcut(),
                            HintPlacement::Trailing,
                            Signal::stored_local(true),
                        );
                        attach_filter_focus_effect(filter_node, filter_sig, focus_req);
                        let change_c = change_ctx.clone();
                        let clear_c = clear_ctx.clone();
                        let leading = AnyView::new(view! {
                            Icon(name = leading_icon, size = 14.0)
                        });
                        AnyView::new(view! {
                            row(node_ref = wrap_ref, class = "gds-files-micro-filter-input-wrap") {
                                InputField(
                                    node_ref = filter_node,
                                    value = Binding::from(filter_sig),
                                    placeholder = placeholder,
                                    label = label,
                                    leading = Some(leading),
                                    clearable = true,
                                    class = "gds-files-micro-filter-field",
                                    on_change = UnsyncCallback::new(move |value: String| {
                                        Navigator(&change_c).filter(value);
                                    }),
                                    on_clear = UnsyncCallback::new(move |()| {
                                        if !recursive_sig.get_untracked() {
                                            Navigator(&clear_c).close_filter_and_search();
                                        }
                                    }),
                                    on:focus_in = move |_| {
                                        filter_focused.set(true);
                                    },
                                    on:focus_out = move |_| {
                                        if !node_contains_focus(filter_node)
                                            && !node_contains_focus(scope_bar_node)
                                        {
                                            filter_focused.set(false);
                                            if filter_sig.get_untracked().is_empty()
                                                && !recursive_sig.get_untracked()
                                            {
                                                footer_open.set(false);
                                            }
                                        }
                                    },
                                )
                            }
                        })
                    } else {
                        let trigger_c = open_ctx.clone();
                        AnyView::new(view! {
                            IconButton(
                                icon = IconName::ListFilter,
                                size = ButtonSize::IconXs,
                                label = Signal::derive_local(|| i18n::text("filter")),
                                shortcut = Some(Command::Filter.shortcut()),
                                on:click = move |_| UiState(&trigger_c).activate_filter(),
                            )
                        })
                    }
                }}}
            }
        })
    }
}

fn attach_filter_focus_effect(
    filter_node: NodeRef,
    filter_sig: RwSignal<String, LocalStorage>,
    focus_request: RwSignal<Option<FilterFocusMode>, LocalStorage>,
) {
    let focus_fx = RenderEffect::new(move |_| {
        let Some(mode) = focus_request.get() else {
            return;
        };
        if filter_node.get().is_none() {
            return;
        }
        focus_request.set(None);
        let current = filter_sig.get_untracked();
        filter_node.focus();
        filter_node.set_value(&current);
        match mode {
            FilterFocusMode::SelectAll => filter_node.select_all(),
            FilterFocusMode::CaretEnd => filter_node.set_selection(current.len()..current.len()),
        }
    });
    on_cleanup_local(move || drop(focus_fx));
}
