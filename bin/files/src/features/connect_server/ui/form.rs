use std::cell::Cell;
use std::rc::Rc;

use gds::i18n;
use gds::service::remote::{Address, Credentials, Protocol};
use gds::ui::IconButtonProps;
use gds::ui::button::{ButtonProps, ButtonVariant};
use gds::ui::icon::{IconName, IconProps};
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, Owner, RenderEffect, RwSignal, Signal, on_cleanup_local};
use zgui::view::{EventCx, current_host, events, install_stylesheet};
use zgui::vocab::{Key, NamedKey};
use zgui::{component, css, view};
use zgui_ui::{CheckboxProps, Checked, InputProps, LabelProps};
use zgui_ui_primitives::Binding;

use super::super::model::{DEFAULT_SFTP_PORT, DEFAULT_SMB_PORT, Details, Error, Request};

const FORM_SHEET: &str = "gds-files-connect-form";
const FORM_CSS: &str = css!(
    r#"
    .gds-connect-form {
        display: flex;
        flex-direction: column;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-connect-form__header {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
    }

    .gds-connect-form__row {
        display: flex;
        flex-direction: row;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-connect-form__host {
        flex: 1 1 0%;
        min-width: 0;
    }

    .gds-connect-form__port {
        width: 100px;
        flex-shrink: 0;
    }

    .gds-connect-form__field {
        display: flex;
        flex-direction: column;
        gap: 4px;
        min-width: 0;
    }

    .gds-connect-form__label {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-connect-form__methods {
        display: flex;
        flex-direction: row;
        flex-wrap: wrap;
        gap: 6px;
    }

    .gds-connect-form__methods [data-selected="true"],
    .gds-connect-form__methods [data-selected="true"]:hover,
    .zui-button.gds-connect-form__method[data-selected="true"],
    .zui-button.gds-connect-form__method[data-selected="true"]:hover {
        background-color: var(--gds-selection);
        color: var(--gds-selection-foreground);
        border-color: transparent;
    }

    .gds-connect-form__protocol-choice {
        width: 100%;
        height: auto;
        padding: 12px;
        justify-content: flex-start;
    }

    .gds-connect-form__protocol-body {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 12px;
        width: 100%;
        min-width: 0;
    }

    .gds-connect-form__protocol-text {
        display: flex;
        flex-direction: column;
        flex: 1 1 0%;
        min-width: 0;
        gap: 4px;
    }

    .gds-connect-form__protocol-title {
        font-weight: 600;
    }

    .gds-connect-form__protocol-desc {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-connect-form__keyring {
        display: flex;
        flex-direction: column;
        gap: 6px;
        min-width: 0;
    }

    .gds-connect-form__remember {
        display: flex;
        flex-direction: row;
        align-items: center;
        gap: 8px;
        min-width: 0;
    }

    .gds-connect-form__hint {
        font-size: var(--gds-text-xs, 12px);
        color: var(--gds-muted-foreground);
    }

    .gds-connect-form__saved-actions {
        display: flex;
        flex-direction: row;
        align-items: center;
        justify-content: flex-start;
    }
    "#
);

fn install_form_stylesheet() {
    if current_host().is_some() {
        install_stylesheet(FORM_SHEET, FORM_CSS);
    }
}

fn scrub_secret(secret: &mut String) {
    let mut bytes = std::mem::take(secret).into_bytes();
    bytes.fill(0);
    std::hint::black_box(&bytes);
}

fn safe_text_binding(signal: RwSignal<String, LocalStorage>) -> Binding<String> {
    Binding::controlled(
        Signal::derive_local(move || signal.try_get().unwrap_or_default()),
        move |next| {
            let _ = signal.try_set(next);
        },
    )
}

#[derive(Clone, PartialEq)]
pub(super) enum Authentication {
    Agent,
    Password(RwSignal<String, LocalStorage>),
    Key {
        path: RwSignal<String, LocalStorage>,
        passphrase: RwSignal<String, LocalStorage>,
    },
    Guest,
}

impl Authentication {
    fn label(&self, protocol: Protocol) -> &'static str {
        match self {
            Self::Agent => "remote-auth-agent",
            Self::Password(_) if protocol == Protocol::Smb => "remote-auth-user",
            Self::Password(_) => "remote-password",
            Self::Key { .. } => "remote-auth-key",
            Self::Guest => "remote-auth-guest",
        }
    }

    fn same_method(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }

    fn scrub(&self) {
        match self {
            Self::Password(password) => {
                let _ = password.try_update(scrub_secret);
            }
            Self::Key { passphrase, .. } => {
                let _ = passphrase.try_update(scrub_secret);
            }
            Self::Agent | Self::Guest => {}
        }
    }
}

#[derive(Clone, PartialEq)]
pub(in crate::features::connect_server) enum InitialAuth {
    Password,
    Key { path: String },
}

struct FieldsInner {
    owner: Owner,
    protocol: Protocol,
    host: RwSignal<String, LocalStorage>,
    host_node: NodeRef,
    port: RwSignal<String, LocalStorage>,
    path: RwSignal<String, LocalStorage>,
    user: RwSignal<String, LocalStorage>,
    authentication: RwSignal<Authentication, LocalStorage>,
    methods: Vec<Authentication>,
    remember: RwSignal<bool, LocalStorage>,
}

impl Drop for FieldsInner {
    fn drop(&mut self) {
        for method in &self.methods {
            method.scrub();
        }
        let _ = self
            .authentication
            .try_with_untracked(Authentication::scrub);
        self.owner.cleanup();
    }
}

#[derive(Clone)]
struct Fields(Rc<FieldsInner>);

impl PartialEq for Fields {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

struct FormInner {
    owner: Owner,
    saved_address: Option<Address>,
    keyring_available: RwSignal<Option<bool>, LocalStorage>,
    has_saved: RwSignal<bool, LocalStorage>,
    fields: RwSignal<Option<Fields>, LocalStorage>,
}

impl Drop for FormInner {
    fn drop(&mut self) {
        if let Some(fields) = self.fields.try_get_untracked().flatten() {
            fields.dispose();
        }
        self.owner.cleanup();
    }
}

#[derive(Clone)]
pub(in crate::features::connect_server) struct Form(Rc<FormInner>);

impl PartialEq for Form {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Fields {
    fn new(
        parent_owner: &Owner,
        protocol: Protocol,
        address: Option<&Address>,
        initial_auth: Option<&InitialAuth>,
        remember_default: bool,
    ) -> Self {
        let owner = parent_owner.child();
        let user = address.map(Address::username).unwrap_or_default();
        let user = if user.is_empty() && protocol == Protocol::Sftp {
            std::env::var("USER").unwrap_or_default()
        } else {
            user
        };
        owner.with(|| {
            let password = Authentication::Password(RwSignal::new_local(String::new()));
            let (authentication, methods) = match protocol {
                Protocol::Sftp => {
                    let key_path = match initial_auth {
                        Some(InitialAuth::Key { path }) => path.clone(),
                        _ => String::new(),
                    };
                    let key_method = Authentication::Key {
                        path: RwSignal::new_local(key_path),
                        passphrase: RwSignal::new_local(String::new()),
                    };
                    let initial = match initial_auth {
                        Some(InitialAuth::Password) => password.clone(),
                        Some(InitialAuth::Key { .. }) => key_method.clone(),
                        None => Authentication::Agent,
                    };
                    (initial, vec![Authentication::Agent, password, key_method])
                }
                Protocol::Smb => (
                    match initial_auth {
                        Some(InitialAuth::Password) => password.clone(),
                        _ if user.eq_ignore_ascii_case("guest") => Authentication::Guest,
                        _ => password.clone(),
                    },
                    vec![password, Authentication::Guest],
                ),
            };
            Self(Rc::new(FieldsInner {
                owner: owner.clone(),
                protocol,
                host_node: NodeRef::new(),
                host: RwSignal::new_local(
                    address
                        .map(|address| address.host().to_owned())
                        .unwrap_or_default(),
                ),
                port: RwSignal::new_local(
                    address
                        .map(Address::port)
                        .unwrap_or(match protocol {
                            Protocol::Sftp => DEFAULT_SFTP_PORT,
                            Protocol::Smb => DEFAULT_SMB_PORT,
                        })
                        .to_string(),
                ),
                path: RwSignal::new_local(address.map(Address::path).unwrap_or_else(|| {
                    if protocol == Protocol::Sftp {
                        "/".into()
                    } else {
                        String::new()
                    }
                })),
                user: RwSignal::new_local(user),
                authentication: RwSignal::new_local(authentication),
                methods,
                remember: RwSignal::new_local(remember_default),
            }))
        })
    }

    fn dispose(&self) {
        for method in &self.0.methods {
            method.scrub();
        }
        let _ = self
            .0
            .authentication
            .try_with_untracked(Authentication::scrub);
        self.0.owner.cleanup();
    }

    fn request(&self, keyring_available: Option<bool>) -> Result<Request, Error> {
        let authentication = self
            .0
            .authentication
            .try_get_untracked()
            .ok_or(Error::Protocol)?;
        let user = if matches!(authentication, Authentication::Guest) {
            "guest".to_owned()
        } else {
            self.0.user.try_get_untracked().unwrap_or_default()
        };
        if user.is_empty() {
            return Err(Error::User);
        }
        let address = Details {
            protocol: self.0.protocol,
            host: self.0.host.try_get_untracked().unwrap_or_default(),
            port: self.0.port.try_get_untracked().unwrap_or_default(),
            user,
            path: self.0.path.try_get_untracked().unwrap_or_default(),
        }
        .address()?;
        let can_remember = matches!(
            authentication,
            Authentication::Password(_) | Authentication::Key { .. }
        );
        let credentials = match authentication {
            Authentication::Agent | Authentication::Guest => Credentials::default(),
            Authentication::Password(password) => Credentials {
                password: password.try_get_untracked().unwrap_or_default(),
                ..Default::default()
            },
            Authentication::Key { path, passphrase } => {
                let path = std::path::PathBuf::from(path.try_get_untracked().unwrap_or_default());
                if !path.is_absolute() {
                    return Err(Error::Key);
                }
                let passphrase = passphrase.try_get_untracked().unwrap_or_default();
                Credentials {
                    private_key: Some(path),
                    key_passphrase: (!passphrase.is_empty()).then_some(passphrase),
                    ..Default::default()
                }
            }
        };
        let remember = can_remember
            && keyring_available != Some(false)
            && self.0.remember.try_get_untracked().unwrap_or(false);
        Ok(Request {
            address,
            credentials,
            remember,
        })
    }

    fn view(
        &self,
        auto_focus: bool,
        keyring_available: RwSignal<Option<bool>, LocalStorage>,
        has_saved: RwSignal<bool, LocalStorage>,
        choose_protocol: impl Fn() + 'static,
        submit: Rc<dyn Fn()>,
        forget: Rc<dyn Fn()>,
    ) -> AnyView {
        install_form_stylesheet();
        let host_node = self.0.host_node;
        if auto_focus {
            let focus_effect = RenderEffect::new(move |prev: Option<bool>| {
                let mounted = host_node.get().is_some();
                if mounted && prev != Some(true) {
                    host_node.focus();
                    host_node.select_all();
                }
                mounted
            });
            on_cleanup_local(move || drop(focus_effect));
        }

        let auth = self.0.authentication;
        let remember_sig = self.0.remember;
        let protocol = self.0.protocol;
        let (protocol_label, path_label, user_label) = match protocol {
            Protocol::Sftp => ("SFTP", "remote-folder", "remote-username"),
            Protocol::Smb => ("SMB", "remote-share-path", "remote-smb-user"),
        };

        let methods_view = self
            .0
            .methods
            .iter()
            .map(move |method| {
                let for_click = method.clone();
                let for_selected = method.clone();
                let label = i18n::text(method.label(protocol));
                let active = Signal::derive_local(move || {
                    auth.try_with(|c| c.same_method(&for_selected))
                        .unwrap_or(false)
                });
                view! {
                    Button(
                        variant = ButtonVariant::Outline,
                        class = "gds-connect-form__method",
                        active = active,
                        a11y:selected = active,
                        attr:data-selected = move || active.get().then(|| "true".to_owned()),
                        on:click = move |_| {
                            let _ = auth.try_set(for_click.clone());
                        },
                    ) {{label}}
                }
                .into_view()
            })
            .collect::<Vec<_>>();

        let host_sig = self.0.host;
        let port_sig = self.0.port;
        let path_sig = self.0.path;
        let user_sig = self.0.user;
        let composing = Rc::new(Cell::new(false));
        let ime_start = Rc::clone(&composing);
        let ime_preedit = Rc::clone(&composing);
        let ime_commit = Rc::clone(&composing);
        let ime_end = Rc::clone(&composing);
        let make_enter_handler = {
            let composing = Rc::clone(&composing);
            move |submit_fn: Rc<dyn Fn()>| {
                let composing = Rc::clone(&composing);
                move |ev: &mut EventCx<'_, events::KeyDown>| {
                    if !composing.get()
                        && ev.key == Key::Named(NamedKey::Enter)
                        && ev.modifiers.is_empty()
                    {
                        ev.prevent_default();
                        submit_fn();
                    }
                }
            }
        };
        let on_host_key = make_enter_handler(submit.clone());
        let on_port_key = make_enter_handler(submit.clone());
        let on_path_key = make_enter_handler(submit.clone());

        let render_remember_controls = move || {
            let box_ref = NodeRef::new();
            let label_ref = NodeRef::new();
            let disabled =
                Signal::derive_local(move || keyring_available.try_get().flatten() == Some(false));
            let checked = Binding::controlled(
                Signal::derive_local(move || {
                    if remember_sig.try_get().unwrap_or(false)
                        && keyring_available.try_get().flatten() != Some(false)
                    {
                        Checked::Yes
                    } else {
                        Checked::No
                    }
                }),
                move |next: Checked| {
                    let _ = remember_sig.try_set(matches!(next, Checked::Yes));
                },
            );
            view! {
                column(class = "gds-connect-form__keyring") {
                    row(class = "gds-connect-form__remember") {
                        Checkbox(
                            node_ref = box_ref,
                            checked = checked,
                            disabled = disabled,
                            labelled_by = label_ref,
                        )
                        Label(node_ref = label_ref, control = box_ref) {
                            {i18n::text("remote-remember-credentials")}
                        }
                    }
                    {move || {
                        (keyring_available.try_get().flatten() == Some(false)).then(|| {
                            view! {
                                text(class = "gds-connect-form__hint") {
                                    {i18n::text("remote-keyring-unavailable")}
                                }
                            }
                            .into_view()
                        })
                    }}
                }
            }
        };

        AnyView::new(view! {
            column(
                class = "gds-connect-form",
                on:ime_start = move |_| ime_start.set(true),
                on:ime_preedit = move |ev: &mut EventCx<'_, events::ImePreedit>| ime_preedit.set(ev.is_composing()),
                on:ime_commit = move |_| ime_commit.set(false),
                on:ime_end = move |_| ime_end.set(false),
            ) {
                row(class = "gds-connect-form__header") {
                    IconButton(
                        icon = IconName::ArrowLeft,
                        label = i18n::text("remote-change-protocol"),
                        on:click = move |_| choose_protocol(),
                    ) {}
                    text(class = "gds-connect-form__protocol-title") {{protocol_label}}
                }
                row(class = "gds-connect-form__row") {
                    box(class = "gds-connect-form__host") {
                        FormField(label = i18n::text("remote-host")) {
                            Input(
                                value = safe_text_binding(host_sig),
                                node_ref = host_node,
                                placeholder = "server.example.com",
                                on:key_down = on_host_key,
                            )
                        }
                    }
                    box(class = "gds-connect-form__port") {
                        FormField(label = i18n::text("remote-port")) {
                            Input(
                                value = safe_text_binding(port_sig),
                                on:key_down = on_port_key,
                            )
                        }
                    }
                }
                FormField(label = i18n::text(path_label)) {
                    Input(
                        value = safe_text_binding(path_sig),
                        on:key_down = on_path_key,
                    )
                }
                column(class = "gds-connect-form__field") {
                    text(class = "gds-connect-form__label") {{i18n::text("remote-authentication")}}
                    row(class = "gds-connect-form__methods") {
                        {methods_view}
                    }
                }
                {move || {
                    let submit_inner = submit.clone();
                    match auth.try_get().unwrap_or(Authentication::Guest) {
                        Authentication::Agent => {
                            let on_user_key = make_enter_handler(submit_inner);
                            AnyView::new(view! {
                                FormField(label = i18n::text(user_label)) {
                                    Input(
                                        value = safe_text_binding(user_sig),
                                        on:key_down = on_user_key,
                                    )
                                }
                            })
                        }
                        Authentication::Password(password) => {
                            let on_user_key = make_enter_handler(submit_inner.clone());
                            let on_pw_key = make_enter_handler(submit_inner);
                            let remember_controls = render_remember_controls();
                            AnyView::new(view! {
                                column(class = "gds-connect-form") {
                                    FormField(label = i18n::text(user_label)) {
                                        Input(
                                            value = safe_text_binding(user_sig),
                                            on:key_down = on_user_key,
                                        )
                                    }
                                    FormField(label = i18n::text("remote-password")) {
                                        Input(
                                            value = safe_text_binding(password),
                                            secure = true,
                                            on:key_down = on_pw_key,
                                        )
                                    }
                                    {remember_controls}
                                }
                            })
                        }
                        Authentication::Key { path, passphrase } => {
                            let on_user_key = make_enter_handler(submit_inner.clone());
                            let on_path_key = make_enter_handler(submit_inner.clone());
                            let on_pass_key = make_enter_handler(submit_inner);
                            let remember_controls = render_remember_controls();
                            AnyView::new(view! {
                                column(class = "gds-connect-form") {
                                    FormField(label = i18n::text(user_label)) {
                                        Input(
                                            value = safe_text_binding(user_sig),
                                            on:key_down = on_user_key,
                                        )
                                    }
                                    FormField(label = i18n::text("remote-auth-key")) {
                                        Input(
                                            value = safe_text_binding(path),
                                            placeholder = "/home/user/.ssh/id_ed25519",
                                            on:key_down = on_path_key,
                                        )
                                    }
                                    FormField(label = i18n::text("remote-passphrase")) {
                                        Input(
                                            value = safe_text_binding(passphrase),
                                            secure = true,
                                            on:key_down = on_pass_key,
                                        )
                                    }
                                    {remember_controls}
                                }
                            })
                        }
                        Authentication::Guest => AnyView::new(()),
                    }
                }}
                {move || {
                    let forget_click = forget.clone();
                    has_saved.try_get().unwrap_or(false).then(|| {
                        view! {
                            row(class = "gds-connect-form__saved-actions") {
                                Button(
                                    variant = ButtonVariant::Ghost,
                                    icon = IconName::Trash,
                                    on:click = move |_| forget_click(),
                                ) {{i18n::text("remote-forget-credentials")}}
                            }
                        }
                        .into_view()
                    })
                }}
            }
        })
    }
}

#[component]
fn FormField(#[prop(into)] label: String, children: Children) -> impl IntoView {
    view! {
        column(class = "gds-connect-form__field") {
            text(class = "gds-connect-form__label") {{label}}
            {children.into_view_once()}
        }
    }
}

impl Form {
    pub fn new(
        address: Option<Address>,
        keyring_available: Option<bool>,
        has_saved: bool,
        initial_auth: Option<InitialAuth>,
    ) -> Self {
        let parent_owner = Owner::current().expect("connection form belongs to a window");
        let owner = parent_owner.child();
        owner.with(|| {
            let fields = address.as_ref().map(|address| {
                Fields::new(
                    &owner,
                    address.protocol(),
                    Some(address),
                    initial_auth.as_ref(),
                    has_saved,
                )
            });
            Self(Rc::new(FormInner {
                owner: owner.clone(),
                saved_address: address,
                keyring_available: RwSignal::new_local(keyring_available),
                has_saved: RwSignal::new_local(has_saved),
                fields: RwSignal::new_local(fields),
            }))
        })
    }

    pub fn dispose(&self) {
        if let Some(fields) = self.0.fields.try_get_untracked().flatten() {
            fields.dispose();
        }
        let _ = self.0.fields.try_set(None);
        self.0.owner.cleanup();
    }

    pub fn clear_fields(&self) {
        let previous = self.0.fields.try_get_untracked().flatten();
        let _ = self.0.fields.try_set(None);
        if let Some(fields) = previous {
            fields.dispose();
        }
    }

    pub fn select_protocol(&self, protocol: Protocol) {
        let previous = self.0.fields.try_get_untracked().flatten();
        let next = Fields::new(&self.0.owner, protocol, None, None, false);
        let _ = self.0.fields.try_set(Some(next));
        if let Some(fields) = previous {
            fields.dispose();
        }
    }

    pub fn selected_protocol_untracked(&self) -> Option<Protocol> {
        self.0
            .fields
            .try_get_untracked()
            .flatten()
            .map(|fields| fields.0.protocol)
    }

    pub fn set_keyring_available(&self, available: bool) {
        let _ = self.0.keyring_available.try_set(Some(available));
    }

    pub fn set_has_saved(&self, saved: bool) {
        let _ = self.0.has_saved.try_set(saved);
        if !saved && let Some(fields) = self.0.fields.try_get_untracked().flatten() {
            let _ = fields.0.remember.try_set(false);
        }
    }

    pub fn saved_address(&self) -> Option<Address> {
        self.0.saved_address.clone()
    }

    pub fn ready(&self) -> bool {
        self.0.fields.try_with(Option::is_some).unwrap_or(false)
    }

    pub fn request(&self) -> Result<Request, Error> {
        self.0
            .fields
            .try_get_untracked()
            .flatten()
            .ok_or(Error::Protocol)?
            .request(self.0.keyring_available.try_get_untracked().flatten())
    }

    #[cfg(test)]
    pub(super) fn secret_signals_for_test(
        &self,
    ) -> Option<(
        Option<RwSignal<String, LocalStorage>>,
        Option<RwSignal<String, LocalStorage>>,
    )> {
        let fields = self.0.fields.try_get_untracked().flatten()?;
        let mut password = None;
        let mut passphrase = None;
        for method in &fields.0.methods {
            match method {
                Authentication::Password(sig) => password = Some(*sig),
                Authentication::Key {
                    passphrase: sig, ..
                } => passphrase = Some(*sig),
                Authentication::Agent | Authentication::Guest => {}
            }
        }
        Some((password, passphrase))
    }

    #[cfg(test)]
    pub(super) fn populate_password_for_test(&self, host: &str, user: &str, pw: &str) {
        if let Some(fields) = self.0.fields.try_get_untracked().flatten() {
            let _ = fields.0.host.try_set(host.to_owned());
            let _ = fields.0.user.try_set(user.to_owned());
            for method in &fields.0.methods {
                if let Authentication::Password(sig) = method {
                    let _ = sig.try_set(pw.to_owned());
                    let _ = fields.0.authentication.try_set(method.clone());
                }
            }
        }
    }

    pub fn view(
        &self,
        auto_focus: bool,
        submit: impl Fn() + 'static,
        forget: impl Fn() + 'static,
    ) -> AnyView {
        install_form_stylesheet();
        let submit: Rc<dyn Fn()> = Rc::new(submit);
        let forget: Rc<dyn Fn()> = Rc::new(forget);
        let fields = self.0.fields;
        let keyring_available = self.0.keyring_available;
        let has_saved = self.0.has_saved;
        let form = self.clone();
        AnyView::new(move || match fields.try_get().flatten() {
            Some(current) => {
                let clear_form = form.clone();
                current.view(
                    auto_focus,
                    keyring_available,
                    has_saved,
                    move || clear_form.clear_fields(),
                    submit.clone(),
                    forget.clone(),
                )
            }
            None => {
                let options = [
                    (Protocol::Sftp, "SFTP", "remote-sftp-description"),
                    (Protocol::Smb, "SMB", "remote-smb-description"),
                ]
                .into_iter()
                .map(|(protocol, label, description)| {
                    let pick_form = form.clone();
                    view! {
                        Button(
                            variant = ButtonVariant::Ghost,
                            class = "gds-connect-form__protocol-choice",
                            a11y:label = label,
                            on:click = move |_| pick_form.select_protocol(protocol),
                        ) {
                            row(class = "gds-connect-form__protocol-body") {
                                column(class = "gds-connect-form__protocol-text") {
                                    text(class = "gds-connect-form__protocol-title") {{label}}
                                    text(class = "gds-connect-form__protocol-desc") {{i18n::text(description)}}
                                }
                                Icon(name = IconName::ChevronRight)
                            }
                        }
                    }
                    .into_view()
                })
                .collect::<Vec<_>>();
                AnyView::new(view! {
                    column(class = "gds-connect-form") {
                        text(class = "gds-connect-form__label") {{i18n::text("remote-choose-protocol")}}
                        {options}
                    }
                })
            }
        })
    }
}
