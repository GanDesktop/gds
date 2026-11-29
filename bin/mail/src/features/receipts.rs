//! Explicit user disposition and queueing share one durable commitment. Viewing is read-only.
use super::{
    identities,
    transport::{self, Account},
};
use crate::{
    entities::{
        identity,
        outbox::{Decision, Frozen, Policy, Store},
        receipts::{Request, canonical},
    },
    shared::data::data_dir,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[derive(Clone)]
pub(crate) struct Prompt {
    pub request: Request,
    pub sender: String,
    key: String,
    incoming: String,
}
impl Prompt {
    pub(crate) fn load(
        account: &Account,
        request: Request,
        headers: &[u8],
    ) -> Result<(Self, Decision)> {
        let identities = identities::book(account)?.list()?;
        let identity = identity::for_reply(headers, &identities)
            .context("No sending identity for this mailbox")?;
        let sender = canonical(&identity.from).context("Invalid sending identity")?;
        let incoming = account.incoming_key()?;
        let value = serde_json::to_vec(&(account.profile_key()?, &sender, &request.key))?;
        let key = format!("mdn:{:x}", Sha256::digest(value));
        let db = Store::open(&data_dir()?, &account.sender_key()?)?;
        let existing = db.receipt(&key)?;
        Ok((
            Self {
                request,
                sender,
                key,
                incoming,
            },
            existing,
        ))
    }

    pub(crate) fn decide(
        &self,
        account: &Account,
        approve: bool,
        offline: bool,
    ) -> Result<Decision> {
        ensure!(
            account.incoming_key()? == self.incoming,
            "Receiving account changed. Reopen this message."
        );
        let mut store = Store::open(&data_dir()?, &account.sender_key()?)?;
        let (mode, folder) = account.sent_copy_settings();
        let policy = if approve {
            Policy::parse(mode.as_deref().unwrap_or(""))?
        } else {
            Policy::Unconfigured
        };
        let raw = if approve {
            ensure!(
                identities::book(account)?
                    .list()?
                    .iter()
                    .any(|i| canonical(&i.from).as_ref() == Some(&self.sender)),
                "Sending identity changed. Reopen this message."
            );
            Some(self.freeze())
        } else {
            None
        };
        let id = store.decide_receipt(&self.key, raw, &self.incoming, policy, folder.as_deref())?;
        if let Some(id) = id
            && !offline
        {
            transport::submit_queued(account, id)?;
        }
        store.receipt(&self.key)
    }
    fn freeze(&self) -> Frozen {
        let from = &self.sender;
        let nonce = Uuid::new_v4();
        let boundary = format!("gds-mdn-{nonce}");
        let mid = format!(
            "<{nonce}@{}>",
            from.rsplit_once('@').expect("canonical mailbox").1
        );
        let subject = "Read receipt";
        let date = chrono::Utc::now().to_rfc2822();
        let to = self
            .request
            .destinations
            .iter()
            .map(|d| format!("<{d}>"))
            .collect::<Vec<_>>()
            .join(",\r\n ");
        let original = self
            .request
            .original_recipient
            .as_ref()
            .map(|v| format!("Original-Recipient: {v}\r\n"))
            .unwrap_or_default();
        let original_id = self
            .request
            .message_id
            .as_ref()
            .map(|v| format!("Original-Message-ID: {v}\r\n"))
            .unwrap_or_default();
        let utf8 = !from.is_ascii() || !original.is_ascii() || !original_id.is_ascii();
        let machine = if utf8 {
            "global-disposition-notification"
        } else {
            "disposition-notification"
        };
        let encoding = if utf8 { "base64" } else { "7bit" };
        let address_type = if from.is_ascii() { "rfc822" } else { "utf-8" };
        let fields = format!(
            "{original}Final-Recipient: {address_type}; {from}\r\n{original_id}Disposition: manual-action/MDN-sent-manually; displayed\r\n"
        );
        // A global part can use base64. Only non-ASCII SMTP addresses/outer headers then
        // need SMTPUTF8; otherwise this report remains transmissible over a 7-bit connection.
        let fields = if utf8 {
            let encoded = STANDARD.encode(fields.as_bytes());
            (0..encoded.len())
                .step_by(76)
                .map(|i| &encoded[i..(i + 76).min(encoded.len())])
                .collect::<Vec<_>>()
                .join("\r\n")
        } else {
            fields
        };
        let bytes = format!(
            "From: <{from}>\r\nTo: {to}\r\nDate: {date}\r\nMessage-ID: {mid}\r\nSubject: {subject}\r\nAuto-Submitted: auto-replied\r\nMIME-Version: 1.0\r\nContent-Type: multipart/report; report-type={machine};\r\n boundary=\"{boundary}\"\r\nContent-Transfer-Encoding: 7bit\r\n\r\n--{boundary}\r\nContent-Type: text/plain; charset=us-ascii\r\n\r\nThe message was displayed.\r\n--{boundary}\r\nContent-Type: message/{machine}\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n{fields}\r\n--{boundary}--\r\n"
        );
        // RFC 8098 3: the From header identifies the reader, but SMTP MAIL FROM must be <>.
        Frozen {
            clouds: vec![],
            subject: subject.into(),
            sender: String::new(),
            recipients: self.request.destinations.clone(),
            message_id: mid,
            mime: bytes.into_bytes(),
        }
    }
}

#[cfg(test)]
mod tests;
