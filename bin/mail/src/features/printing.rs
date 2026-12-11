//! Produce a fixed, paginated PDF snapshot for preview, export and the desktop print dialog.
mod layout;
#[cfg(test)]
mod tests;
use crate::{
    entities::message::{Message, safe_name},
    shared::transfer::Export,
};
use anyhow::{Context, Result, bail, ensure};
use ashpd::desktop::{
    ResponseError,
    print::{PrintOptions, PrintProxy},
};
use gds::service::task_manager::{Scope, process::ChildGuard};
use std::{
    fs,
    io::{Seek, Write},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

pub(crate) struct Labels {
    pub lang: &'static str,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub date: String,
    pub reply_to: String,
    pub attachments: String,
    pub untitled: String,
}

pub(crate) fn render(
    originals: impl IntoIterator<Item = Result<Arc<[u8]>>>,
    subject: &str,
    labels: Labels,
    scope: &Scope,
) -> Result<Export> {
    let title = if subject.trim().is_empty() {
        &labels.untitled
    } else {
        subject
    };
    let mut html = layout::document(title, labels.lang);
    let directory = tempfile::tempdir()?;
    let mut originals = originals.into_iter().peekable();
    ensure!(
        originals.peek().is_some(),
        "The conversation has no messages"
    );
    for original in originals {
        layout::letter(
            &mut html,
            &Message::parse(&original?)?,
            &labels,
            directory.path(),
        )?;
    }
    html.push_str("</body></html>");
    let input = directory.path().join("message.html");
    let output = directory.path().join("print.pdf");
    fs::write(&input, html)?;
    let mut cmd = Command::new("weasyprint");
    cmd.args([
        "--encoding",
        "utf-8",
        "--media-type",
        "print",
        "--allowed-protocols",
        "file",
        "--",
    ])
    .arg(input)
    .arg(&output)
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    let status = ChildGuard::spawn_in_process_group(&mut cmd)
        .context("Cannot start WeasyPrint for PDF generation")?
        .wait(&scope.token(), Duration::from_secs(120))?;
    ensure!(status.success(), "Could not lay out the print document");
    let bytes = fs::read(output)?;
    ensure!(
        bytes.starts_with(b"%PDF-"),
        "The print engine did not return a PDF"
    );
    Ok(Export {
        name: format!("{}.pdf", safe_name(title, "mail")),
        bytes: bytes.into(),
    })
}

pub(crate) async fn system(file: Export, scope: Scope) -> Result<bool> {
    // No PreparePrint token: the portal shows its print dialog for this finished PDF.
    let data = scope
        .spawn_blocking_named("Prepare portal print file", move || -> Result<_> {
            let mut fd = tempfile::tempfile()?;
            fd.write_all(&file.bytes)?;
            fd.rewind()?;
            Ok(fd)
        })
        .await??;
    match PrintProxy::new()
        .await?
        .print(
            None,
            &file.name,
            &data,
            PrintOptions::default().set_modal(true),
        )
        .await?
        .response()
    {
        Ok(()) => Ok(true),
        Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(false),
        Err(e) => bail!(e),
    }
}
