//! Targeted IMAP section reads. The connection and section identity are frozen at selection.
use super::{Account, Protocol};
use crate::{entities::message::safe_name, shared::transfer::Control};
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
};

#[derive(Debug, Serialize, Deserialize, Clone)]
pub(crate) struct Part {
    pub section: String,
    pub name: String,
    pub mime: String,
    pub wire_bytes: u64,
    pub encoding: String,
    pub inline: bool,
}
#[derive(Clone)]
pub(crate) struct Letter {
    pub account: Account,
    pub folder: String,
    pub epoch: u32,
    pub uid: u32,
}
#[derive(Serialize)]
struct Request<'a> {
    folder: &'a str,
    epoch: u32,
    uid: u32,
    #[serde(flatten)]
    part: Option<&'a Part>,
}
impl Letter {
    fn request(
        &self,
        operation: &str,
        part: Option<&Part>,
        control: &Control,
        mut line: impl FnMut(&str) -> Result<()>,
    ) -> Result<()> {
        control.check()?;
        let mut command =
            Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
        self.account
            .configure_worker(&mut command, Protocol::Imap)?;
        control.check()?;
        let script = concat!(
            "__name__='gds_mail_attachments'\n",
            include_str!("mail_worker.py"),
            "\n",
            include_str!("attachments_worker.py")
        );
        let mut child = command
            .args([
                "-I",
                "-B",
                "-c",
                &crate::shared::network::python(script),
                operation,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().context("Missing IMAP input")?;
        let stdout = child.stdout.take().context("Missing IMAP output")?;
        control.attach(child)?;
        let protocol: Result<()> = (|| {
            serde_json::to_writer(
                stdin,
                &Request {
                    folder: &self.folder,
                    epoch: self.epoch,
                    uid: self.uid,
                    part,
                },
            )?;
            for row in BufReader::new(stdout).lines() {
                control.check()?;
                line(&row?)?;
            }
            Ok(())
        })();
        let exit = control.reap(protocol.is_err())?;
        control.check()?;
        protocol?;
        ensure!(exit.success(), "IMAP attachment worker stopped");
        Ok(())
    }
    pub fn list(&self, control: &Control) -> Result<Vec<Part>> {
        let mut items = None;
        self.request("list", None, control, |line| {
            if let Ok(error) = serde_json::from_str::<Failure>(line) {
                bail!(error.error);
            }
            let mut rows: Vec<Part> = serde_json::from_str(line)?;
            for row in &mut rows {
                let extension = match row.mime.as_str() {
                    "message/rfc822" | "message/global" => "eml",
                    "text/calendar" => "ics",
                    "application/pdf" => "pdf",
                    "image/png" => "png",
                    "image/jpeg" => "jpg",
                    _ => "bin",
                };
                row.name = safe_name(&row.name, &format!("part-{}.{extension}", row.section));
            }
            items = Some(rows);
            Ok(())
        })?;
        items.context("No IMAP attachment list")
    }
    pub fn stream(&self, part: &Part, target: &mut dyn Write, control: &Control) -> Result<()> {
        self.bytes("download", Some(part), target, control)
    }
    pub fn body(&self, control: &Control) -> Result<Vec<u8>> {
        let mut raw = Vec::new();
        self.bytes("body", None, &mut raw, control)?;
        Ok(raw)
    }
    fn bytes(
        &self,
        operation: &str,
        part: Option<&Part>,
        target: &mut dyn Write,
        control: &Control,
    ) -> Result<()> {
        let mut done = false;
        let mut total = part.map(|p| p.wire_bytes);
        control.progress(0, total);
        self.request(operation, part, control, |line| {
            match serde_json::from_str(line)? {
                Frame::Start { total: size } => {
                    total = Some(size);
                    control.progress(0, total);
                }
                Frame::Data { at, data } => {
                    target.write_all(&STANDARD.decode(data)?)?;
                    control.progress(at, total);
                }
                Frame::Done { done: complete } => done = complete,
                Frame::Failure(e) => bail!(e.error),
            }
            Ok(())
        })?;
        ensure!(done, "Incomplete attachment transfer");
        Ok(())
    }
}
#[derive(Deserialize)]
struct Failure {
    error: String,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Frame {
    Start { total: u64 },
    Data { at: u64, data: String },
    Done { done: bool },
    Failure(Failure),
}
