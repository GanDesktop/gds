use crate::features::draft::Fields;

pub(super) fn missing_required(fields: &Fields) -> Option<&'static str> {
    if [&fields.to, &fields.cc, &fields.bcc]
        .into_iter()
        .all(|address| address.trim().is_empty())
    {
        Some("mail-compose-no-recipient")
    } else if fields.body.trim().is_empty()
        && fields.attachments.is_empty()
        && fields.clouds.is_empty()
    {
        Some("mail-compose-no-message")
    } else {
        None
    }
}

pub(super) fn warnings(fields: &Fields) -> Vec<&'static str> {
    let mut hints = Vec::new();
    if fields.subject.trim().is_empty() {
        hints.push("mail-compose-empty-subject");
    }
    let mentions_file = fields
        .body
        .lines()
        .take_while(|s| {
            !matches!(
                s.trim(),
                "----- Forwarded message -----" | "----- 转发邮件 -----"
            )
        })
        .filter(|s| !s.trim_start().starts_with('>'))
        .any(|s| {
            let line = s.to_lowercase();
            ["attach", "enclosed", "附件", "随附"]
                .iter()
                .any(|term| line.contains(term))
        });
    if fields.attachments.is_empty() && fields.clouds.is_empty() && mentions_file {
        hints.push("mail-compose-missing-attachment");
    }
    hints
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::attachment::Attachment;
    use std::sync::Arc;
    #[test]
    fn bcc_only_and_attachment_only_mail_are_valid_and_checks_consider_only_new_text() {
        let mut fields = Fields::default();
        assert_eq!(missing_required(&fields), Some("mail-compose-no-recipient"));
        fields.bcc = "private@example.test".into();
        assert_eq!(missing_required(&fields), Some("mail-compose-no-message"));
        fields.body = "see attached notes".into();
        assert_eq!(
            warnings(&fields),
            [
                "mail-compose-empty-subject",
                "mail-compose-missing-attachment"
            ]
        );
        fields.body = "\n> 之前的附件\n----- Forwarded message -----\nattached files".into();
        assert_eq!(warnings(&fields), ["mail-compose-empty-subject"]);
        fields.body.clear();
        fields
            .attachments
            .push(Attachment::from_bytes("notes".into(), Arc::from(&b"a"[..])));
        assert_eq!(missing_required(&fields), None);
        fields.subject = "notes".into();
        assert!(warnings(&fields).is_empty());
    }
}
