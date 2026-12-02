//! Shared external thumbnailer preference sync for workspace browsers and standalone Properties.

use std::{
    cell::{Cell, RefCell},
    future::Future,
    path::PathBuf,
    pin::Pin,
    rc::Rc,
    sync::Arc,
};

use gds::{
    app::Gds,
    service::{
        file_inspection::{ExternalThumbnailers, SandboxError},
        task_manager::{self, Owner as TaskOwner, Scope},
    },
};
use tokio_util::sync::CancellationToken;
use zgui::reactive::{Owner, spawn_local};

use crate::entities::preferences::{self, Preferences};

pub(in crate::pages::workspace) type ThumbnailerFuture =
    Pin<Box<dyn Future<Output = Result<Option<ExternalThumbnailers>, SandboxError>> + Send>>;

pub(in crate::pages::workspace) type ThumbnailerLoader =
    dyn Fn(Scope, bool, Option<PathBuf>, CancellationToken) -> ThumbnailerFuture;

pub(in crate::pages::workspace) fn default_loader() -> Rc<ThumbnailerLoader> {
    let quota = Gds::current().thumbnail_quota();
    Rc::new(move |scope, use_bwrap, bwrap, cancel| {
        let quota = Arc::clone(&quota);
        Box::pin(async move {
            ExternalThumbnailers::load_in(&scope, quota, use_bwrap, bwrap.as_deref(), &cancel)
                .await
                .map(Some)
        })
    })
}

pub(in crate::pages::workspace) trait ThumbnailerTarget:
    'static
{
    fn external_thumbnailers(&self) -> &RefCell<Option<Arc<ExternalThumbnailers>>>;
    fn external_thumbnailer_probe(&self) -> &RefCell<Option<TaskOwner>>;
    fn external_thumbnailer_gen(&self) -> &Cell<u64>;
    fn thumbnailer_scope(&self) -> Scope;
    fn thumbnailer_owner(&self) -> &Owner;
    fn thumbnailer_preferences(&self) -> &preferences::Service;
    fn apply_external_thumbnailers(
        &self,
        preferences: &Preferences,
        external: Option<Arc<ExternalThumbnailers>>,
    );
    fn report_thumbnailer_error(&self, _message: String) {}
}

pub(in crate::pages::workspace) fn sync_external_thumbnailers<T: ThumbnailerTarget>(
    target: &T,
    preferences: &Preferences,
    loader: &Rc<ThumbnailerLoader>,
    upgrade: impl Fn() -> Option<T> + 'static,
) {
    let probe_gen = target.external_thumbnailer_gen().get().wrapping_add(1);
    target.external_thumbnailer_gen().set(probe_gen);
    drop(target.external_thumbnailer_probe().borrow_mut().take());

    if !preferences.thumbnailers.enabled {
        let had_runner = target.external_thumbnailers().borrow_mut().take().is_some();
        if had_runner {
            target.apply_external_thumbnailers(preferences, None);
        }
        return;
    }

    let probe_owner = target
        .thumbnailer_scope()
        .named_child("Load external thumbnailers");
    let probe_scope = (*probe_owner).clone();
    let cancel = probe_owner.token();
    let use_bwrap = preferences.thumbnailers.use_bwrap;
    let bwrap = preferences.thumbnailers.commands.bwrap.clone();
    let future = loader(probe_scope, use_bwrap, bwrap, cancel);
    let task = probe_owner.spawn_cancellable_named("Load external thumbnailers", future);
    *target.external_thumbnailer_probe().borrow_mut() = Some(probe_owner);

    target.thumbnailer_owner().with(move || {
        drop(spawn_local(async move {
            let result = task.await;
            let Some(live) = upgrade() else {
                return;
            };
            if live.external_thumbnailer_gen().get() != probe_gen {
                return;
            }
            drop(live.external_thumbnailer_probe().borrow_mut().take());
            let live_prefs = live.thumbnailer_preferences().snapshot();
            if !live_prefs.thumbnailers.enabled {
                return;
            }
            let next = match result {
                Ok(Ok(runner)) => runner.map(Arc::new),
                Ok(Err(error)) => {
                    let detail = format_sandbox_error(&error);
                    tracing::warn!(
                        ?error,
                        detail = %detail,
                        "failed to load external thumbnailers"
                    );
                    live.report_thumbnailer_error(detail);
                    None
                }
                Err(task_manager::Error::Closed(_)) => return,
                Err(error) => {
                    tracing::warn!(%error, "external thumbnailer loader task failed");
                    live.report_thumbnailer_error(error.to_string());
                    None
                }
            };
            let changed = *live.external_thumbnailers().borrow() != next;
            *live.external_thumbnailers().borrow_mut() = next.clone();
            if changed {
                live.apply_external_thumbnailers(&live_prefs, next);
            }
        }));
    });
}

fn format_sandbox_error(error: &SandboxError) -> String {
    match error {
        SandboxError::UnsupportedPlatform => {
            gds::i18n::text_untracked("thumbnailers-unsupported-platform")
        }
        SandboxError::NotFound(path) => {
            gds::t_untracked!("thumbnailers-not-found", path = path.display().to_string())
        }
        SandboxError::NotExecutable(path) => {
            gds::t_untracked!(
                "thumbnailers-not-executable",
                path = path.display().to_string()
            )
        }
        SandboxError::ProbeFailed(detail) => {
            gds::t_untracked!("thumbnailers-probe-failed", detail = detail.as_str())
        }
    }
}
