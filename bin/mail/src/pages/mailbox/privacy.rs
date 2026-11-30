//! Account-bound image policy and verification of the selected delivery.
mod dialog;
use super::Mailbox;
use crate::{
    entities::{
        message::Message,
        privacy::{Boundary, Concern, Identity, Policy, Scope},
    },
    features::{
        privacy::{self, Report},
        render,
        transport::Account,
    },
};
use gds::i18n::text_untracked as text;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};
use zgui::{
    prelude::*,
    reactive::{Memo, Trigger, prelude::Notify},
};

#[derive(Clone, PartialEq, Eq)]
struct Proof {
    digest: [u8; 32],
    pin: Boundary,
    report: Option<Report>,
    unavailable: bool,
}
#[derive(Clone)]
struct Details {
    identity: Identity,
    digest: [u8; 32],
    received: bool,
    hosts: Vec<String>,
}
#[derive(Clone, Copy)]
pub(super) struct Privacy {
    changes: Trigger,
    account: StoredValue<Option<String>>,
    label: StoredValue<String>,
    policy: Memo<Policy>,
    revision: Memo<u64>,
    proofs: RwSignal<VecDeque<Proof>>,
    pending: StoredValue<Vec<([u8; 32], Boundary)>>,
    details: RwSignal<Option<Details>, LocalStorage>,
    open: RwSignal<bool, LocalStorage>,
    notice: RwSignal<String>,
    service: RwSignal<String, LocalStorage>,
    selector: RwSignal<String, LocalStorage>,
    key: RwSignal<String, LocalStorage>,
    editing: RwSignal<bool>,
}
fn watch_policy(
    account: StoredValue<Option<String>>,
    changes: Trigger,
    load: impl Fn(&str) -> anyhow::Result<Policy> + Send + Sync + 'static,
) -> Memo<Policy> {
    Memo::new(move |_| {
        changes.track();
        account.with_value(|key| {
            key.as_deref()
                .and_then(|key| load(key).ok())
                .unwrap_or_default()
        })
    })
}

impl Privacy {
    pub(super) fn new(account: &Account, changes: Trigger) -> Self {
        let label = StoredValue::new(match account {
            Account::Saved(p) => p.settings.name.clone(),
            Account::Environment => std::env::var("GDS_MAIL_IMAP_USER")
                .or_else(|_| std::env::var("GDS_MAIL_USER"))
                .unwrap_or_default(),
        });
        let account = StoredValue::new(account.incoming_key().ok());
        let policy = watch_policy(account, changes, |key| privacy::store()?.load(key));
        let revision = Memo::new(move |_| {
            policy.with(|value| {
                let mut hash = DefaultHasher::new();
                value.hash(&mut hash);
                hash.finish()
            })
        });
        Self {
            changes,
            revision,
            account,
            label,
            policy,
            proofs: RwSignal::new(VecDeque::new()),
            pending: StoredValue::new(vec![]),
            details: RwSignal::new_local(None),
            open: RwSignal::new_local(false),
            notice: RwSignal::new(String::new()),
            service: RwSignal::new_local(String::new()),
            selector: RwSignal::new_local(String::new()),
            key: RwSignal::new_local(String::new()),
            editing: RwSignal::new(false),
        }
    }
    fn proof(self, digest: [u8; 32]) -> Option<Proof> {
        self.policy.with(|policy| {
            policy.boundary.as_ref().and_then(|pin| {
                self.proofs.with(|all| {
                    all.iter()
                        .find(|p| p.digest == digest && &p.pin == pin)
                        .cloned()
                })
            })
        })
    }
    pub(super) fn allows(self, message: &Message) -> bool {
        if message.remote_id.is_none()
            || !message.body_cached
            || !message.identity.concerns.is_empty()
            || !self.policy.with(|p| p.allows(&message.identity))
        {
            return false;
        }
        privacy::verified(
            self.proof(message.digest).and_then(|p| p.report).as_ref(),
            message,
        )
    }
    pub(super) fn verify(self, mail: Mailbox, message: &Message) {
        let Some(pin) = self.policy.with_untracked(|p| p.boundary.clone()) else {
            return;
        };
        if !message.body_cached || message.remote_id.is_none() || !message.has_receiver_signature {
            return;
        }
        let digest = message.digest;
        if self
            .proofs
            .with_untracked(|v| v.iter().any(|p| p.digest == digest && p.pin == pin))
            || self
                .pending
                .with_value(|v| v.contains(&(digest, pin.clone())))
        {
            return;
        }
        self.pending.update_value(|v| v.push((digest, pin.clone())));
        let raw = Arc::clone(&message.raw);
        let key = pin.clone();
        mail.run_blocking(
            "Verify receiving server signature",
            move || privacy::verify(&raw, &key),
            move |result| {
                if self.proofs.try_with_untracked(|_| ()).is_none() {
                    return;
                }
                self.pending
                    .update_value(|all| all.retain(|p| p != &(digest, pin.clone())));
                self.proofs.update(|all| {
                    all.push_front(Proof {
                        digest,
                        pin,
                        unavailable: result.is_err(),
                        report: result.ok().flatten(),
                    });
                    all.truncate(32);
                });
            },
        );
    }
    pub(super) fn summary(self, message: &Message) -> String {
        if let Some(concerns) = Self::concerns(&message.identity) {
            return concerns;
        }
        self.status(
            message.digest,
            message.remote_id.is_some() && message.body_cached,
            message.identity.domain.as_deref(),
        )
    }
    fn concerns(identity: &Identity) -> Option<String> {
        let concerns = identity
            .concerns
            .iter()
            .map(|c| {
                text(match c {
                    Concern::From => "mail-trust-from",
                    Concern::Reply => "mail-trust-reply",
                    Concern::Sender => "mail-trust-sender",
                    Concern::Display => "mail-trust-display",
                })
            })
            .collect::<Vec<_>>();
        (!concerns.is_empty()).then(|| concerns.join(" · "))
    }
    fn status(self, digest: [u8; 32], received: bool, domain: Option<&str>) -> String {
        if received && let Some(p) = self.proof(digest) {
            if let Some(report) = p.report {
                let mut label = format!(
                    "{} · {} · {}",
                    text("mail-trust-report"),
                    p.pin.service,
                    report.methods.join(" · ")
                );
                if report
                    .aligned_domain
                    .as_deref()
                    .is_some_and(|d| Some(d) != domain)
                {
                    label.push_str(" · ");
                    label.push_str(&text("mail-trust-mismatch"));
                }
                return label;
            }
            if p.unavailable {
                return text("mail-trust-unavailable");
            }
        }
        text("mail-trust-unknown")
    }
    pub(super) fn show_message(self, message: &Message) {
        self.details.set(Some(Details {
            identity: message.identity.clone(),
            received: message.body_cached && message.remote_id.is_some(),
            digest: message.digest,
            hosts: render::external_origins(&message.raw).unwrap_or_default(),
        }));
        self.start();
    }
    pub(super) fn show_settings(self) {
        self.details.set(None);
        self.start();
    }
    fn start(self) {
        let b = self
            .policy
            .with_untracked(|p| p.boundary.clone())
            .unwrap_or_default();
        self.service.set(b.service);
        self.selector.set(b.selector);
        self.key.set(b.key);
        self.notice.set(String::new());
        self.editing.set(false);
        self.open.set(true);
    }
    fn update(self, work: impl FnOnce(&str) -> anyhow::Result<()>) {
        let Some(account) = self.account.get_value() else {
            self.notice.set(text("mail-trust-no-account"));
            return;
        };
        match work(&account) {
            Ok(()) => {
                self.notice.set(text("mail-trust-saved"));
                self.changes.notify();
            }
            Err(e) => self.notice.set(e.to_string()),
        }
    }
    fn approve(self, scope: Scope) {
        let Some(details) = self.details.get_untracked() else {
            return;
        };
        if !self.can_approve(&details) {
            return;
        }
        let value = match scope {
            Scope::Address => details.identity.address,
            Scope::Domain => details.identity.domain,
        };
        if let Some(value) = value {
            self.update(|a| privacy::store()?.rule(a, scope, &value, true));
        }
    }
    fn can_approve(self, d: &Details) -> bool {
        d.received
            && d.identity.concerns.is_empty()
            && d.identity.domain.as_ref().is_some_and(|domain| {
                self.proof(d.digest)
                    .and_then(|p| p.report)
                    .and_then(|r| r.aligned_domain)
                    .as_ref()
                    == Some(domain)
            })
    }
    fn save(self, mail: Mailbox) {
        let value = Boundary {
            service: self.service.get_untracked(),
            selector: self.selector.get_untracked(),
            key: self.key.get_untracked(),
        };
        let Some(account) = self.account.get_value() else {
            return;
        };
        mail.run_blocking(
            "Save receiver trust settings",
            move || {
                let value = value.normalized()?;
                if let Some(pin) = &value {
                    privacy::validate(pin)?;
                }
                privacy::store()?.boundary(&account, value.as_ref())
            },
            move |result| match result {
                Ok(()) => {
                    self.notice.set(text("mail-trust-saved"));
                    self.editing.set(false);
                    self.changes.notify();
                }
                Err(e) => self.notice.set(e.to_string()),
            },
        );
    }
    pub(super) fn generation(self) -> u64 {
        self.revision.get()
    }
}

#[cfg(test)]
mod tests;
