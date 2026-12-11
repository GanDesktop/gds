//! Public connection policy and the shared entry point for isolated network workers.
pub(crate) mod dav;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, process::Command};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Mode {
    #[default]
    System,
    Direct,
    Http,
    Https,
    Socks5,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Network {
    pub mode: Mode,
    pub host: String,
    pub port: u16,
    pub authenticated: bool,
    /// Additional PEM trust anchors. System roots and hostname verification stay enabled.
    pub ca_file: Option<PathBuf>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProxyLogin {
    pub user: String,
    pub password: String,
}

impl ProxyLogin {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            !self.user.is_empty()
                && !self.password.is_empty()
                && !self.user.contains(':')
                && self.user.len() <= 255
                && self.password.len() <= 255
                && !self
                    .user
                    .chars()
                    .chain(self.password.chars())
                    .any(char::is_control),
            "Enter a proxy username and password without control characters"
        );
        Ok(())
    }
}

impl Network {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
    pub fn validate(&self) -> Result<()> {
        if matches!(self.mode, Mode::System | Mode::Direct) {
            ensure!(
                self.host.is_empty() && self.port == 0 && !self.authenticated,
                "Select a manual proxy to specify a proxy server"
            );
        } else {
            let name = self.host.trim();
            ensure!(
                name == self.host
                    && !name.is_empty()
                    && !name
                        .chars()
                        .any(|c| c.is_control() || c.is_whitespace() || "/?#@%\\".contains(c))
                    && (name.parse::<std::net::IpAddr>().is_ok() || url::Host::parse(name).is_ok())
                    && self.port > 0,
                "Enter a proxy hostname and port; put credentials in the separate fields"
            );
        }
        if let Some(path) = &self.ca_file {
            ensure!(
                path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0),
                "Choose an absolute PEM certificate bundle path"
            );
        }
        Ok(())
    }
    pub fn same_proxy(&self, other: &Self) -> bool {
        self.authenticated
            && other.authenticated
            && self.mode == other.mode
            && self.host.eq_ignore_ascii_case(&other.host)
            && self.port == other.port
    }
    pub fn configure(&self, command: &mut Command, login: Option<&ProxyLogin>) -> Result<()> {
        self.validate()?;
        command
            .env("GDS_MAIL_NETWORK", serde_json::to_string(self)?)
            .env_remove("GDS_MAIL_PROXY_LOGIN");
        if self.authenticated {
            let login =
                login.ok_or_else(|| anyhow::anyhow!("Enter credentials for the selected proxy"))?;
            login.validate()?;
            command.env("GDS_MAIL_PROXY_LOGIN", serde_json::to_string(login)?);
        }
        // Some helpers otherwise clear their environment. Preserve the platform's
        // resolver, proxy bypass list and system trust sources for these workers.
        for key in [
            "https_proxy",
            "http_proxy",
            "all_proxy",
            "no_proxy",
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "NO_PROXY",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "XDG_CURRENT_DESKTOP",
            "XDG_CONFIG_HOME",
            "XDG_DATA_DIRS",
            "GSETTINGS_SCHEMA_DIR",
            "GSETTINGS_BACKEND",
            "GIO_EXTRA_MODULES",
            "GIO_USE_PROXY_RESOLVER",
            "GDS_MAIL_GIO_LIBRARY",
            "XDG_CONFIG_DIRS",
            "HOME",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        Ok(())
    }
}
pub(crate) fn python(script: &str) -> String {
    format!(
        "{}\n{}\n{}",
        include_str!("network/proxy.py"),
        include_str!("network/routing.py"),
        script
    )
}

#[derive(Clone, Default)]
pub(crate) struct Route {
    pub network: Network,
    pub login: Option<ProxyLogin>,
}
impl Route {
    pub fn configure(&self, cmd: &mut Command) -> Result<()> {
        self.network.configure(cmd, self.login.as_ref())
    }
}
