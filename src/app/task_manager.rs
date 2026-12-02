//! UI-thread task delivery and owner-bound scopes for supervised application I/O.
use crate::service::task_manager::{self, Scope};
use std::future::Future;
use tokio_util::sync::CancellationToken;
use zgui::reactive::{
    Owner, on_cleanup_local, provide_local_context, spawn_local, use_local_context,
};
use zgui::runtime::windows::try_use_windows;

#[cfg(test)]
mod tests;

#[derive(Clone)]
pub struct Tasks {
    scope: Scope,
    owner: Owner,
}

#[derive(Clone)]
struct OwnerCancellation {
    owner_id: usize,
    token: CancellationToken,
}

impl Tasks {
    pub(super) fn new(scope: Scope, owner: Owner) -> Self {
        Self { scope, owner }
    }

    pub fn scope(&self) -> Scope {
        self.scope.clone()
    }

    pub fn inspector(&self) -> Option<task_manager::Inspector> {
        self.scope.inspector()
    }

    pub fn is_shutting_down(&self) -> bool {
        self.scope.token().is_cancelled()
    }

    /// Derive I/O ownership from the current UI component or window reactive owner.
    #[track_caller]
    pub fn owner_scope(&self, name: &str) -> Scope {
        let child = self.scope.named_child(name);
        let scope = (*child).clone();
        if Owner::current().is_some() {
            on_cleanup_local(move || drop(child));
        } else {
            self.owner.with(|| on_cleanup_local(move || drop(child)));
        }
        scope
    }

    /// Run cancellable work on Tokio bound to the current UI reactive owner.
    #[track_caller]
    pub fn spawn<F>(&self, name: &str, work: F) -> task_manager::Task<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let owner = Owner::current().unwrap_or_else(|| self.owner.clone());
        let token = owner.with(|| {
            let owner_id = owner.debug_id();
            // Context lookup also sees ancestors. Each reactive owner cancels its own work.
            if let Some(local) = use_local_context::<OwnerCancellation>()
                && local.owner_id == owner_id
                && !local.token.is_cancelled()
            {
                return local.token;
            }
            let token = self.scope.token().child_token();
            provide_local_context(OwnerCancellation {
                owner_id,
                token: token.clone(),
            });
            let guard = token.clone().drop_guard();
            on_cleanup_local(move || drop(guard));
            token
        });
        self.scope.spawn_cancellable_with_token(name, token, work)
    }

    /// Run work on Tokio and deliver its result on the UI thread under the current owner.
    #[track_caller]
    pub fn spawn_ui<F, C>(&self, name: &str, work: F, on_complete: C) -> zgui::reactive::Task
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
        C: FnOnce(Result<F::Output, task_manager::Error>) + 'static,
    {
        self.deliver_ui(self.spawn(name, work), on_complete)
    }

    /// Deliver an already supervised task to the UI without scheduling a second Tokio task.
    pub fn deliver_ui<T: 'static>(
        &self,
        task: task_manager::Task<T>,
        on_complete: impl FnOnce(Result<T, task_manager::Error>) + 'static,
    ) -> zgui::reactive::Task {
        let launch = move || {
            spawn_local(async move {
                on_complete(task.await);
            })
        };
        if Owner::current().is_some() {
            launch()
        } else {
            self.owner.with(launch)
        }
    }

    /// Cancel application tasks and ask active `zgui` windows to quit.
    pub fn request_quit(&self) {
        self.scope.cancel();
        if let Some(windows) = try_use_windows() {
            windows.quit();
        }
    }

    /// Listen for process termination signals (`SIGTERM`, `SIGINT`) and request graceful quit.
    pub fn bind_termination_signals(&self) {
        #[cfg(unix)]
        {
            enum Signal {
                Terminate,
                Interrupt,
            }

            impl Signal {
                fn name(self) -> &'static str {
                    match self {
                        Self::Terminate => "SIGTERM",
                        Self::Interrupt => "SIGINT",
                    }
                }
            }

            let tasks = self.clone();
            self.owner.with(|| {
                drop(self.spawn_ui(
                    "Listen for termination signals",
                    async {
                        let mut terminate = tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::terminate(),
                        )?;
                        let mut interrupt = tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::interrupt(),
                        )?;
                        let signal = tokio::select! {
                            _ = terminate.recv() => Signal::Terminate,
                            _ = interrupt.recv() => Signal::Interrupt,
                        };
                        Ok::<_, std::io::Error>(signal)
                    },
                    move |result| match result {
                        Ok(Ok(signal)) => {
                            tracing::info!(
                                signal = signal.name(),
                                "received termination signal; requesting quit"
                            );
                            tasks.request_quit();
                        }
                        Ok(Err(error)) => {
                            tracing::error!(%error, "cannot listen for termination signals");
                        }
                        Err(task_manager::Error::Closed(_)) => {}
                        Err(error) => {
                            tracing::error!(%error, "termination signal listener stopped");
                        }
                    },
                ));
            });
        }
    }
}
