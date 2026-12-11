use anyhow::Result;
use gds::app::Gds;
use zgui::{
    prelude::*,
    reactive::{Owner, StoredValue},
};

#[derive(Clone, Copy)]
pub(super) struct WindowTasks {
    window_owner: StoredValue<Owner, LocalStorage>,
    scope: StoredValue<gds::service::task_manager::Scope, LocalStorage>,
}

impl WindowTasks {
    pub(super) fn new(name: &str) -> Self {
        Self {
            window_owner: StoredValue::new_local(
                Owner::current().expect("mail workspace has a window owner"),
            ),
            scope: StoredValue::new_local(Gds::current().tasks().owner_scope(name)),
        }
    }
    pub(super) fn scope(self) -> gds::service::task_manager::Scope {
        self.scope.get_value()
    }
    pub(super) fn with_owner(self, work: impl FnOnce()) {
        self.window_owner.with_value(|owner| owner.with(work));
    }

    pub(super) fn run_blocking<T: Send + 'static>(
        self,
        name: &str,
        work: impl FnOnce() -> Result<T> + Send + 'static,
        done: impl FnOnce(Result<T>) + 'static,
    ) {
        let task = self
            .scope
            .with_value(|scope| scope.spawn_blocking_named(name, work));
        self.with_owner(|| {
            drop(Gds::current().tasks().deliver_ui(task, move |result| {
                done(
                    result
                        .map_err(anyhow::Error::from)
                        .and_then(|result| result),
                );
            }));
        });
    }
}
