//! Lock-ordered event dispatch and symlink alias path rewriting for [`super::WatchHub`].

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use notify::RecursiveMode;

use super::SubId;

pub(super) type EventCallback = Arc<dyn Fn(Result<&notify::Event, &notify::Error>) + Send + Sync>;

pub(super) struct DispatchWatch {
    pub(super) canon_path: PathBuf,
    pub(super) mode: RecursiveMode,
    pub(super) aliases: Vec<PathBuf>,
}

impl DispatchWatch {
    fn matches(&self, path: &Path) -> bool {
        match self.mode {
            RecursiveMode::NonRecursive => {
                path == self.canon_path || path.parent() == Some(self.canon_path.as_path())
            }
            RecursiveMode::Recursive => path.starts_with(&self.canon_path),
        }
    }
}

pub(super) struct Subscriber {
    pub(super) watches: Vec<DispatchWatch>,
    pub(super) callback: EventCallback,
}

#[derive(Default)]
pub(super) struct DispatchTable {
    pub(super) subscribers: HashMap<SubId, Subscriber>,
}

enum Delivery {
    SharedEvent(Arc<notify::Event>),
    Event(notify::Event),
}

pub(super) fn dispatch_event(
    dispatch: &RwLock<DispatchTable>,
    result: notify::Result<notify::Event>,
) {
    match result {
        Ok(event) => {
            let deliveries: Vec<(EventCallback, Delivery)> =
                if event.need_rescan() || event.paths.is_empty() {
                    let shared = Arc::new(event);
                    let table = dispatch.read().expect("watch hub dispatch lock");
                    table
                        .subscribers
                        .values()
                        .filter(|sub| !sub.watches.is_empty())
                        .map(|sub| {
                            (
                                Arc::clone(&sub.callback),
                                Delivery::SharedEvent(Arc::clone(&shared)),
                            )
                        })
                        .collect()
                } else {
                    let table = dispatch.read().expect("watch hub dispatch lock");
                    table
                        .subscribers
                        .values()
                        .filter_map(|sub| {
                            match_and_rewrite_event(&event, &sub.watches).map(|delivered| {
                                (Arc::clone(&sub.callback), Delivery::Event(delivered))
                            })
                        })
                        .collect()
                };
            for (callback, delivery) in deliveries {
                match delivery {
                    Delivery::SharedEvent(ev) => callback(Ok(&ev)),
                    Delivery::Event(ev) => callback(Ok(&ev)),
                }
            }
        }
        Err(error) => {
            let shared_error = Arc::new(error);
            let callbacks: Vec<EventCallback> = {
                let table = dispatch.read().expect("watch hub dispatch lock");
                table
                    .subscribers
                    .values()
                    .filter(|sub| !sub.watches.is_empty())
                    .map(|sub| Arc::clone(&sub.callback))
                    .collect()
            };
            for callback in callbacks {
                callback(Err(&shared_error));
            }
        }
    }
}

fn match_and_rewrite_event(
    event: &notify::Event,
    watches: &[DispatchWatch],
) -> Option<notify::Event> {
    let mut paths = Vec::new();
    for path in &event.paths {
        for watch in watches {
            if !watch.matches(path) {
                continue;
            }
            for alias in &watch.aliases {
                let delivered =
                    rewrite_prefix(path, &watch.canon_path, alias).unwrap_or_else(|| path.clone());
                if !paths.contains(&delivered) {
                    paths.push(delivered);
                }
            }
        }
    }
    if paths.is_empty() {
        return None;
    }
    Some(notify::Event {
        kind: event.kind,
        paths,
        attrs: event.attrs.clone(),
    })
}

fn rewrite_prefix(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    if from == to {
        return None;
    }
    let rel = path.strip_prefix(from).ok()?;
    if rel.as_os_str().is_empty() {
        Some(to.to_path_buf())
    } else {
        Some(to.join(rel))
    }
}
