//! End a desktop session gracefully, even when no mail window is open.
use anyhow::Result;
use ashpd::desktop::inhibit::InhibitProxy;
use futures_lite::StreamExt;
use std::collections::HashMap;
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::mpsc,
};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

pub(crate) enum Event {
    Checkpoint,
    End,
}

pub(crate) async fn watch(output: mpsc::Sender<Event>) {
    let signals = async {
        let mut term = signal(SignalKind::terminate())?;
        let mut hup = signal(SignalKind::hangup())?;
        let mut interrupt = signal(SignalKind::interrupt())?;
        tokio::select! { _=term.recv()=>{}, _=hup.recv()=>{}, _=interrupt.recv()=>{} }
        let _ = output.send(Event::End).await;
        Ok::<(), std::io::Error>(())
    };
    let _ = tokio::join!(signals, portal(&output));
}

async fn portal(output: &mpsc::Sender<Event>) -> Result<()> {
    let bus = zbus::Connection::session().await?;
    let proxy = InhibitProxy::with_connection(bus.clone()).await?;
    anyhow::ensure!(
        proxy.version() >= 3,
        "Portal does not expose desktop ending state"
    );
    let interface = zbus::Proxy::new(
        &bus,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Inhibit",
    )
    .await?;
    let mut changes = interface.receive_signal("StateChanged").await?;
    let session = proxy.create_monitor(None, Default::default()).await?;
    // ashpd serializes its Session as its object path (the portal handle).
    let own = serde_json::to_value(&session)?;
    while let Some(change) = changes.next().await {
        let (handle, state) = change
            .body()
            .deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>()?;
        if own.as_str() != Some(handle.as_str()) {
            continue;
        }
        // The lock flag is independent and may be omitted from a change in session state.
        match state
            .get("session-state")
            .and_then(|v| u32::try_from(v).ok())
        {
            Some(2) => {
                let _ = output.send(Event::Checkpoint).await;
                proxy.query_end_response(&session).await?;
            }
            Some(3) => {
                let _ = output.send(Event::End).await;
                break;
            }
            _ => {}
        }
    }
    Ok(())
}
