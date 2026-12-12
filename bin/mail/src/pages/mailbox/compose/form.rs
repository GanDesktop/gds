use crate::{
    entities::{
        attachment::{Attachment, ThreadHeaders},
        identity::Identity,
    },
    features::draft::Fields,
};
use zgui::prelude::*;

#[derive(Clone, Copy)]
pub(super) struct Form {
    pub(super) to: RwSignal<String, LocalStorage>,
    pub(super) cc: RwSignal<String, LocalStorage>,
    pub(super) bcc: RwSignal<String, LocalStorage>,
    pub(in crate::pages::mailbox) subject: RwSignal<String, LocalStorage>,
    pub(super) body: RwSignal<String, LocalStorage>,
    pub(super) format: RwSignal<crate::entities::rich_body::Format, LocalStorage>,
    pub(super) attachments: RwSignal<Vec<Attachment>, LocalStorage>,
    pub(super) protection: RwSignal<crate::entities::protection::Protection>,
    pub(super) clouds: RwSignal<Vec<crate::entities::cloud::Reference>, LocalStorage>,
    pub(in crate::pages::mailbox) thread: RwSignal<ThreadHeaders, LocalStorage>,
    pub(super) sender_hint: RwSignal<Option<String>, LocalStorage>,
    pub(super) selected_identity: RwSignal<Option<Identity>, LocalStorage>,
}

impl Form {
    pub(super) fn new() -> Self {
        Self {
            to: RwSignal::new_local(String::new()),
            cc: RwSignal::new_local(String::new()),
            bcc: RwSignal::new_local(String::new()),
            subject: RwSignal::new_local(String::new()),
            body: RwSignal::new_local(String::new()),
            format: RwSignal::new_local(Default::default()),
            attachments: RwSignal::new_local(Vec::new()),
            protection: RwSignal::new(Default::default()),
            clouds: RwSignal::new_local(vec![]),
            thread: RwSignal::new_local(ThreadHeaders::default()),
            sender_hint: RwSignal::new_local(None),
            selected_identity: RwSignal::new_local(None),
        }
    }
    pub(super) fn snapshot(self) -> Fields {
        Fields {
            sender_hint: self.sender_hint.get_untracked(),
            to: self.to.get_untracked(),
            cc: self.cc.get_untracked(),
            bcc: self.bcc.get_untracked(),
            subject: self.subject.get_untracked(),
            body: self.body.get_untracked(),
            format: self.format.get_untracked(),
            attachments: self.attachments.get_untracked(),
            protection: self.protection.get_untracked(),
            clouds: self.clouds.get_untracked(),
            thread: self.thread.get_untracked(),
            identity: self.selected_identity.get_untracked(),
        }
    }

    pub(super) fn install(self, fields: Fields) {
        self.sender_hint.set(fields.sender_hint);
        self.selected_identity.set(fields.identity);
        self.to.set(fields.to);
        self.cc.set(fields.cc);
        self.bcc.set(fields.bcc);
        self.subject.set(fields.subject);
        self.body.set(fields.body);
        self.format.set(fields.format);
        self.attachments.set(fields.attachments);
        self.protection.set(fields.protection);
        self.clouds.set(fields.clouds);
        self.thread.set(fields.thread);
    }
}
