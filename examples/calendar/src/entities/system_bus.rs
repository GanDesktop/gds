//! Linux / FreeBSD system D-Bus watcher for suspend/resume (`org.freedesktop.login1`) and live
//! system timezone changes (`org.freedesktop.timedate1`) (§6.5).
//!
//! Runs inside a caller-owned task scope (`scope.spawn(watch_system_bus(tx, shutdown_rx))`) with
//! zero `tokio::spawn` calls and deterministic P2P testability via [`SystemBusWatcher`].
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::pin::Pin;
use tokio::sync::{mpsc, oneshot};
use zbus::export::futures_core::Stream;
use zbus::zvariant::{OwnedValue, Str};

pub const LOGIN1_BUS_NAME: &str = "org.freedesktop.login1";
pub const LOGIN1_OBJECT_PATH: &str = "/org/freedesktop/login1";
pub const LOGIN1_INTERFACE: &str = "org.freedesktop.login1.Manager";

pub const TIMEDATE1_BUS_NAME: &str = "org.freedesktop.timedate1";
pub const TIMEDATE1_OBJECT_PATH: &str = "/org/freedesktop/timedate1";
pub const TIMEDATE1_INTERFACE: &str = "org.freedesktop.timedate1";
const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";

/// System clock / power lifecycle event emitted to recalculate reminders and the timeline `Now` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemClockEvent {
    /// Emitted when `org.freedesktop.login1.Manager.PrepareForSleep(false)` fires upon resume.
    ResumedFromSleep,
    /// Emitted when `org.freedesktop.timedate1` `Timezone` property changes (IANA zone name if provided).
    TimezoneChanged(Option<String>),
}

#[derive(Debug, thiserror::Error)]
pub enum SystemBusError {
    #[error("system D-Bus error: {0}")]
    Dbus(#[from] zbus::Error),
}

/// Active D-Bus signal subscriptions for `login1.PrepareForSleep` and `timedate1.PropertiesChanged`.
pub struct SystemBusWatcher {
    sleep_stream: zbus::proxy::SignalStream<'static>,
    tz_stream: zbus::proxy::SignalStream<'static>,
}

impl SystemBusWatcher {
    /// Establishes both D-Bus signal subscriptions on `connection` before returning.
    ///
    /// # Errors
    ///
    /// Fails on D-Bus proxy or signal stream subscription errors.
    pub async fn subscribe(connection: &zbus::Connection) -> Result<Self, SystemBusError> {
        let login_proxy = zbus::proxy::Builder::<zbus::Proxy<'static>>::new(connection)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .destination(LOGIN1_BUS_NAME)?
            .path(LOGIN1_OBJECT_PATH)?
            .interface(LOGIN1_INTERFACE)?
            .build()
            .await?;
        let timedate_props = zbus::proxy::Builder::<zbus::Proxy<'static>>::new(connection)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .destination(TIMEDATE1_BUS_NAME)?
            .path(TIMEDATE1_OBJECT_PATH)?
            .interface(DBUS_PROPERTIES_INTERFACE)?
            .build()
            .await?;

        let sleep_stream = login_proxy.receive_signal("PrepareForSleep").await?;
        let tz_stream = timedate_props.receive_signal("PropertiesChanged").await?;
        Ok(Self {
            sleep_stream,
            tz_stream,
        })
    }

    /// Consumes signals and forwards [`SystemClockEvent`]s to `sender` until `shutdown` fires.
    pub async fn run(
        mut self,
        sender: mpsc::UnboundedSender<SystemClockEvent>,
        mut shutdown: oneshot::Receiver<()>,
    ) {
        loop {
            enum Next {
                Shutdown,
                Sleep(Option<zbus::message::Message>),
                Props(Option<zbus::message::Message>),
            }
            let next = tokio::select! {
                _ = &mut shutdown => Next::Shutdown,
                msg = next_signal(&mut self.sleep_stream) => Next::Sleep(msg),
                msg = next_signal(&mut self.tz_stream) => Next::Props(msg),
            };
            match next {
                Next::Shutdown => return,
                Next::Sleep(Some(msg)) => {
                    if let Ok(going_to_sleep) = msg.body().deserialize::<bool>()
                        && !going_to_sleep
                        && sender.send(SystemClockEvent::ResumedFromSleep).is_err()
                    {
                        return;
                    }
                }
                Next::Props(Some(msg)) => {
                    if let Ok((iface, changed, invalidated)) =
                        msg.body()
                            .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
                        && iface == TIMEDATE1_INTERFACE
                    {
                        if let Some(tz_val) = changed.get("Timezone") {
                            let zone = tz_val
                                .downcast_ref::<Str<'_>>()
                                .ok()
                                .map(|s| s.to_string())
                                .filter(|s| !s.trim().is_empty());
                            if sender
                                .send(SystemClockEvent::TimezoneChanged(zone))
                                .is_err()
                            {
                                return;
                            }
                        } else if invalidated.iter().any(|k| k == "Timezone")
                            && sender
                                .send(SystemClockEvent::TimezoneChanged(None))
                                .is_err()
                        {
                            return;
                        }
                    }
                }
                Next::Sleep(None) | Next::Props(None) => return,
            }
        }
    }
}

/// Connects to the host's system D-Bus and watches `login1` + `timedate1` until `shutdown` fires.
///
/// # Errors
///
/// Fails if no system D-Bus daemon is reachable or signal subscription fails.
pub async fn watch_system_bus(
    sender: mpsc::UnboundedSender<SystemClockEvent>,
    shutdown: oneshot::Receiver<()>,
) -> Result<(), SystemBusError> {
    let connection = zbus::Connection::system().await?;
    watch_connection(connection, sender, shutdown).await
}

/// Subscribes to `PrepareForSleep` and `timedate1` `PropertiesChanged` on `connection` until `shutdown`.
///
/// # Errors
///
/// Fails on D-Bus proxy or signal stream setup errors.
pub async fn watch_connection(
    connection: zbus::Connection,
    sender: mpsc::UnboundedSender<SystemClockEvent>,
    shutdown: oneshot::Receiver<()>,
) -> Result<(), SystemBusError> {
    let watcher = SystemBusWatcher::subscribe(&connection).await?;
    watcher.run(sender, shutdown).await;
    Ok(())
}

async fn next_signal(stream: &mut zbus::proxy::SignalStream<'_>) -> Option<zbus::message::Message> {
    std::future::poll_fn(|cx| Pin::new(&mut *stream).poll_next(cx)).await
}
