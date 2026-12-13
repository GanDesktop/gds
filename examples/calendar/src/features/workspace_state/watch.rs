//! Live `vdir` filesystem hot-reload watcher built on `notify` and owned by the window `Owner`.

use std::{path::PathBuf, time::Duration};

use gds::app::Gds;
use notify::{Event, RecursiveMode, Watcher as _};
use zgui::reactive::on_cleanup_local;

/// Starts watching `vdir_root` for external `.ics` or collection metadata changes, invoking
/// `on_reload` on the UI thread after debouncing bursts.
pub fn start_vdir_watcher(vdir_root: PathBuf, on_reload: impl Fn() + Copy + 'static) {
    let Some(gds) = Gds::try_current() else {
        return;
    };
    let (tx, mut rx) = tokio::sync::mpsc::channel::<()>(8);

    let watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else {
            return;
        };
        let relevant = event.paths.iter().any(|path| {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if name.starts_with('.') {
                return false;
            }
            path.extension().and_then(|e| e.to_str()) == Some("ics")
                || matches!(name, "displayname" | "color" | "description" | "order")
        });
        if relevant {
            let _ = tx.try_send(());
        }
    });

    let Ok(mut watcher) = watcher else {
        return;
    };
    if watcher.watch(&vdir_root, RecursiveMode::Recursive).is_err() {
        return;
    }

    // Keep watcher alive until the window's reactive Owner unmounts.
    on_cleanup_local(move || drop(watcher));

    let scope = gds.tasks().owner_scope("vdir Hot-Reload Watcher");
    let (ui_tx, mut ui_rx) = tokio::sync::mpsc::channel::<()>(4);
    drop(
        scope.spawn_cancellable_named("Debounce vdir events", async move {
            while rx.recv().await.is_some() {
                tokio::time::sleep(Duration::from_millis(250)).await;
                while rx.try_recv().is_ok() {}
                if ui_tx.send(()).await.is_err() {
                    break;
                }
            }
        }),
    );

    zgui::reactive::spawn_local(async move {
        while ui_rx.recv().await.is_some() {
            on_reload();
        }
    });
}
