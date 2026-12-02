//! Desktop session power-inhibit and background notification helpers via XDG portals.

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::service::ParentWindow;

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

/// Drop handle that cancels a pending inhibit delay or releases an active inhibit request.
#[derive(Debug)]
pub struct InhibitRelease(Option<oneshot::Sender<()>>);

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
        Self::delayed_with_window(scope, delay, reason, None)
    }

    /// Prevent session suspend and idle after `delay`, optionally associating the portal
    /// request with `parent_window`.
    #[must_use]
    pub fn delayed_with_window(
        scope: &crate::service::task_manager::Scope,
        delay: Duration,
        reason: impl Into<String>,
        parent_window: Option<ParentWindow>,
    ) -> Self {
        let (tx, rx) = oneshot::channel();
        let reason = reason.into();
        let cancel = scope.token();
        drop(scope.spawn_named("Desktop suspend inhibit", async move {
            hold_inhibit_after_with_window_and_cancel(delay, reason, parent_window, rx, cancel)
                .await;
        }));
        Self {
            _release: InhibitRelease(Some(tx)),
        }
    }
}

/// Wait `delay` before acquiring an `org.freedesktop.portal.Inhibit` lock, then hold it until
/// `release` resolves (or its sender drops).
pub async fn hold_inhibit_after(delay: Duration, reason: String, release: oneshot::Receiver<()>) {
    hold_inhibit_after_with_window(delay, reason, None, release).await;
}

/// Wait `delay` before acquiring an `org.freedesktop.portal.Inhibit` lock associated with
/// `parent_window`, then hold it until `release` resolves (or its sender drops).
pub async fn hold_inhibit_after_with_window(
    delay: Duration,
    reason: String,
    parent_window: Option<ParentWindow>,
    release: oneshot::Receiver<()>,
) {
    hold_inhibit_after_with_window_and_cancel(
        delay,
        reason,
        parent_window,
        release,
        CancellationToken::new(),
    )
    .await;
}

async fn hold_inhibit_after_with_window_and_cancel(
    delay: Duration,
    reason: String,
    parent_window: Option<ParentWindow>,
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
            || acquire_portal_inhibit(reason, parent_window),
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
        let _ = (delay, reason, parent_window);
        enum WaitEvent {
            Released,
            Cancelled,
        }
        let event = tokio::select! {
            biased;
            _ = release => WaitEvent::Released,
            () = cancel.cancelled() => WaitEvent::Cancelled,
        };
        match event {
            WaitEvent::Released | WaitEvent::Cancelled => {}
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
async fn acquire_portal_inhibit(
    reason: String,
    parent_window: Option<ParentWindow>,
) -> Option<ashpd::desktop::Request<()>> {
    use ashpd::desktop::inhibit::{InhibitFlags, InhibitOptions, InhibitProxy};

    let proxy = match InhibitProxy::new().await {
        Ok(proxy) => proxy,
        Err(error) => {
            tracing::debug!(%error, "desktop inhibit portal unavailable");
            return None;
        }
    };
    let identifier = parent_window.as_ref().map(ParentWindow::to_ashpd);
    let options = InhibitOptions::default().set_reason(reason.as_str());
    match proxy
        .inhibit(
            identifier.as_ref(),
            InhibitFlags::Suspend | InhibitFlags::Idle,
            options,
        )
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
    enum WaitEvent {
        Released,
        Cancelled,
        Elapsed,
    }
    enum AcquireEvent<H> {
        Released,
        Cancelled,
        Acquired(Option<H>),
    }
    enum HoldEvent {
        Released,
        Cancelled,
    }

    let wait_event = tokio::select! {
        biased;
        _ = &mut release => WaitEvent::Released,
        () = cancel.cancelled() => WaitEvent::Cancelled,
        () = tokio::time::sleep(delay) => WaitEvent::Elapsed,
    };
    match wait_event {
        WaitEvent::Released | WaitEvent::Cancelled => return,
        WaitEvent::Elapsed => {}
    }

    if cancel.is_cancelled()
        || !matches!(release.try_recv(), Err(oneshot::error::TryRecvError::Empty))
    {
        return;
    }

    let acquire_started = AtomicBool::new(false);
    let acquire_fut = async {
        acquire_started.store(true, Ordering::Relaxed);
        acquire().await
    };
    tokio::pin!(acquire_fut);

    let acquire_event = tokio::select! {
        biased;
        _ = &mut release => AcquireEvent::Released,
        () = cancel.cancelled() => AcquireEvent::Cancelled,
        acquired = &mut acquire_fut => AcquireEvent::Acquired(acquired),
    };
    let handle = match acquire_event {
        AcquireEvent::Acquired(Some(handle)) => handle,
        AcquireEvent::Acquired(None) => return,
        AcquireEvent::Released | AcquireEvent::Cancelled => {
            if acquire_started.load(Ordering::Relaxed)
                && let Ok(Some(handle)) = tokio::time::timeout(settle_timeout, acquire_fut).await
            {
                close(handle).await;
            }
            return;
        }
    };

    let hold_event = tokio::select! {
        biased;
        _ = &mut release => HoldEvent::Released,
        () = cancel.cancelled() => HoldEvent::Cancelled,
    };
    match hold_event {
        HoldEvent::Released | HoldEvent::Cancelled => close(handle).await,
    }
}

/// Best-effort dispatch of a desktop notification through `org.freedesktop.portal.Notification`.
pub async fn send_notification(notification: DesktopNotification) {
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
