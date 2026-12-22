//! Storage & Sync settings tab: loopback CalDAV sync, ETag conflict resolution, vdir collections,
//! and decoupled read-only public holiday `.ics` feed presets.

use gds::{
    i18n::{self, Language},
    ui::{
        CopyButtonProps, IconName, IconProps, TagProps, TagSize, TagTone,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        notifications,
        settings::{
            SettingControlProps, SettingDescriptionProps, SettingLabelProps, SettingRowProps,
            SettingSectionProps, SettingsColumnProps,
        },
    },
};
use zgui::{prelude::*, reactive::UnsyncCallback};

use crate::{
    entities::{AccountKind, ConflictResolution, HOLIDAY_PRESETS},
    features::workspace_state::CalendarController,
    shared::time::format_event_count,
};

fn account_kind_label(kind: AccountKind) -> String {
    match kind {
        AccountKind::CalDav => i18n::text_untracked("cal-acct-kind-caldav"),
        AccountKind::Google => i18n::text_untracked("cal-acct-kind-google"),
        AccountKind::Microsoft => i18n::text_untracked("cal-acct-kind-microsoft"),
        AccountKind::Webcal => i18n::text_untracked("cal-acct-kind-webcal"),
    }
}

pub(super) fn render(ctrl: CalendarController) -> AnyView {
    let caldav = ctrl.caldav;
    let accounts = ctrl.accounts;
    let vdir_path = ctrl.vdir_root_display();
    let prefs_sig = ctrl.prefs.signal();

    let holiday_rows: Vec<AnyView> = HOLIDAY_PRESETS
        .iter()
        .map(|preset| {
            let name_en = preset.name_en;
            let name_zh = preset.name_zh;
            let url = preset.url;
            let url_copy = url.to_owned();
            let url_sub = url.to_owned();
            AnyView::new(view! {
                SettingRow {
                    SettingLabel {
                        {move || {
                            let lang = prefs_sig.with(|p| p.language.unwrap_or_else(Language::detect));
                            if lang == Language::Chinese {
                                name_zh.to_owned()
                            } else {
                                name_en.to_owned()
                            }
                        }}
                        SettingDescription { {url} }
                    }
                    SettingControl {
                        row(class = "cal-sync-btn-group") {
                            Button(
                                variant = ButtonVariant::Default,
                                size = ButtonSize::Sm,
                                icon = IconName::Plus,
                                on:click = move |_| {
                                    let lang = prefs_sig.with_untracked(|p| {
                                        p.language.unwrap_or_else(Language::detect)
                                    });
                                    let localized_name = if lang == Language::Chinese {
                                        name_zh.to_owned()
                                    } else {
                                        name_en.to_owned()
                                    };
                                    ctrl.subscribe_webcal_account(
                                        localized_name,
                                        url_sub.clone(),
                                        1440,
                                    );
                                },
                            ) { {move || i18n::text("cal-acct-subscribe")} }
                            CopyButton(
                                value = Signal::stored_local(url_copy),
                                label = Signal::derive_local(|| i18n::text("cal-holidays-copy-url")),
                                copied_label = Signal::derive_local(|| i18n::text("cal-holidays-copied")),
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                on_copied = UnsyncCallback::new(move |copied: String| {
                                    notifications::info(format!(
                                        "{}: {copied}",
                                        i18n::text_untracked("cal-holidays-copied")
                                    ));
                                }),
                            )
                        }
                    }
                }
            })
        })
        .collect();

    AnyView::new(view! {
        SettingsColumn {
            SettingSection(title = Signal::derive_local(|| i18n::text("cal-acct-section-title"))) {
                SettingRow {
                    SettingLabel {
                        {move || i18n::text("cal-acct-section-label")}
                        SettingDescription {
                            {move || {
                                let status = accounts.last_status.get();
                                if status.is_empty() {
                                    i18n::text("cal-acct-section-desc")
                                } else {
                                    status
                                }
                            }}
                        }
                    }
                    SettingControl {
                        row(class = "cal-sync-btn-group") {
                            Button(
                                variant = ButtonVariant::Default,
                                size = ButtonSize::Sm,
                                icon = IconName::Plus,
                                on:click = move |_| ctrl.open_add_caldav_dialog(),
                            ) { {move || i18n::text("cal-acct-add-account")} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                icon = IconName::RefreshCw,
                                loading = Signal::derive_local(move || accounts.syncing_id.get().is_some()),
                                on:click = move |_| ctrl.sync_all_accounts(),
                            ) { {move || i18n::text("cal-acct-sync-all")} }
                            {move || {
                                if !accounts.oauth_busy.get() {
                                    return AnyView::new(());
                                }
                                AnyView::new(view! {
                                    Button(
                                        variant = ButtonVariant::Outline,
                                        size = ButtonSize::Sm,
                                        on:click = move |_| ctrl.cancel_oauth_connect(),
                                    ) { {move || i18n::text("cal-acct-cancel-oauth")} }
                                })
                            }}
                        }
                    }
                }
                {move || {
                    let list = accounts.records.get();
                    if list.is_empty() {
                        return vec![AnyView::new(view! {
                            SettingRow {
                                SettingLabel {
                                    {move || i18n::text("cal-acct-empty")}
                                    SettingDescription { {move || i18n::text("cal-acct-empty-desc")} }
                                }
                            }
                        })];
                    }
                    list.into_iter()
                        .map(|acct| {
                            let sync_id = acct.id.clone();
                            let loading_id = acct.id.clone();
                            let remove_id = acct.id.clone();
                            let kind_label = account_kind_label(acct.kind);
                            let subtitle = if acct.username.is_empty() {
                                acct.server_url.clone()
                            } else {
                                format!("{} · {}", acct.username, acct.server_url)
                            };
                            AnyView::new(view! {
                                SettingRow {
                                    SettingLabel {
                                        row(class = "cal-sync-conflict-head") {
                                            text(class = "cal-sync-conflict-title") { {acct.display_name} }
                                            Tag(size = TagSize::Xs) { {kind_label} }
                                        }
                                        SettingDescription { {subtitle} }
                                    }
                                    SettingControl {
                                        row(class = "cal-sync-btn-group") {
                                            Button(
                                                variant = ButtonVariant::Outline,
                                                size = ButtonSize::Sm,
                                                icon = IconName::RefreshCw,
                                                loading = Signal::derive_local(move || {
                                                    accounts.syncing_id.get().as_deref()
                                                        == Some(loading_id.as_str())
                                                }),
                                                on:click = move |_| ctrl.sync_account(&sync_id),
                                            ) { {move || i18n::text("cal-acct-sync")} }
                                            Button(
                                                variant = ButtonVariant::Outline,
                                                size = ButtonSize::Sm,
                                                icon = IconName::Trash,
                                                on:click = move |_| ctrl.remove_account(remove_id.clone()),
                                            ) { {move || i18n::text("cal-acct-remove")} }
                                        }
                                    }
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }

            SettingSection(title = Signal::derive_local(|| i18n::text("cal-sync-section-title"))) {
                SettingRow {
                    SettingLabel {
                        {move || {
                            if caldav.running.get() {
                                i18n::text("cal-sync-status-live")
                            } else {
                                i18n::text("cal-sync-status-idle")
                            }
                        }}
                        SettingDescription {
                            {move || {
                                let url = caldav.server_url.get();
                                let summary = caldav.last_summary.get();
                                if !url.is_empty() && !summary.is_empty() {
                                    format!("{url} · {summary}")
                                } else if !url.is_empty() {
                                    url
                                } else {
                                    i18n::text("cal-sync-idle-desc")
                                }
                            }}
                        }
                    }
                    SettingControl {
                        Button(
                            variant = ButtonVariant::Default,
                            size = ButtonSize::Sm,
                            icon = IconName::RefreshCw,
                            loading = Signal::derive_local(move || caldav.busy.get()),
                            on:click = move |_| ctrl.start_caldav_sync(),
                        ) {
                            {move || {
                                if caldav.running.get() {
                                    i18n::text("cal-sync-now")
                                } else {
                                    i18n::text("cal-sync-start")
                                }
                            }}
                        }
                    }
                }
                SettingRow {
                    SettingLabel {
                        {move || i18n::text("cal-sync-token-title")}
                        SettingDescription {
                            {move || {
                                let tok = caldav.sync_token.get();
                                let etags = caldav.synced_etags.get();
                                let webcal = caldav.webcal_imported.get();
                                let webcal_u = caldav.webcal_url.get();
                                if tok.is_empty() {
                                    i18n::text("cal-sync-token-empty")
                                } else {
                                    format!(
                                        "sync-token: {tok} · {etags} tracked ETags · {webcal} webcal ({webcal_u})"
                                    )
                                }
                            }}
                        }
                    }
                    SettingControl {
                        row(class = "cal-sync-btn-group") {
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                icon = IconName::Zap,
                                loading = Signal::derive_local(move || caldav.busy.get()),
                                on:click = move |_| ctrl.simulate_caldav_push(),
                            ) { {i18n::text_untracked("cal-sync-push-sim")} }
                            Button(
                                variant = ButtonVariant::Outline,
                                size = ButtonSize::Sm,
                                icon = IconName::TriangleAlert,
                                loading = Signal::derive_local(move || caldav.busy.get()),
                                on:click = move |_| ctrl.simulate_caldav_conflict(),
                            ) { {i18n::text_untracked("cal-sync-conflict-sim")} }
                        }
                    }
                }

                // Interactive Side-by-Side ETag Conflict Resolution Card(s)
                {move || {
                    let conflicts = caldav.conflicts.get();
                    if conflicts.is_empty() {
                        return AnyView::new(());
                    }
                    let cards: Vec<AnyView> = conflicts
                        .into_iter()
                        .map(|entry| {
                            let keep_conflict = entry.conflict.clone();
                            let accept_conflict = entry.conflict.clone();
                            let local_etag = entry.conflict.local_etag.clone();
                            let remote_etag = entry
                                .conflict
                                .remote_etag
                                .clone()
                                .unwrap_or_else(|| "deleted".to_owned());
                            let scope_badge = format!(
                                "{} / {}",
                                entry.conflict.calendar_id,
                                entry.conflict.uid
                            );
                            AnyView::new(view! {
                                column(class = "cal-sync-conflict-card") {
                                    row(class = "cal-sync-conflict-head") {
                                        Icon(name = IconName::TriangleAlert, size = 15.0, class = "cal-sync-conflict-icon")
                                        text(class = "cal-sync-conflict-title") {
                                            {i18n::text_untracked("cal-sync-conflict-title")}
                                        }
                                        Tag(tone = TagTone::Warning, size = TagSize::Xs, tabular = true) {
                                            {scope_badge}
                                        }
                                    }
                                    row(class = "cal-sync-conflict-grid") {
                                        column(class = "cal-sync-conflict-col") {
                                            text(class = "cal-sync-conflict-label") {
                                                {i18n::text_untracked("cal-sync-conflict-local")}
                                            }
                                            text(class = "cal-sync-conflict-summary") {
                                                {entry.local_summary}
                                            }
                                            text(class = "cal-sync-conflict-etag cal-tabular") {
                                                {format!("ETag: {local_etag}")}
                                            }
                                        }
                                        column(class = "cal-sync-conflict-col") {
                                            text(class = "cal-sync-conflict-label") {
                                                {i18n::text_untracked("cal-sync-conflict-remote")}
                                            }
                                            text(class = "cal-sync-conflict-summary") {
                                                {entry.remote_summary}
                                            }
                                            text(class = "cal-sync-conflict-etag cal-tabular") {
                                                {format!("ETag: {remote_etag}")}
                                            }
                                        }
                                    }
                                    row(class = "cal-sync-conflict-actions") {
                                        Button(
                                            variant = ButtonVariant::Default,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Upload,
                                            loading = Signal::derive_local(move || caldav.busy.get()),
                                            on:click = move |_| {
                                                ctrl.resolve_caldav_conflict(
                                                    keep_conflict.clone(),
                                                    ConflictResolution::KeepLocalForcePush,
                                                );
                                            },
                                        ) { {i18n::text_untracked("cal-sync-keep-local")} }
                                        Button(
                                            variant = ButtonVariant::Outline,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Download,
                                            loading = Signal::derive_local(move || caldav.busy.get()),
                                            on:click = move |_| {
                                                ctrl.resolve_caldav_conflict(
                                                    accept_conflict.clone(),
                                                    ConflictResolution::AcceptRemote,
                                                );
                                            },
                                        ) { {i18n::text_untracked("cal-sync-accept-remote")} }
                                    }
                                }
                            })
                        })
                        .collect();
                    AnyView::new(view! {
                        column(class = "cal-sync-conflicts") { {cards} }
                    })
                }}
            }

            SettingSection(title = Signal::derive_local(|| i18n::text("cal-vdir-section-title"))) {
                SettingRow {
                    SettingLabel {
                        {move || i18n::text("cal-vdir-root-label")}
                        SettingDescription { {vdir_path} }
                    }
                    SettingControl {
                        Button(
                            variant = ButtonVariant::Outline,
                            size = ButtonSize::Sm,
                            icon = IconName::Upload,
                            on:click = move |_| ctrl.open_import_file_picker(),
                        ) { {i18n::text_untracked("cal-import-ics")} }
                    }
                }
                {move || {
                    ctrl.collections()
                        .into_iter()
                        .map(|col| {
                            let id = col.id.clone();
                            let count = ctrl.collection_event_count(&col.id);
                            AnyView::new(view! {
                                SettingRow {
                                    SettingLabel {
                                        {col.display_name}
                                        SettingDescription {
                                            {format!("{} · {}", col.id, format_event_count(count))}
                                        }
                                    }
                                    SettingControl {
                                        Button(
                                            variant = ButtonVariant::Outline,
                                            size = ButtonSize::Sm,
                                            icon = IconName::Download,
                                            on:click = move |_| ctrl.export_collection_ics(&id),
                                        ) { {i18n::text_untracked("cal-export-ics")} }
                                    }
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }

            SettingSection(title = Signal::derive_local(|| i18n::text("cal-holidays-section-title"))) {
                {holiday_rows}
            }
        }
    })
}
