use crate::entities::pop3::Source;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    env,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};
#[derive(Debug, Deserialize)]
pub(super) struct Item {
    pub uidl: String,
    pub bytes: u64,
}
pub(super) struct Session {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    pub items: Vec<Item>,
}
impl Session {
    pub fn open(source: &Source, password: String) -> Result<Self> {
        let mut cmd =
            Command::new(env::var_os("GDS_MAIL_PYTHON").unwrap_or_else(|| "python3".into()));
        cmd.env_clear();
        // Use the platform CA paths, including a system- or administrator-provided trust bundle.
        for key in ["PATH", "SSL_CERT_FILE", "SSL_CERT_DIR", "NIX_SSL_CERT_FILE"] {
            if let Some(val) = env::var_os(key) {
                cmd.env(key, val);
            }
        }
        crate::shared::network::Route::default().configure(&mut cmd)?;
        let mut child = cmd
            .args([
                "-I",
                "-B",
                "-c",
                &crate::shared::network::python(include_str!("worker.py")),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Start the local POP3 transport")?;
        let input = child.stdin.take().context("Missing POP3 input")?;
        let output = BufReader::new(child.stdout.take().context("Missing POP3 output")?);
        let mut this = Self {
            child,
            input,
            output,
            items: vec![],
        };
        #[derive(Serialize)]
        struct Hello<'a> {
            endpoint: &'a crate::entities::accounts::Endpoint,
            password: String,
        }
        this.send(&Hello {
            endpoint: &source.settings.endpoint,
            password,
        })?;
        this.items = this.read()?;
        Ok(this)
    }
    fn send(&mut self, value: &impl Serialize) -> Result<()> {
        serde_json::to_writer(&mut self.input, value)?;
        self.input.write_all(b"\n")?;
        self.input.flush()?;
        Ok(())
    }
    fn read<T: DeserializeOwned>(&mut self) -> Result<T> {
        let mut line = String::new();
        ensure!(
            self.output.read_line(&mut line)? > 0,
            "POP3 connection closed before acknowledgement"
        );
        let value: Value = serde_json::from_str(&line)?;
        if let Some(err) = value.get("error").and_then(Value::as_str) {
            bail!("POP3: {err}");
        }
        Ok(serde_json::from_value(value)?)
    }
    fn acknowledged(&mut self, request: Value) -> Result<u64> {
        #[derive(Deserialize)]
        struct Ack {
            ok: u64,
        }
        self.send(&request)?;
        Ok(self.read::<Ack>()?.ok)
    }
    pub fn download(&mut self, uidl: &str, path: &Path) -> Result<()> {
        self.acknowledged(json!({"op":"get","uidl":uidl,"path":path}))?;
        Ok(())
    }
    pub fn delete(&mut self, uidls: &[&str]) -> Result<()> {
        let done = self
            .acknowledged(json!({"op":"delete","uidls":uidls}))
            .context(
                "POP3 deletion was not confirmed. Preview the current server contents again",
            )?;
        ensure!(
            done == uidls.len() as u64,
            "Incomplete POP3 deletion confirmation"
        );
        Ok(())
    }
    pub fn quit(&mut self) -> Result<()> {
        self.acknowledged(json!({"op":"quit"}))?;
        Ok(())
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
