//! logind and NetworkManager are optional; elapsed wall time also detects resumed systems.
use super::Hub;
use futures_lite::StreamExt;
use std::{
    sync::Weak,
    time::{Duration, SystemTime},
};
use tokio_util::sync::CancellationToken;

pub(crate) async fn listen(hub: Weak<Hub>, cancel: CancellationToken) {
    let signals = async {
        let Ok(conn) = zbus::Connection::system().await else {
            return;
        };
        let resume = async {
            let p = zbus::Proxy::new(
                &conn,
                "org.freedesktop.login1",
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
            )
            .await?;
            let mut messages = p.receive_signal("PrepareForSleep").await?;
            while let Some(message) = messages.next().await {
                if message
                    .body()
                    .deserialize::<bool>()
                    .is_ok_and(|sleeping| !sleeping)
                    && let Some(hub) = hub.upgrade()
                {
                    hub.wake();
                }
            }
            Ok::<_, zbus::Error>(())
        };
        let online = async {
            let p = zbus::Proxy::new(
                &conn,
                "org.freedesktop.NetworkManager",
                "/org/freedesktop/NetworkManager",
                "org.freedesktop.NetworkManager",
            )
            .await?;
            let mut events = p.receive_signal("StateChanged").await?;
            let mut connected = false;
            while let Some(message) = events.next().await {
                if let Ok(state) = message.body().deserialize::<u32>() {
                    let next = state >= 60;
                    if next
                        && !connected
                        && let Some(hub) = hub.upgrade()
                    {
                        hub.wake();
                    }
                    connected = next;
                }
            }
            Ok::<_, zbus::Error>(())
        };
        let _ = tokio::join!(resume, online);
    };
    let clock = async {
        let mut previous = SystemTime::now();
        loop {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let current = SystemTime::now();
            if current.duration_since(previous).unwrap_or_default() > Duration::from_secs(7)
                && let Some(hub) = hub.upgrade()
            {
                hub.wake();
            }
            previous = current;
        }
    };
    tokio::select! {_ = cancel.cancelled()=>{},_ = async {tokio::join!(signals,clock);}=>{}}
}
