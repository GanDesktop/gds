use super::*;
use crate::shared::network::{Mode, Network, ProxyLogin};
use ashpd::desktop::{ResponseError, file_chooser::SelectedFiles};

#[derive(Clone, Copy)]
pub(super) struct Fields {
    mode: RwSignal<Mode>,
    host: RwSignal<String>,
    port: RwSignal<String>,
    auth: RwSignal<bool>,
    user: RwSignal<String>,
    password: RwSignal<String>,
    ca: RwSignal<String>,
}

const MODES: [(Mode, &str, &str); 5] = [
    (Mode::System, "system", "mail-network-system"),
    (Mode::Direct, "direct", "mail-network-direct"),
    (Mode::Http, "http", "mail-network-http"),
    (Mode::Https, "https", "mail-network-https"),
    (Mode::Socks5, "socks5", "mail-network-socks"),
];

impl Fields {
    pub fn new(value: Network) -> Self {
        Self {
            mode: RwSignal::new(value.mode),
            host: RwSignal::new(value.host),
            port: RwSignal::new(if value.port == 0 {
                "8080".into()
            } else {
                value.port.to_string()
            }),
            auth: RwSignal::new(value.authenticated),
            user: RwSignal::new(String::new()),
            password: RwSignal::new(String::new()),
            ca: RwSignal::new(
                value
                    .ca_file
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default(),
            ),
        }
    }
    pub fn settings(self) -> Result<Network> {
        let mode = self.mode.get_untracked();
        let manual = !matches!(mode, Mode::System | Mode::Direct);
        let network = Network {
            mode,
            host: if manual {
                self.host.get_untracked().trim().into()
            } else {
                String::new()
            },
            port: if manual {
                self.port
                    .get_untracked()
                    .trim()
                    .parse()
                    .context(text("mail-account-invalid-port"))?
            } else {
                0
            },
            authenticated: manual && self.auth.get_untracked(),
            ca_file: Some(self.ca.get_untracked())
                .filter(|s| !s.trim().is_empty())
                .map(|s| s.trim().into()),
        };
        network.validate()?;
        Ok(network)
    }
    pub fn login(self) -> Option<ProxyLogin> {
        if !self.auth.get_untracked()
            || matches!(self.mode.get_untracked(), Mode::Direct | Mode::System)
        {
            return None;
        }
        let user = self.user.get_untracked();
        let password = self.password.get_untracked();
        (!user.is_empty() || !password.is_empty()).then_some(ProxyLogin { user, password })
    }
    fn choose(self, page: Page) {
        let title = text("mail-network-choose-ca");
        let task = gds::app::Gds::current().tasks().scope().spawn_named(
            "Choose trusted CA bundle",
            async move {
                let request = SelectedFiles::open_file()
                    .title(title.as_str())
                    .multiple(false)
                    .send()
                    .await?;
                match request.response() {
                    Ok(files) => Ok(Some(
                        url::Url::parse(
                            files
                                .uris()
                                .first()
                                .context("No certificate bundle selected")?
                                .as_str(),
                        )?
                        .to_file_path()
                        .map_err(|()| anyhow::anyhow!("Choose a local certificate file"))?,
                    )),
                    Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(None),
                    Err(e) => Err(anyhow::Error::from(e)),
                }
            },
        );
        let owner = Owner::current();
        if let Some(owner) = owner {
            owner.with(|| {
                drop(zgui::task::spawn_local(async move {
                    match task.await.map_err(anyhow::Error::from).and_then(|r| r) {
                        Ok(Some(path)) => {
                            self.ca.try_set(path.to_string_lossy().into_owned());
                        }
                        Ok(None) => {}
                        Err(e) => {
                            page.notice.try_set(e.to_string());
                        }
                    }
                }))
            });
        }
    }
    pub fn view(self, page: Page) -> AnyView {
        let select = Binding::controlled(
            Signal::derive_local(move || {
                MODES
                    .iter()
                    .find(|(mode, _, _)| *mode == self.mode.get())
                    .expect("every network mode has a corresponding select item")
                    .1
                    .to_owned()
            }),
            move |value: String| {
                if let Some((mode, _, _)) = MODES.iter().find(|(_, key, _)| *key == value) {
                    if matches!(self.port.get_untracked().as_str(), "8080" | "443" | "1080") {
                        self.port.set(
                            match mode {
                                Mode::Https => "443",
                                Mode::Socks5 => "1080",
                                _ => "8080",
                            }
                            .into(),
                        );
                    }
                    self.mode.set(*mode);
                }
            },
        );
        let route_label = NodeRef::new();
        let route_options: Vec<SelectOption> = MODES
            .into_iter()
            .map(|(_, key, label)| SelectOption::new(key, text(label)))
            .collect();
        AnyView::new(view! {column(class="mail-account-section-box"){
            FormField(
                label = text("mail-network-route"),
                label_ref = route_label,
                class = "mail-account-field",
            ) {
                SelectField(
                    value = select,
                    options = route_options,
                    labelled_by = route_label,
                    label = text("mail-network-route"),
                    class = "mail-account-select",
                )
            }
            {move||(!matches!(self.mode.get(),Mode::Direct|Mode::System)).then(||AnyView::new(view!{column(class="mail-account-section-box"){
                row(class="mail-account-pair"){
                    column(class="mail-account-host"){{field("mail-network-host",self.host,false)}}
                    column(class="mail-account-port"){{field("mail-account-port",self.port,false)}}
                }
                Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,class="mail-account-action",toggled=Signal::derive_local(move||self.auth.get()),on:click=move |_|self.auth.update(|v| *v = !*v)){{text("mail-network-credentials")}}
                {move||self.auth.get().then(||AnyView::new(view!{column(class="mail-account-section-box"){
                    {field("mail-network-user",self.user,false)}
                    {field("mail-network-password",self.password,true)}
                    text(class="mail-account-secondary"){{text("mail-network-keep")}}
                }}))}
            }}))}
            {field("mail-network-ca",self.ca,false)}
            Button(size=ButtonSize::Sm,variant=ButtonVariant::Outline,class="mail-account-action",on:click=move |_|self.choose(page)){{text("mail-network-choose-ca")}}
            text(class="mail-account-secondary"){{text("mail-network-trust-info")}}
        }})
    }
}
