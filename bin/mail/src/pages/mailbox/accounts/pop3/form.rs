use super::super::form::field;
use super::{Manager, Route, text};
use crate::{
    entities::{
        accounts::{Endpoint, Security},
        pop3::{Settings, Source},
    },
    features::transport::pop3,
};
use anyhow::{Context, Result};
use gds::ui::{
    FormFieldProps, SelectFieldProps, SelectOption,
    button::{ButtonProps, ButtonSize},
};
use zgui::prelude::*;
use zgui_ui_primitives::Binding;

pub(super) fn view(m: Manager, previous: Option<Source>) -> AnyView {
    let old = previous.as_ref();
    let name = RwSignal::new(old.map(|p| p.settings.name.clone()).unwrap_or_default());
    let host = RwSignal::new(
        old.map(|p| p.settings.endpoint.host.clone())
            .unwrap_or_default(),
    );
    let user = RwSignal::new(
        old.map(|p| p.settings.endpoint.user.clone())
            .unwrap_or_default(),
    );
    let port = RwSignal::new(old.map_or(995, |p| p.settings.endpoint.port).to_string());
    let mode = RwSignal::new(old.map_or(Security::Tls, |p| p.settings.endpoint.security));
    let window = RwSignal::new(old.map_or(50, |p| p.settings.window).to_string());
    let days = RwSignal::new(
        old.and_then(|p| p.settings.keep_days)
            .map(|n| n.to_string())
            .unwrap_or_default(),
    );
    let password = RwSignal::new(String::new());
    let select = Binding::controlled(
        Signal::derive_local(move || mode.get().wire().to_owned()),
        move |s: String| {
            let selected = match s.as_str() {
                "plain-local" => Security::PlainLocal,
                "starttls" => Security::Starttls,
                _ => Security::Tls,
            };
            let standard = |s| if s == Security::Tls { "995" } else { "110" };
            if port.get_untracked() == standard(mode.get_untracked()) {
                port.set(standard(selected).to_owned());
            }
            mode.set(selected)
        },
    );
    let id = old.map(|s| s.id);
    let previous = StoredValue::new_local(previous);
    let save = move || {
        let build = || -> Result<Settings> {
            Ok(Settings {
                name: name.get_untracked(),
                endpoint: Endpoint {
                    host: host.get_untracked(),
                    user: user.get_untracked(),
                    port: port
                        .get_untracked()
                        .trim()
                        .parse()
                        .context(text("mail-account-invalid-port"))?,
                    security: mode.get_untracked(),
                },
                window: window
                    .get_untracked()
                    .trim()
                    .parse()
                    .context(text("mail-pop-window"))?,
                keep_days: days
                    .with_untracked(|d| {
                        if d.trim().is_empty() {
                            Ok(None)
                        } else {
                            d.trim().parse::<u16>().map(Some)
                        }
                    })
                    .context(text("mail-pop-retention"))?,
            })
        };
        match build() {
            Err(e) => m.page.notice.set(format!("{e:#}")),
            Ok(settings) => {
                let old = previous.get_value();
                let secret = password.get_untracked();
                m.page.task(
                    "Save POP3 account",
                    move || pop3::save(old.as_ref(), settings, secret),
                    move |p| m.load(Route::Details(p.id)),
                );
            }
        }
    };
    let security_label = NodeRef::new();
    let security_options = vec![
        SelectOption::new("tls", "TLS"),
        SelectOption::new("starttls", "STARTTLS"),
        SelectOption::new("plain-local", text("mail-account-local")),
    ];
    let body = AnyView::new(view! {column(class="mail-accounts-body"){
        {field("mail-pop-name",name,false)}
        {id.is_none().then(||AnyView::new(view!{column(class="mail-accounts-body"){
            {field("mail-pop-host",host,false)}
            row(class="mail-account-pair"){
                FormField(
                    label = text("mail-pop-security"),
                    label_ref = security_label,
                    class = "mail-account-field mail-account-host",
                ) {
                    SelectField(
                        value = select,
                        options = security_options,
                        labelled_by = security_label,
                        label = text("mail-pop-security"),
                        class = "mail-account-select",
                    )
                }
                box(class="mail-account-port"){{field("mail-pop-port",port,false)}}
            }
            {field("mail-pop-user",user,false)}
        }}))}
        {field(if id.is_some(){"mail-pop-password-edit"}else{"mail-pop-password"},password,true)}
        {field("mail-pop-window",window,false)}
        {field("mail-pop-retention",days,false)}
    }});
    let actions = AnyView::new(
        view! {Button(size=ButtonSize::Sm,disabled=Signal::derive_local(move||m.page.busy.get()),on:click=move |_|save()){{text("mail-pop-save")}}},
    );
    m.page.screen(
        text(if id.is_some() {
            "mail-pop-configure"
        } else {
            "mail-pop-add"
        }),
        Some(move || m.go(id.map_or(Route::List, Route::Details))),
        Some(actions),
        body,
    )
}
