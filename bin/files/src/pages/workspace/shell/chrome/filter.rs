//! Directory filter input, recursive subfolder search toggle, notice strip, and micro-tier controls.

use gds::i18n;
use gds::ui::IconName;
use gds::ui::SpinnerProps;
use gds::ui::button::{ButtonProps, ButtonSize, ButtonVariant, IconButtonProps};
use gds::ui::field::InputFieldProps;
use gds::ui::interaction::keytips::{self, HintPlacement};
use gds::ui::page::PageNoticeProps;
use zgui::prelude::*;
use zgui::reactive::{RenderEffect, RwSignal, on_cleanup_local};
use zgui::view::install_stylesheet as install_sheet;
use zgui::vocab::Role;
use zgui::{include_css, view};
use zgui_ui_primitives::Binding;

use super::{Chrome, install_chrome_stylesheets, node_contains_focus, track_language};
use crate::pages::workspace::{
    navigation::Navigator,
    projection::UiState,
    shell::collections::Collections,
    state::{
        context::{FilterFocusMode, local_memo},
        model::SearchStatus,
    },
};
use crate::shared::ui::actions::Command;

const FILTER_SHEET: &str = "gds-files-chrome-filter";

const FILTER_CSS: &str = include_css!("filter.css");

pub(super) fn install_stylesheet() {
    install_sheet(FILTER_SHEET, FILTER_CSS);
}

impl Chrome<'_> {
    pub(in crate::pages::workspace) fn folder_filter(&self) -> AnyView {
        install_chrome_stylesheets();
        let filter_sig = self.0.inputs().filter;
        let recursive_sig = self.0.inputs().recursive_search;
        let filter_node = self.0.focus().filter;
        let focus_req = self.0.inputs().filter_focus_request;
        let available_ctx = self.0.clone();
        let recursive_avail_ctx = self.0.clone();
        let change_ctx = self.0.clone();
        let toggle_ctx = self.0.clone();
        let wrap_ref = NodeRef::new();

        let visible = local_memo(move || UiState(&available_ctx).filter_available());
        let recursive_available =
            local_memo(move || UiState(&recursive_avail_ctx).recursive_search_available());
        let recursive_toggled = Signal::derive_local(move || recursive_sig.get());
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
                        let change_ctx = change_ctx.clone();
                        move || {
                            track_language();
                            let change_c = change_ctx.clone();
                            let is_recursive = recursive_sig.get();
                            let placeholder = if is_recursive {
                                i18n::text("search-placeholder")
                            } else {
                                i18n::text("filter-placeholder")
                            };
                            let label = if is_recursive {
                                i18n::text("recursive-search")
                            } else {
                                i18n::text("filter")
                            };
                            let leading = if is_recursive {
                                IconName::ScanSearch
                            } else {
                                IconName::Search
                            };
                            view! {
                                InputField(
                                    node_ref = filter_node,
                                    value = Binding::from(filter_sig),
                                    placeholder = placeholder,
                                    label = label,
                                    leading_icon = leading,
                                    clearable = true,
                                    compact = true,
                                    class = "gds-files-filter-field",
                                    on_change = UnsyncCallback::new(move |value: String| {
                                        Navigator(&change_c).filter(value);
                                    })
                                )
                            }
                        }
                    }}
                    {{
                        let toggle_ctx = toggle_ctx.clone();
                        view! {
                            Show(when = move || recursive_available.get()) {
                                {{
                                    let toggle_c = toggle_ctx.clone();
                                    view! {
                                        IconButton(
                                            icon = IconName::ScanSearch,
                                            size = ButtonSize::IconSm,
                                            label = Signal::derive_local(|| i18n::text("recursive-search")),
                                            toggled = Some(recursive_toggled),
                                            shortcut = Some(Command::RecursiveSearch.shortcut()),
                                            a11y:role = Role::Button,
                                            class = "gds-files-recursive-toggle",
                                            on:click = move |_| Navigator(&toggle_c).toggle_recursive_search(),
                                        )
                                    }
                                }}
                            }
                        }
                    }}
                }
            }
        })
    }

    /// Slim status strip displayed above the list/grid while recursive search has an active query.
    pub(in crate::pages::workspace) fn search_notice(&self) -> Option<AnyView> {
        install_chrome_stylesheets();
        Collections::install_surfaces_stylesheet();
        let snapshot = self.0.read(|state| {
            let search = state.tab().search.as_ref()?;
            if !search.has_active_query() {
                return None;
            }
            Some((
                search.status,
                search.stats,
                search.respect_gitignore,
                search.error.clone(),
            ))
        })?;
        let (status, stats, respect_gitignore, error) = snapshot;
        let message = match status {
            SearchStatus::Searching => gds::t!(
                "search-scanning",
                scanned = stats.scanned as i64,
                matched = stats.matched as i64
            ),
            SearchStatus::Done if stats.truncated => {
                gds::t!("search-truncated", matched = stats.matched as i64)
            }
            SearchStatus::Done | SearchStatus::Idle => gds::t!(
                "search-summary",
                scanned = stats.scanned as i64,
                matched = stats.matched as i64
            ),
            SearchStatus::Failed => gds::t!("search-failed", error = error.unwrap_or_default()),
        };
        let gitignore_ctx = self.0.clone();
        let action_ctx = self.0.clone();
        let is_searching = status == SearchStatus::Searching;
        let gitignore_variant = if respect_gitignore {
            ButtonVariant::Secondary
        } else {
            ButtonVariant::Ghost
        };
        let spinner_label = message.clone();
        Some(AnyView::new(view! {
            PageNotice(class = "gds-files-collection-notice gds-files-search-notice") {
                row(class = "gds-files-collection-notice__lead") {
                    Show(when = move || is_searching) {
                        {{
                            let label = spinner_label.clone();
                            view! { Spinner(label = label) }
                        }}
                    }
                    text(
                        class = "gds-files-collection-notice__text",
                        a11y:role = Role::Label,
                        a11y:value = message.clone(),
                    ) {{message.clone()}}
                }
                row(class = "gds-files-search-notice__actions") {
                    Button(
                        variant = gitignore_variant,
                        size = ButtonSize::Sm,
                        a11y:toggled_on = respect_gitignore,
                        on:click = move |_| Navigator(&gitignore_ctx).toggle_search_gitignore(),
                    ) {{i18n::text("search-respect-gitignore")}}
                    Button(
                        variant = ButtonVariant::Outline,
                        size = ButtonSize::Sm,
                        on:click = move |_| {
                            if is_searching {
                                Navigator(&action_ctx).cancel_recursive_search();
                            } else {
                                Navigator(&action_ctx).exit_recursive_search(true);
                                action_ctx.focus_content();
                            }
                        },
                    ) {{i18n::text(if is_searching { "operation-cancel" } else { "search-exit" })}}
                }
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
        let filter_node = self.0.focus().filter;
        let footer_open = self.0.inputs().footer_filter_open;
        let focus_req = self.0.inputs().filter_focus_request;
        let open_ctx = self.0.clone();
        let change_ctx = self.0.clone();
        let clear_ctx = self.0.clone();
        let toggle_ctx = self.0.clone();
        let avail_ctx = self.0.clone();
        let expanded = local_memo(move || {
            footer_open.get() || !filter_sig.get().is_empty() || recursive_sig.get()
        });
        let recursive_available =
            local_memo(move || UiState(&avail_ctx).recursive_search_available());
        let recursive_toggled = Signal::derive_local(move || recursive_sig.get());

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
                        let cc = change_ctx.clone();
                        let clc = clear_ctx.clone();
                        let tgc = toggle_ctx.clone();
                        AnyView::new(view! {
                            row(node_ref = wrap_ref, class = "gds-files-micro-filter-input-wrap") {
                                {{move || {
                                    track_language();
                                    let change_c = cc.clone();
                                    let clear_c = clc.clone();
                                    let is_recursive = recursive_sig.get();
                                    let placeholder = if is_recursive {
                                        i18n::text("search-placeholder")
                                    } else {
                                        i18n::text("filter-placeholder")
                                    };
                                    let label = if is_recursive {
                                        i18n::text("recursive-search")
                                    } else {
                                        i18n::text("filter")
                                    };
                                    view! {
                                        InputField(
                                            node_ref = filter_node,
                                            value = Binding::from(filter_sig),
                                            placeholder = placeholder,
                                            label = label,
                                            leading_icon = if is_recursive { IconName::ScanSearch } else { IconName::Search },
                                            clearable = true,
                                            class = "gds-files-micro-filter-field",
                                            on_change = UnsyncCallback::new(move |value: String| {
                                                Navigator(&change_c).filter(value);
                                            }),
                                            on_clear = UnsyncCallback::new(move |()| {
                                                Navigator(&clear_c).exit_recursive_search(true);
                                                clear_c.inputs().footer_filter_open.set(false);
                                                clear_c.focus_content();
                                            }),
                                            on:focus_out = move |_| {
                                                if filter_sig.get_untracked().is_empty()
                                                    && !recursive_sig.get_untracked()
                                                    && !node_contains_focus(filter_node)
                                                {
                                                    footer_open.set(false);
                                                }
                                            },
                                        )
                                    }
                                }}}
                                Show(when = move || recursive_available.get()) {
                                    {{
                                        let tc = tgc.clone();
                                        view! {
                                            IconButton(
                                                icon = IconName::ScanSearch,
                                                size = ButtonSize::IconXs,
                                                label = Signal::derive_local(|| i18n::text("recursive-search")),
                                                toggled = Some(recursive_toggled),
                                                shortcut = Some(Command::RecursiveSearch.shortcut()),
                                                a11y:role = Role::Button,
                                                on:click = move |_| Navigator(&tc).toggle_recursive_search(),
                                            )
                                        }
                                    }}
                                }
                            }
                        })
                    } else {
                        let trigger_c = open_ctx.clone();
                        AnyView::new(view! {
                            IconButton(
                                icon = IconName::Search,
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
