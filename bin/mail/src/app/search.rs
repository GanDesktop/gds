use crate::features::search::Criteria;
use clap::Args;

#[derive(Args)]
pub(super) struct Fields {
    /// Match the decoded sender name or address.
    #[arg(long, default_value = "")]
    sender: String,
    /// Match To, Cc or Bcc as present in the message.
    #[arg(long, default_value = "")]
    recipient: String,
    #[arg(long, default_value = "")]
    subject: String,
    /// Inclusive beginning. Provide YYYY-MM-DD in UTC or an RFC 3339 timestamp.
    #[arg(long, default_value = "")]
    since: String,
    /// Exclusive end in the same format as --since.
    #[arg(long, default_value = "")]
    before: String,
    #[arg(long)]
    unread: bool,
    /// Match a known MIME attachment. Inline resources are excluded.
    #[arg(long)]
    has_attachment: bool,
}
impl Fields {
    pub(super) fn criteria(self) -> Criteria {
        Criteria {
            sender: self.sender,
            recipient: self.recipient,
            subject: self.subject,
            since: self.since,
            before: self.before,
            unread: self.unread,
            attachments: self.has_attachment,
        }
    }
}
