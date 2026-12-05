use gds::i18n::text_untracked as text;
use zgui::prelude::*;

#[derive(Clone)]
pub(in crate::pages::mailbox) struct SyncSummary {
    pub(super) cached: bool,
    pub(super) count: u32,
    pub(super) skipped: usize,
    pub(super) unavailable: Vec<String>,
}
impl SyncSummary {
    pub(in crate::pages::mailbox) fn label(&self) -> String {
        let count = i64::from(self.count);
        let mut label = if self.cached {
            gds::t!("mail-sync-cached", count)
        } else {
            gds::t!("mail-sync-complete", count)
        };
        if self.skipped > 0 {
            label.push_str(&format!(" · {} {}", text("mail-skipped"), self.skipped));
        }
        if !self.unavailable.is_empty() {
            label.push_str(&format!(
                " · {}",
                gds::t!(
                    "mail-download-unavailable",
                    folders = self.unavailable.join(", ")
                )
            ));
        }
        label
    }
}
#[derive(Clone, Copy)]
pub(in crate::pages::mailbox) struct FolderState {
    pub(in crate::pages::mailbox) active: RwSignal<String, LocalStorage>,
    pub(in crate::pages::mailbox) filter: RwSignal<String, LocalStorage>,
    pub(in crate::pages::mailbox) available:
        RwSignal<Vec<crate::entities::inbox::Folder>, LocalStorage>,
    pub(in crate::pages::mailbox) sync_revision: RwSignal<u64>,
    pub(in crate::pages::mailbox) request: RwSignal<u64>,
    pub(in crate::pages::mailbox) selection_intent: RwSignal<u64>,
    pub(in crate::pages::mailbox) fetching: RwSignal<bool>,
    pub(in crate::pages::mailbox) epoch: RwSignal<Option<u32>>,
    pub(in crate::pages::mailbox) sync_summary: RwSignal<Option<SyncSummary>, LocalStorage>,
}

impl FolderState {
    pub(in crate::pages::mailbox) fn new() -> Self {
        Self {
            active: RwSignal::new_local("INBOX".into()),
            filter: RwSignal::new_local(String::new()),
            available: RwSignal::new_local(Vec::new()),
            sync_revision: RwSignal::new(0),
            request: RwSignal::new(0),
            selection_intent: RwSignal::new(0),
            fetching: RwSignal::new(false),
            epoch: RwSignal::new(None),
            sync_summary: RwSignal::new_local(None),
        }
    }
    pub(in crate::pages::mailbox) fn begin_request(self) -> u64 {
        let id = self.request.get_untracked() + 1;
        self.request.set(id);
        self.fetching.set(true);
        id
    }
}
