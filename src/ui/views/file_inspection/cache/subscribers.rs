//! Per-source reactive subscriber registry and coarse fallback triggers.

use std::collections::HashMap;
use std::path::Path;

use zgui::reactive::{ArcTrigger, prelude::*};

use crate::service::file_inspection::{Request, Source};

struct Subscriber {
    id: u64,
    request: Request,
    trigger: ArcTrigger,
}

/// Registration credentials handed back to a live [`super::Subscription`].
pub(super) struct SubscriptionToken {
    pub(super) id: u64,
    pub(super) trigger: ArcTrigger,
}

/// Tracks active per-source reactive watchers alongside global metadata/thumbnail triggers.
pub(super) struct SubscriberMap {
    by_source: HashMap<Source, Vec<Subscriber>>,
    next_id: u64,
    meta_trigger: ArcTrigger,
    thumb_trigger: ArcTrigger,
}

impl SubscriberMap {
    pub(super) fn new() -> Self {
        Self {
            by_source: HashMap::new(),
            next_id: 0,
            meta_trigger: ArcTrigger::new(),
            thumb_trigger: ArcTrigger::new(),
        }
    }

    pub(super) fn subscribe(&mut self, source: Source, request: Request) -> SubscriptionToken {
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        let trigger = ArcTrigger::new();
        self.by_source.entry(source).or_default().push(Subscriber {
            id,
            request,
            trigger: trigger.clone(),
        });
        SubscriptionToken { id, trigger }
    }

    /// Removes subscriber `id` from `source` and returns `true` when `source` is now unwatched.
    pub(super) fn unsubscribe(&mut self, source: &Source, id: u64) -> bool {
        let Some(subs) = self.by_source.get_mut(source) else {
            return true;
        };
        subs.retain(|sub| sub.id != id);
        if subs.is_empty() {
            self.by_source.remove(source);
            true
        } else {
            false
        }
    }

    pub(super) fn clear(&mut self) {
        self.by_source.clear();
    }

    pub(super) fn is_watched(&self, source: &Source) -> bool {
        self.by_source.contains_key(source)
    }

    pub(super) fn has_metadata_watcher(&self, source: &Source) -> bool {
        self.by_source
            .get(source)
            .is_some_and(|subs| subs.iter().any(|sub| sub.request.metadata()))
    }

    pub(super) fn has_thumbnail_watcher(&self, source: &Source) -> bool {
        self.by_source
            .get(source)
            .is_some_and(|subs| subs.iter().any(|sub| sub.request.thumbnail()))
    }

    fn push_matching_subscribers(
        &self,
        source: &Source,
        request: Request,
        out: &mut Vec<ArcTrigger>,
    ) {
        if let Some(subs) = self.by_source.get(source) {
            for sub in subs {
                if (request.metadata() && sub.request.metadata())
                    || (request.thumbnail() && sub.request.thumbnail())
                {
                    out.push(sub.trigger.clone());
                }
            }
        }
    }

    pub(super) fn triggers_for_source(&self, source: &Source, request: Request) -> Vec<ArcTrigger> {
        let mut out = Vec::new();
        self.push_matching_subscribers(source, request, &mut out);
        if request.metadata() {
            out.push(self.meta_trigger.clone());
        }
        if request.thumbnail() {
            out.push(self.thumb_trigger.clone());
        }
        out
    }

    pub(super) fn triggers_for_changes(&self, changes: &[(Source, Request)]) -> Vec<ArcTrigger> {
        let mut out = Vec::new();
        let mut any_meta = false;
        let mut any_thumb = false;
        for (source, request) in changes {
            any_meta |= request.metadata();
            any_thumb |= request.thumbnail();
            self.push_matching_subscribers(source, *request, &mut out);
        }
        if any_meta {
            out.push(self.meta_trigger.clone());
        }
        if any_thumb {
            out.push(self.thumb_trigger.clone());
        }
        out
    }

    pub(super) fn subscriber_triggers_for(&self, source: &Source) -> Vec<ArcTrigger> {
        self.by_source
            .get(source)
            .map(|subs| subs.iter().map(|sub| sub.trigger.clone()).collect())
            .unwrap_or_default()
    }

    pub(super) fn triggers_for_path(&self, path: &Path) -> Vec<ArcTrigger> {
        let mut out = Vec::new();
        for (source, subs) in &self.by_source {
            if source.path == path {
                for sub in subs {
                    out.push(sub.trigger.clone());
                }
            }
        }
        out.push(self.meta_trigger.clone());
        out.push(self.thumb_trigger.clone());
        out
    }

    pub(super) fn all_triggers(&self) -> Vec<ArcTrigger> {
        let mut out = Vec::with_capacity(self.by_source.len() + 2);
        for subs in self.by_source.values() {
            for sub in subs {
                out.push(sub.trigger.clone());
            }
        }
        out.push(self.meta_trigger.clone());
        out.push(self.thumb_trigger.clone());
        out
    }

    pub(super) fn track_metadata(&self) {
        self.meta_trigger.track();
    }

    pub(super) fn track_thumbnail(&self) {
        self.thumb_trigger.track();
    }
}
