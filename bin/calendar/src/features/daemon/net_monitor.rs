//! XDG `NetworkMonitor` portal watcher notifying the calendar daemon when connectivity returns.

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use tokio::sync::{mpsc, oneshot};

/// Watches `org.freedesktop.portal.NetworkMonitor::changed` and sends `()` when the network
/// transitions to available after a change, or until `shutdown` resolves.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub async fn watch_network_available(
    sender: mpsc::UnboundedSender<()>,
    mut shutdown: oneshot::Receiver<()>,
) {
    use ashpd::desktop::network_monitor::NetworkMonitor;
    use zbus::export::futures_core::Stream;

    let monitor = match NetworkMonitor::new().await {
        Ok(monitor) => monitor,
        Err(error) => {
            tracing::debug!(%error, "NetworkMonitor portal unavailable");
            let _ = shutdown.await;
            return;
        }
    };
    let mut was_available = monitor.is_available().await.unwrap_or(false);
    let stream = match monitor.receive_changed().await {
        Ok(stream) => stream,
        Err(error) => {
            tracing::debug!(%error, "failed to subscribe to NetworkMonitor::changed");
            let _ = shutdown.await;
            return;
        }
    };
    tokio::pin!(stream);
    loop {
        let next = tokio::select! {
            _ = &mut shutdown => return,
            item = std::future::poll_fn(|cx| stream.as_mut().poll_next(cx)) => item,
        };
        if next.is_none() {
            return;
        }
        let now_available = monitor.is_available().await.unwrap_or(false);
        if now_available && !was_available && sender.send(()).is_err() {
            return;
        }
        was_available = now_available;
    }
}
