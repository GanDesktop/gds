//! Prioritized O(1)-lookup pending job queue for file inspection and thumbnail generation.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use crate::service::file_inspection::{Request, Source};

use super::{COMPACT_FACTOR, COMPACT_MIN_LEN};

pub(super) struct PendingJob {
    pub(super) source: Source,
    pub(super) request: Request,
}

#[derive(Clone, Copy)]
struct PendingEntry {
    request: Request,
    generation: u64,
    low_priority: bool,
}

/// Amortized O(1) prioritized pending queue with O(1) lookup, deduplication, and removal.
///
/// Pure `Request::Metadata` jobs run in a dedicated high-priority lane so Details inspection
/// is never starved behind slow external thumbnailers. Active thumbnail requests pop LIFO so
/// newly scrolled-into-view tiles run before older ones, while transient retries wait FIFO
/// at the lowest priority.
#[derive(Default)]
pub(super) struct PendingQueue {
    jobs: HashMap<Source, PendingEntry>,
    metadata_only: Vec<(u64, Source)>,
    high: Vec<(u64, Source)>,
    low: VecDeque<(u64, Source)>,
    next_gen: u64,
}

impl PendingQueue {
    pub(super) fn len(&self) -> usize {
        self.jobs.len()
    }

    pub(super) fn contains(&self, source: &Source) -> bool {
        self.jobs.contains_key(source)
    }

    pub(super) fn clear(&mut self) {
        self.jobs.clear();
        self.metadata_only.clear();
        self.high.clear();
        self.low.clear();
    }

    pub(super) fn remove(&mut self, source: &Source) -> Option<Request> {
        let removed = self.jobs.remove(source).map(|entry| entry.request);
        self.maybe_compact();
        removed
    }

    pub(super) fn strip_thumbnail(&mut self, source: &Source) {
        let Some(existing) = self.jobs.get(source).copied() else {
            return;
        };
        if !existing.request.thumbnail() {
            return;
        }
        self.jobs.remove(source);
        if existing.request.metadata() {
            self.enqueue_lifo(source.clone(), Request::Metadata);
        } else {
            self.maybe_compact();
        }
    }

    pub(super) fn retain_path_ne(&mut self, path: &Path) {
        self.jobs.retain(|source, _| source.path != path);
        self.maybe_compact();
    }

    pub(super) fn enqueue_lifo(&mut self, source: Source, request: Request) {
        let merged = match self.jobs.get(&source) {
            Some(existing) => combine_requests(existing.request, request),
            None => request,
        };
        self.next_gen = self.next_gen.wrapping_add(1);
        let generation = self.next_gen;
        self.jobs.insert(
            source.clone(),
            PendingEntry {
                request: merged,
                generation,
                low_priority: false,
            },
        );
        if is_metadata_only(merged) {
            self.metadata_only.push((generation, source));
        } else {
            self.high.push((generation, source));
        }
        self.maybe_compact();
    }

    pub(super) fn enqueue_low_priority(&mut self, source: Source, request: Request) {
        if let Some(existing) = self.jobs.get(&source).copied() {
            let merged = combine_requests(existing.request, request);
            if !existing.low_priority {
                self.enqueue_lifo(source, merged);
                return;
            }
            self.next_gen = self.next_gen.wrapping_add(1);
            let generation = self.next_gen;
            self.jobs.insert(
                source.clone(),
                PendingEntry {
                    request: merged,
                    generation,
                    low_priority: true,
                },
            );
            self.low.push_back((generation, source));
            self.maybe_compact();
            return;
        }
        self.next_gen = self.next_gen.wrapping_add(1);
        let generation = self.next_gen;
        self.jobs.insert(
            source.clone(),
            PendingEntry {
                request,
                generation,
                low_priority: true,
            },
        );
        self.low.push_back((generation, source));
        self.maybe_compact();
    }

    pub(super) fn pop_metadata_only(&mut self) -> Option<PendingJob> {
        while let Some((generation, source)) = self.metadata_only.pop() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        None
    }

    pub(super) fn pop_any(&mut self) -> Option<PendingJob> {
        if let Some(job) = self.pop_metadata_only() {
            return Some(job);
        }
        while let Some((generation, source)) = self.high.pop() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        while let Some((generation, source)) = self.low.pop_front() {
            if self
                .jobs
                .get(&source)
                .is_some_and(|entry| entry.generation == generation)
            {
                let entry = self
                    .jobs
                    .remove(&source)
                    .expect("generation match guarantees pending job presence");
                return Some(PendingJob {
                    source,
                    request: entry.request,
                });
            }
        }
        None
    }

    fn maybe_compact(&mut self) {
        let limit = self.jobs.len().max(COMPACT_MIN_LEN) * COMPACT_FACTOR;
        if self.metadata_only.len() > limit {
            self.metadata_only.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
        if self.high.len() > limit {
            self.high.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
        if self.low.len() > limit {
            self.low.retain(|(generation, source)| {
                self.jobs
                    .get(source)
                    .is_some_and(|entry| entry.generation == *generation)
            });
        }
    }
}

pub(super) fn is_metadata_only(request: Request) -> bool {
    request.metadata() && !request.thumbnail()
}

pub(super) fn combine_missing_request(meta: bool, thumb: bool) -> Option<Request> {
    match (meta, thumb) {
        (true, true) => Some(Request::Both),
        (true, false) => Some(Request::Metadata),
        (false, true) => Some(Request::Thumbnail),
        (false, false) => None,
    }
}

fn combine_requests(a: Request, b: Request) -> Request {
    match (a.metadata() || b.metadata(), a.thumbnail() || b.thumbnail()) {
        (true, true) => Request::Both,
        (true, false) => Request::Metadata,
        (false, true) | (false, false) => Request::Thumbnail,
    }
}
