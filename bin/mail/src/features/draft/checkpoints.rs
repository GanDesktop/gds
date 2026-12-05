//! Keep unsaved edits reachable after their window or account view closes.
use super::Store;
use anyhow::Result;
use std::sync::{Arc, Mutex};

#[derive(Clone, Default)]
pub(crate) struct Checkpoints(Arc<Mutex<Vec<Arc<Store>>>>);

impl Checkpoints {
    fn needed(store: &Arc<Store>) -> bool {
        if Arc::strong_count(store) > 1 {
            return true;
        }
        let edits = store.pending.lock().expect("draft queue poisoned");
        edits.writing || !edits.latest.is_empty()
    }

    pub(crate) fn register(&self, store: &Arc<Store>) {
        let mut items = self.0.lock().expect("draft checkpoints");
        items.retain(Self::needed);
        items.push(store.clone());
    }

    pub(crate) fn flush(&self) -> Result<()> {
        let stores = self.0.lock().expect("draft checkpoints").clone();
        let mut first = None;
        for store in stores {
            if let Err(error) = store.drain() {
                first.get_or_insert(error);
            }
        }
        self.0
            .lock()
            .expect("draft checkpoints")
            .retain(Self::needed);
        first.map_or(Ok(()), Err)
    }
}
