//! Window lifetime and the process-owned inbox monitor, desktop notices and draft checkpoint.
use super::*;
use crate::features::lifecycle::{self, Event};
use anyhow::Result;
use std::time::Duration;
use zgui::reactive::on_cleanup_local;

impl Host {
    pub(super) fn bind_lifecycle(&self, mut background: tokio::sync::watch::Receiver<bool>) {
        zgui::reactive::provide_local_context(self.clone());
        zgui::reactive::provide_context(self.0.checkpoints.clone());
        let (tx, mut events) = mpsc::channel(8);
        let tasks = Gds::current().tasks().scope();
        drop(tasks.spawn_cancellable_named("Watch mail desktop session", lifecycle::watch(tx)));
        let host = self.clone();
        drop(zgui::task::spawn_local(async move {
            while let Some(event) = events.recv().await {
                match event {
                    Event::Checkpoint => {
                        if let Err(e) = host.0.checkpoints.flush() {
                            eprintln!("Save mail drafts: {e:#}");
                        }
                    }
                    Event::End => {
                        host.end_session();
                        break;
                    }
                }
            }
        }));
        let host = self.clone();
        let exit = zgui::runtime::desktop::on_exit(move || host.stop());
        on_cleanup_local(move || drop(exit));
        let scope = tasks.clone();
        let deliver = async move {
            while background.wait_for(|enabled| *enabled).await.is_ok() {
                let due = scope
                    .spawn_blocking_named(
                        "Check background outbox schedule",
                        transport::service_schedules,
                    )
                    .await;
                let seconds = match due {
                    Ok(Ok((next, _))) => {
                        (next - chrono::Utc::now().timestamp()).clamp(1, 30) as u64
                    }
                    _ => 30,
                };
                tokio::select! {
                    result=background.changed()=>{if result.is_err(){break;}},
                    _=tokio::time::sleep(Duration::from_secs(seconds))=>{}
                }
            }
        };
        drop(
            tasks.spawn_cancellable_named(
                "Deliver scheduled mail while windows are closed",
                deliver,
            ),
        );
    }
    pub(in crate::pages::mailbox) fn can_background(&self) -> bool {
        self.0.capable
    }

    pub(super) fn start_inbox(&self) {
        if !self.0.inbox_started.replace(true) {
            let gds = Gds::current();
            gds.with(|| {
                let hub = self.0.services.sync.get_value();
                self.listen_for_arrivals(&hub);
            });
        }
    }
    pub(super) fn opening_window(&self) -> Self {
        self.0.window_count.set(self.0.window_count.get() + 1);
        self.0.background.send_replace(false);
        self.clone()
    }
    pub(super) fn track_window(&self, main: bool) {
        let tab = self.clone();
        let guard = zgui::runtime::on_close_request(move || {
            if main && let Some((mail, _)) = tab.current() {
                tab.0.online.set(!mail.offline.get_untracked());
            }
            if let Err(error) = tab.0.checkpoints.flush() {
                if let Some((mail, _)) = tab.current() {
                    mail.status.set(error.to_string());
                }
                eprintln!("Save mail drafts: {error:#}");
                return zgui::runtime::CloseResponse::Veto;
            }
            zgui::runtime::CloseResponse::Close
        });
        let host = self.clone();
        on_cleanup_local(move || {
            drop(guard);
            let left = host.0.window_count.get().saturating_sub(1);
            host.0.window_count.set(left);
            if main {
                host.0.main.borrow_mut().take();
            }
            if left == 0 && !host.0.stopping.get() {
                let keep = host.can_background()
                    && host.0.inbox_started.get()
                    && crate::features::workspace::layout().is_ok_and(|l| l.background);
                if keep {
                    host.0.background.send_replace(host.0.online.get());
                } else {
                    host.end_session();
                }
            }
        });
    }
    pub(in crate::pages::mailbox) fn quit(&self) -> Result<()> {
        self.0.checkpoints.flush()?;
        self.end_session();
        Ok(())
    }
    fn stop(&self) {
        if self.0.stopping.replace(true) {
            return;
        }
        if let Err(e) = self.0.checkpoints.flush() {
            eprintln!("Save mail drafts: {e:#}");
        }
        self.0.background.send_replace(false);
        self.0.notices.cancel();
        if let Some(hub) = self.0.services.sync.try_get_value() {
            hub.stop();
        }
    }
    fn end_session(&self) {
        self.stop();
        self.0.windows.quit();
    }
}
