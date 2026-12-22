//! Account & Subscription modal dialog supporting CalDAV (keyring password), Google Calendar
//! (OAuth2 PKCE), Microsoft 365 Graph (OAuth2 PKCE), and read-only `webcal://` / `webcals://` feeds.

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconName,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::{InputFieldProps, NumberInputFieldProps, PasswordFieldProps},
    },
};
use url::Url;
use zgui::{
    component, include_css,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    view::install_stylesheet,
};
use zgui_ui_primitives::Binding;

use crate::{
    entities::AccountKind,
    features::workspace_state::{AccountDialogMode, CalendarController},
};

const SHEET: &str = "gds-calendar-aux-dialogs";
const CSS: &str = include_css!("calendar_dialog.css");

fn is_valid_url(mode: AccountDialogMode, raw: &str) -> bool {
    let trimmed = raw.trim();
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if parsed.host_str().is_none_or(str::is_empty) {
        return false;
    }
    match mode {
        AccountDialogMode::CalDav => matches!(parsed.scheme(), "http" | "https"),
        AccountDialogMode::Webcal => {
            matches!(parsed.scheme(), "http" | "https" | "webcal" | "webcals")
        }
        AccountDialogMode::Google | AccountDialogMode::Microsoft => true,
    }
}

fn is_oauth_mode(mode: AccountDialogMode) -> bool {
    matches!(
        mode,
        AccountDialogMode::Google | AccountDialogMode::Microsoft
    )
}

#[component]
pub fn AccountDialog(controller: CalendarController) -> impl IntoView {
    install_stylesheet(SHEET, CSS);

    let mode = RwSignal::new_local(AccountDialogMode::CalDav);
    let display_name = RwSignal::new_local(String::new());
    let server_url = RwSignal::new_local(String::new());
    let username = RwSignal::new_local(String::new());
    let password = RwSignal::new_local(String::new());
    let client_id = RwSignal::new_local(String::new());
    let client_secret = RwSignal::new_local(String::new());
    let refresh_min = RwSignal::new_local(15.0_f64);

    let reset_fx = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (
            controller.accounts.dialog_open.get(),
            controller.accounts.dialog_gen.get(),
        );
        if state.0 && prev != Some(state) {
            let next_mode = controller.accounts.dialog_mode.get_untracked();
            mode.set(next_mode);
            display_name.set(controller.accounts.dialog_prefill_name.get_untracked());
            server_url.set(controller.accounts.dialog_prefill_url.get_untracked());
            username.set(String::new());
            password.set(String::new());
            client_id.set(String::new());
            client_secret.set(String::new());
            refresh_min.set(if next_mode == AccountDialogMode::Webcal {
                60.0
            } else {
                15.0
            });
        }
        state
    });
    on_cleanup_local(move || drop(reset_fx));

    let disabled = Signal::derive_local(move || {
        let cur = mode.get();
        if is_oauth_mode(cur) {
            client_id.get().trim().is_empty()
        } else {
            !is_valid_url(cur, &server_url.get())
        }
    });

    let name_bind = Binding::controlled(
        Signal::derive_local(move || display_name.get()),
        move |v: String| display_name.set(v),
    );
    let url_bind = Binding::controlled(
        Signal::derive_local(move || server_url.get()),
        move |v: String| server_url.set(v),
    );
    let user_bind = Binding::controlled(
        Signal::derive_local(move || username.get()),
        move |v: String| username.set(v),
    );
    let pass_bind = Binding::controlled(
        Signal::derive_local(move || password.get()),
        move |v: String| password.set(v),
    );
    let client_id_bind = Binding::controlled(
        Signal::derive_local(move || client_id.get()),
        move |v: String| client_id.set(v),
    );
    let client_secret_bind = Binding::controlled(
        Signal::derive_local(move || client_secret.get()),
        move |v: String| client_secret.set(v),
    );
    let refresh_bind = Binding::controlled(
        Signal::derive_local(move || refresh_min.get()),
        move |v: f64| refresh_min.set(v),
    );

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision != DialogDecision::Confirm {
            password.set(String::new());
            client_secret.set(String::new());
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let interval = (refresh_min.get_untracked().round() as u32).clamp(1, 1440);
        let name = display_name.get_untracked();
        let user = username.get_untracked();
        match mode.get_untracked() {
            AccountDialogMode::CalDav => {
                let url = server_url.get_untracked();
                let pass = password.get_untracked();
                password.set(String::new());
                client_secret.set(String::new());
                controller.save_and_sync_caldav_account(name, url, user, pass, interval);
            }
            AccountDialogMode::Google => {
                let cid = client_id.get_untracked();
                let secret = client_secret.get_untracked();
                password.set(String::new());
                client_secret.set(String::new());
                controller.connect_oauth_account(
                    AccountKind::Google,
                    name,
                    user,
                    cid,
                    secret,
                    interval,
                );
            }
            AccountDialogMode::Microsoft => {
                let cid = client_id.get_untracked();
                let secret = client_secret.get_untracked();
                password.set(String::new());
                client_secret.set(String::new());
                controller.connect_oauth_account(
                    AccountKind::Microsoft,
                    name,
                    user,
                    cid,
                    secret,
                    interval,
                );
            }
            AccountDialogMode::Webcal => {
                let url = server_url.get_untracked();
                password.set(String::new());
                client_secret.set(String::new());
                controller.subscribe_webcal_account(name, url, interval);
            }
        }
    });

    view! {
        ModalDialog(
            open = controller.accounts.dialog_open,
            size = DialogSize::Md,
            generation = controller.accounts.dialog_gen,
            disabled = disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle {
                    {move || match mode.get() {
                        AccountDialogMode::CalDav => text("cal-acct-dialog-caldav-title"),
                        AccountDialogMode::Google => text("cal-acct-dialog-google-title"),
                        AccountDialogMode::Microsoft => text("cal-acct-dialog-microsoft-title"),
                        AccountDialogMode::Webcal => text("cal-acct-dialog-webcal-title"),
                    }}
                }
                DialogDescription {
                    {move || match mode.get() {
                        AccountDialogMode::CalDav => text("cal-acct-dialog-caldav-desc"),
                        AccountDialogMode::Google => text("cal-acct-dialog-google-desc"),
                        AccountDialogMode::Microsoft => text("cal-acct-dialog-microsoft-desc"),
                        AccountDialogMode::Webcal => text("cal-acct-dialog-webcal-desc"),
                    }}
                }
            }
            column(class = "cal-aux-body") {
                {move || {
                    let cur = mode.get();
                    let variant = |target| {
                        if cur == target {
                            ButtonVariant::Default
                        } else {
                            ButtonVariant::Outline
                        }
                    };
                    AnyView::new(view! {
                        row(class = "cal-sync-btn-group") {
                            Button(
                                variant = variant(AccountDialogMode::CalDav),
                                size = ButtonSize::Sm,
                                icon = IconName::Server,
                                on:click = move |_| mode.set(AccountDialogMode::CalDav),
                            ) { {text("cal-acct-kind-caldav")} }
                            Button(
                                variant = variant(AccountDialogMode::Google),
                                size = ButtonSize::Sm,
                                icon = IconName::Calendar,
                                on:click = move |_| mode.set(AccountDialogMode::Google),
                            ) { {text("cal-acct-kind-google")} }
                            Button(
                                variant = variant(AccountDialogMode::Microsoft),
                                size = ButtonSize::Sm,
                                icon = IconName::User,
                                on:click = move |_| mode.set(AccountDialogMode::Microsoft),
                            ) { {text("cal-acct-kind-microsoft")} }
                            Button(
                                variant = variant(AccountDialogMode::Webcal),
                                size = ButtonSize::Sm,
                                icon = IconName::Globe,
                                on:click = move |_| mode.set(AccountDialogMode::Webcal),
                            ) { {text("cal-acct-kind-webcal")} }
                        }
                    })
                }}

                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") {
                        {move || match mode.get() {
                            AccountDialogMode::Webcal => text("cal-acct-feed-name-label"),
                            _ => text("cal-acct-name-label"),
                        }}
                    }
                    InputField(
                        value = name_bind,
                        compact = true,
                        placeholder = Signal::derive_local(move || match mode.get() {
                            AccountDialogMode::Webcal => text("cal-acct-feed-name-ph"),
                            _ => text("cal-acct-name-ph"),
                        }),
                        label = Signal::derive_local(move || match mode.get() {
                            AccountDialogMode::Webcal => text("cal-acct-feed-name-label"),
                            _ => text("cal-acct-name-label"),
                        }),
                    )
                }

                {move || {
                    let cur = mode.get();
                    if is_oauth_mode(cur) {
                        return AnyView::new(view! {
                            column(class = "cal-aux-field") {
                                text(class = "cal-aux-label") { {move || text("cal-acct-email-label")} }
                                InputField(
                                    value = user_bind,
                                    compact = true,
                                    placeholder = Signal::derive_local(|| text("cal-acct-email-ph")),
                                    label = Signal::derive_local(|| text("cal-acct-email-label")),
                                )
                            }
                            column(class = "cal-aux-field") {
                                text(class = "cal-aux-label") { {move || text("cal-acct-client-id-label")} }
                                InputField(
                                    value = client_id_bind,
                                    compact = true,
                                    placeholder = Signal::derive_local(|| text("cal-acct-client-id-ph")),
                                    label = Signal::derive_local(|| text("cal-acct-client-id-label")),
                                )
                            }
                            column(class = "cal-aux-field") {
                                text(class = "cal-aux-label") { {move || text("cal-acct-client-secret-label")} }
                                PasswordField(
                                    value = client_secret_bind,
                                    compact = true,
                                    placeholder = Signal::derive_local(|| text("cal-acct-client-secret-ph")),
                                    label = Signal::derive_local(|| text("cal-acct-client-secret-label")),
                                )
                            }
                        });
                    }
                    AnyView::new(view! {
                        column(class = "cal-aux-field") {
                            text(class = "cal-aux-label") {
                                {move || match mode.get() {
                                    AccountDialogMode::Webcal => text("cal-acct-feed-url-label"),
                                    _ => text("cal-acct-url-label"),
                                }}
                            }
                            InputField(
                                value = url_bind,
                                compact = true,
                                leading_icon = IconName::Globe,
                                placeholder = Signal::derive_local(move || match mode.get() {
                                    AccountDialogMode::Webcal => text("cal-acct-feed-url-ph"),
                                    _ => text("cal-acct-url-ph"),
                                }),
                                label = Signal::derive_local(move || match mode.get() {
                                    AccountDialogMode::Webcal => text("cal-acct-feed-url-label"),
                                    _ => text("cal-acct-url-label"),
                                }),
                            )
                        }
                        {move || {
                            if mode.get() != AccountDialogMode::CalDav {
                                return AnyView::new(());
                            }
                            AnyView::new(view! {
                                column(class = "cal-aux-field") {
                                    text(class = "cal-aux-label") { {move || text("cal-acct-username-label")} }
                                    InputField(
                                        value = user_bind,
                                        compact = true,
                                        placeholder = Signal::derive_local(|| text("cal-acct-username-ph")),
                                        label = Signal::derive_local(|| text("cal-acct-username-label")),
                                    )
                                }
                                column(class = "cal-aux-field") {
                                    text(class = "cal-aux-label") { {move || text("cal-acct-password-label")} }
                                    PasswordField(
                                        value = pass_bind,
                                        compact = true,
                                        placeholder = Signal::derive_local(|| text("cal-acct-password-ph")),
                                        label = Signal::derive_local(|| text("cal-acct-password-label")),
                                    )
                                }
                            })
                        }}
                    })
                }}

                column(class = "cal-aux-field") {
                    text(class = "cal-aux-label") { {move || text("cal-acct-refresh-label")} }
                    NumberInputField(
                        value = refresh_bind,
                        min = 1.0,
                        max = 1440.0,
                        step = 5.0,
                        suffix = Signal::stored_local("min".to_owned()),
                        compact = true,
                        label = Signal::derive_local(|| text("cal-acct-refresh-label")),
                    )
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(move || match mode.get() {
                        AccountDialogMode::CalDav => text("cal-acct-save-and-sync"),
                        AccountDialogMode::Google | AccountDialogMode::Microsoft => {
                            text("cal-acct-connect-browser")
                        }
                        AccountDialogMode::Webcal => text("cal-acct-subscribe"),
                    }),
                    cancel_label = Signal::derive_local(|| text("cal-cancel")),
                    disabled = disabled,
                )
            }
        }
    }
}
