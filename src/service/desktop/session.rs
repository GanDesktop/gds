//! Desktop session power-inhibit and background notification helpers via XDG portals.

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

/// Minimum operation duration before requesting a desktop suspend/idle inhibit lock.
pub const DEFAULT_INHIBIT_DELAY: Duration = Duration::from_secs(2);

/// Maximum wait for an in-flight portal `Inhibit` call to return its request handle after
/// release or cancellation so the lock can be explicitly closed instead of leaked.
const INHIBIT_ACQUIRE_SETTLE_TIMEOUT: Duration = Duration::from_secs(2);

/// Urgency level for a desktop notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationUrgency {
    Normal,
    High,
}

/// Payload dispatched through `org.freedesktop.portal.Notification`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopNotification {
    pub id: String,
    pub title: String,
    pub body: String,
    pub urgency: NotificationUrgency,
}

#[derive(Debug)]
struct InhibitRelease(Option<oneshot::Sender<()>>);

impl Drop for InhibitRelease {
    fn drop(&mut self) {
        if let Some(tx) = self.0.take() {
            let _ = tx.send(());
        }
    }
}

/// RAII guard preventing desktop suspend/idle for long-running operations.
#[cfg(feature = "task-manager")]
#[derive(Debug)]
pub struct InhibitGuard {
    _release: InhibitRelease,
}

#[cfg(feature = "task-manager")]
impl InhibitGuard {
    /// Prevent session suspend and idle if this guard stays alive longer than `delay`.
    ///
    /// Dropping the guard before `delay` elapses cancels the timer without touching D-Bus.
    #[must_use]
    pub fn delayed(
        scope: &crate::service::task_manager::Scope,
        delay: Duration,
        reason: impl Into<String>,
    ) -> Self {
        let (tx, rx) = oneshot::channel();
        let reason = reason.into();
        let cancel = scope.token();
        drop(scope.spawn_named("Desktop suspend inhibit", async move {
            hold_inhibit_after_cancel(delay, reason, rx, cancel).await;
        }));
        Self {
            _release: InhibitRelease(Some(tx)),
        }
    }
}

async fn hold_inhibit_after_cancel(
    delay: Duration,
    reason: String,
    release: oneshot::Receiver<()>,
    cancel: CancellationToken,
) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        hold_inhibit_after_with(
            delay,
            release,
            cancel,
            INHIBIT_ACQUIRE_SETTLE_TIMEOUT,
            || acquire_portal_inhibit(reason),
            |request| async move {
                if let Err(error) = request.close().await {
                    tracing::debug!(%error, "failed to close desktop inhibit request");
                }
            },
        )
        .await;
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = (delay, reason);
        let _ = cancel.run_until_cancelled(release).await;
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
async fn acquire_portal_inhibit(reason: String) -> Option<ashpd::desktop::Request<()>> {
    use ashpd::desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy};

    let proxy = match InhibitProxy::new().await {
        Ok(proxy) => proxy,
        Err(error) => {
            tracing::debug!(%error, "desktop inhibit portal unavailable");
            return None;
        }
    };
    let options = InhibitOptions::default().set_reason(reason.as_str());
    match proxy
        .inhibit(None, InhibitFlags::Suspend | InhibitFlags::Idle, options)
        .await
    {
        Ok(request) => Some(request),
        Err(error) => {
            tracing::debug!(%error, "desktop inhibit request rejected or unavailable");
            None
        }
    }
}

async fn hold_inhibit_after_with<Acq, AcqFut, Rel, RelFut, H>(
    delay: Duration,
    mut release: oneshot::Receiver<()>,
    cancel: CancellationToken,
    settle_timeout: Duration,
    acquire: Acq,
    close: Rel,
) where
    Acq: FnOnce() -> AcqFut,
    AcqFut: Future<Output = Option<H>>,
    Rel: FnOnce(H) -> RelFut,
    RelFut: Future<Output = ()>,
{
    let elapsed = tokio::select! {
        biased;
        _ = &mut release => false,
        () = cancel.cancelled() => false,
        () = tokio::time::sleep(delay) => true,
    };
    if !elapsed {
        return;
    }

    let acquire_started = AtomicBool::new(false);
    let acquire_fut = async {
        acquire_started.store(true, Ordering::Relaxed);
        acquire().await
    };
    tokio::pin!(acquire_fut);

    let acquired = tokio::select! {
        biased;
        _ = &mut release => None,
        () = cancel.cancelled() => None,
        handle = &mut acquire_fut => Some(handle),
    };
    let handle = match acquired {
        Some(Some(handle)) => handle,
        Some(None) => return,
        None => {
            if acquire_started.load(Ordering::Relaxed)
                && let Ok(Some(handle)) = tokio::time::timeout(settle_timeout, acquire_fut).await
            {
                close(handle).await;
            }
            return;
        }
    };

    tokio::select! {
        biased;
        _ = &mut release => {}
        () = cancel.cancelled() => {}
    }
    close(handle).await;
}

/// Best-effort dispatch of a desktop notification through `org.freedesktop.portal.Notification`.
async fn send_notification(notification: DesktopNotification) {
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    {
        use ashpd::desktop::notification::{Notification, NotificationProxy, Priority};

        let proxy = match NotificationProxy::new().await {
            Ok(proxy) => proxy,
            Err(error) => {
                tracing::debug!(%error, "desktop notification portal unavailable");
                return;
            }
        };
        let priority = match notification.urgency {
            NotificationUrgency::Normal => Priority::Normal,
            NotificationUrgency::High => Priority::High,
        };
        let payload = Notification::new(&notification.title)
            .body(notification.body.as_str())
            .priority(priority);
        if let Err(error) = proxy.add_notification(&notification.id, payload).await {
            tracing::debug!(%error, id = %notification.id, "desktop notification failed");
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
    {
        let _ = notification;
    }
}

/// Spawn a best-effort desktop notification on `scope`.
#[cfg(feature = "task-manager")]
pub fn notify_background(
    scope: &crate::service::task_manager::Scope,
    notification: DesktopNotification,
) {
    drop(
        scope.spawn_cancellable_named("Desktop notification", async move {
            send_notification(notification).await;
        }),
    );
}

#[cfg(test)]
mod tests;
