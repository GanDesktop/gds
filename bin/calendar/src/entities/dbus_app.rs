//! Freedesktop `org.freedesktop.Application` D-Bus single-instance activation service & client.
//!
//! Exposes `io.github.GanDesktop.GdsCalendar` at `/io/github/GanDesktop/GdsCalendar` using `zbus`,
//! forwarding `Activate`, `Open` (`.ics` / `webcal://` URIs), and `ActivateAction` (`new-event`,
//! `today`) along with Wayland `xdg-activation-v1` tokens over a Tokio `mpsc` channel.
//! Intentionally never claims `org.gnome.Shell.CalendarServer` or raises windows without a token.
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use tokio::sync::mpsc;
use zbus::zvariant::{OwnedValue, Str, Value};

pub const APP_BUS_NAME: &str = "io.github.GanDesktop.GdsCalendar";
pub const APP_OBJECT_PATH: &str = "/io/github/GanDesktop/GdsCalendar";
pub const FREEDESKTOP_APP_INTERFACE: &str = "org.freedesktop.Application";

/// Named `.desktop` action triggered via `org.freedesktop.Application.ActivateAction`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DesktopAction {
    NewEvent,
    Today,
    Custom(String),
}

impl DesktopAction {
    #[must_use]
    pub fn from_action_name(name: &str) -> Self {
        match name {
            "new-event" => Self::NewEvent,
            "today" => Self::Today,
            other => Self::Custom(other.to_owned()),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::NewEvent => "new-event",
            Self::Today => "today",
            Self::Custom(name) => name.as_str(),
        }
    }
}

/// Incoming activation event emitted by [`DesktopApplicationService`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopActivation {
    ActivateWindow {
        activation_token: Option<String>,
    },
    OpenUris {
        uris: Vec<String>,
        activation_token: Option<String>,
    },
    TriggerAction {
        action: DesktopAction,
        parameter: Vec<String>,
        activation_token: Option<String>,
    },
}

/// Outcome of attempting to delegate a second launch to an existing running instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegateOutcome {
    Forwarded,
    NotRunning,
}

#[derive(Debug, thiserror::Error)]
pub enum DbusAppError {
    #[error("D-Bus error: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("application bus name {APP_BUS_NAME} is already owned by another instance")]
    NameAlreadyOwned,
}

/// Keeps the session D-Bus connection and exported `org.freedesktop.Application` object alive.
pub struct DbusAppRegistration {
    _connection: zbus::Connection,
    pub events: mpsc::UnboundedReceiver<DesktopActivation>,
}

/// `zbus` object implementing `org.freedesktop.Application`.
pub struct DesktopApplicationService {
    sender: mpsc::UnboundedSender<DesktopActivation>,
}

impl DesktopApplicationService {
    #[must_use]
    pub fn new() -> (Self, mpsc::UnboundedReceiver<DesktopActivation>) {
        let (sender, receiver) = mpsc::unbounded_channel();
        (Self { sender }, receiver)
    }
}

#[zbus::interface(name = "org.freedesktop.Application")]
impl DesktopApplicationService {
    fn activate(&self, platform_data: HashMap<String, OwnedValue>) {
        let activation_token = extract_activation_token(&platform_data);
        let _ = self
            .sender
            .send(DesktopActivation::ActivateWindow { activation_token });
    }

    fn open(&self, uris: Vec<String>, platform_data: HashMap<String, OwnedValue>) {
        let activation_token = extract_activation_token(&platform_data);
        let _ = self.sender.send(DesktopActivation::OpenUris {
            uris,
            activation_token,
        });
    }

    fn activate_action(
        &self,
        action_name: String,
        parameter: Vec<OwnedValue>,
        platform_data: HashMap<String, OwnedValue>,
    ) {
        let activation_token = extract_activation_token(&platform_data);
        let params: Vec<String> = parameter
            .iter()
            .filter_map(|val| val.downcast_ref::<Str<'_>>().ok().map(|s| s.to_string()))
            .collect();
        let _ = self.sender.send(DesktopActivation::TriggerAction {
            action: DesktopAction::from_action_name(&action_name),
            parameter: params,
            activation_token,
        });
    }
}

/// Reads `XDG_ACTIVATION_TOKEN` (falling back to `DESKTOP_STARTUP_ID`) from the process environment.
#[must_use]
pub fn activation_token_from_env() -> Option<String> {
    std::env::var("XDG_ACTIVATION_TOKEN")
        .or_else(|_| std::env::var("DESKTOP_STARTUP_ID"))
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// Registers `io.github.GanDesktop.GdsCalendar` on the user's D-Bus session bus and exports
/// `/io/github/GanDesktop/GdsCalendar` implementing `org.freedesktop.Application`.
///
/// # Errors
///
/// Fails if no session D-Bus is reachable or another instance already owns the bus name.
pub async fn register_session_application() -> Result<DbusAppRegistration, DbusAppError> {
    let (service, events) = DesktopApplicationService::new();
    let connection = zbus::connection::Builder::session()?
        .serve_at(APP_OBJECT_PATH, service)?
        .build()
        .await?;

    let flags = zbus::fdo::RequestNameFlags::DoNotQueue;
    let reply = connection
        .request_name_with_flags(APP_BUS_NAME, flags.into())
        .await?;
    if matches!(reply, zbus::fdo::RequestNameReply::Exists) {
        return Err(DbusAppError::NameAlreadyOwned);
    }
    Ok(DbusAppRegistration {
        _connection: connection,
        events,
    })
}

/// Checks if another instance owns [`APP_BUS_NAME`] on the session bus and forwards `uris`,
/// `action`, or a plain `Activate` call with Wayland `activation-token`.
///
/// Returns [`DelegateOutcome::NotRunning`] cleanly when no session bus exists or no primary
/// instance is currently running.
///
/// # Errors
///
/// Fails only if a running instance was found on the session bus and the D-Bus method call failed.
pub async fn try_delegate_to_running_instance(
    uris: &[String],
    action: Option<&str>,
    activation_token: Option<&str>,
) -> Result<DelegateOutcome, DbusAppError> {
    let Ok(connection) = zbus::Connection::session().await else {
        return Ok(DelegateOutcome::NotRunning);
    };
    let dbus = zbus::fdo::DBusProxy::new(&connection).await?;
    let name = zbus::names::BusName::from_static_str(APP_BUS_NAME)
        .expect("APP_BUS_NAME is a valid well-known D-Bus name");
    if !dbus.name_has_owner(name).await.map_err(zbus::Error::from)? {
        return Ok(DelegateOutcome::NotRunning);
    }

    if let Some(act) = action {
        delegate_action(&connection, act, &[], activation_token).await?;
    } else if !uris.is_empty() {
        delegate_open(&connection, uris, activation_token).await?;
    } else {
        delegate_activate(&connection, activation_token).await?;
    }
    Ok(DelegateOutcome::Forwarded)
}

/// Calls `org.freedesktop.Application.Activate` over `connection` (session bus or p2p socket).
///
/// # Errors
///
/// Fails on D-Bus transport or method errors.
pub async fn delegate_activate(
    connection: &zbus::Connection,
    activation_token: Option<&str>,
) -> Result<(), DbusAppError> {
    let proxy = app_proxy(connection).await?;
    let platform = build_platform_data(activation_token);
    proxy.call_method("Activate", &(platform,)).await?;
    Ok(())
}

/// Calls `org.freedesktop.Application.Open` over `connection` (session bus or p2p socket).
///
/// # Errors
///
/// Fails on D-Bus transport or method errors.
pub async fn delegate_open(
    connection: &zbus::Connection,
    uris: &[String],
    activation_token: Option<&str>,
) -> Result<(), DbusAppError> {
    let proxy = app_proxy(connection).await?;
    let platform = build_platform_data(activation_token);
    proxy.call_method("Open", &(uris, platform)).await?;
    Ok(())
}

/// Calls `org.freedesktop.Application.ActivateAction` over `connection` (session bus or p2p socket).
///
/// # Errors
///
/// Fails on D-Bus transport or method errors.
pub async fn delegate_action(
    connection: &zbus::Connection,
    action_name: &str,
    parameters: &[String],
    activation_token: Option<&str>,
) -> Result<(), DbusAppError> {
    let proxy = app_proxy(connection).await?;
    let variants: Vec<Value<'_>> = parameters.iter().map(|p| Value::from(p.as_str())).collect();
    let platform = build_platform_data(activation_token);
    proxy
        .call_method("ActivateAction", &(action_name, variants, platform))
        .await?;
    Ok(())
}

async fn app_proxy<'a>(connection: &'a zbus::Connection) -> Result<zbus::Proxy<'a>, DbusAppError> {
    Ok(zbus::proxy::Builder::<zbus::Proxy<'a>>::new(connection)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .destination(APP_BUS_NAME)?
        .path(APP_OBJECT_PATH)?
        .interface(FREEDESKTOP_APP_INTERFACE)?
        .build()
        .await?)
}

fn build_platform_data(activation_token: Option<&str>) -> HashMap<&'static str, Value<'_>> {
    let mut map = HashMap::new();
    if let Some(token) = activation_token.filter(|t| !t.trim().is_empty()) {
        map.insert("activation-token", Value::from(token));
    }
    map
}

fn extract_activation_token(platform_data: &HashMap<String, OwnedValue>) -> Option<String> {
    for key in ["activation-token", "desktop-startup-id"] {
        if let Some(val) = platform_data.get(key)
            && let Ok(text) = val.downcast_ref::<Str<'_>>()
            && !text.trim().is_empty()
        {
            return Some(text.to_string());
        }
    }
    None
}
