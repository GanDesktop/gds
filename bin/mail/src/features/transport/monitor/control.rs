//! A cancellation applies to one read job. In-flight remote mutations finish with their original acknowledgement.
use anyhow::{Context, Result, bail};
use std::{
    io::{Read, Write},
    process::{Child, Output},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone)]
pub(in crate::features::transport) struct Control {
    cancelled: Arc<AtomicBool>,
    progress: Arc<dyn Fn(&str, u32) + Send + Sync>,
}
impl Control {
    pub(super) fn new(progress: impl Fn(&str, u32) + Send + Sync + 'static) -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            progress: Arc::new(progress),
        }
    }
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
    pub(super) fn stopped(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
    pub(in crate::features::transport) fn check(&self) -> Result<()> {
        if self.stopped() {
            bail!("Synchronization cancelled")
        }
        Ok(())
    }
    pub(in crate::features::transport) fn output(
        &self,
        mut child: Child,
        input: &[u8],
    ) -> Result<Output> {
        let mut stdin = child.stdin.take().context("Missing mail request pipe")?;
        let stdout = child.stdout.take();
        let mut stderr = child.stderr.take().context("Missing mail error pipe")?;
        std::thread::scope(|s| -> Result<_> {
            let request = s.spawn(move || stdin.write_all(input));
            let response = s.spawn(move || {
                let mut bytes = Vec::new();
                if let Some(mut stdout) = stdout {
                    stdout.read_to_end(&mut bytes)?;
                }
                Ok::<_, std::io::Error>(bytes)
            });
            let errors = s.spawn(move || {
                let mut bytes = Vec::new();
                stderr.read_to_end(&mut bytes).map(|_| bytes)
            });
            let status = loop {
                if self.stopped() {
                    let _ = child.kill();
                    break child.wait()?;
                }
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                std::thread::sleep(Duration::from_millis(35));
            };
            let written = request
                .join()
                .map_err(|_| anyhow::anyhow!("Request pipe stopped"))?;
            let stdout = response
                .join()
                .map_err(|_| anyhow::anyhow!("Response pipe stopped"))??;
            let stderr = errors
                .join()
                .map_err(|_| anyhow::anyhow!("Error pipe stopped"))??;
            self.check()?;
            if status.success() {
                written?;
            }
            Ok(Output {
                status,
                stdout,
                stderr,
            })
        })
    }
}

/// The account and optional monitor cancellation belong to this call's complete read transaction.
#[derive(Clone, Copy)]
pub(in crate::features::transport) struct ReadJob<'a> {
    pub(in crate::features::transport) account: &'a super::Account,
    pub(in crate::features::transport) control: Option<&'a Control>,
}

impl<'a> ReadJob<'a> {
    pub(in crate::features::transport) fn foreground(account: &'a super::Account) -> Self {
        Self {
            account,
            control: None,
        }
    }

    pub(super) fn monitored(account: &'a super::Account, control: &'a Control) -> Self {
        Self {
            account,
            control: Some(control),
        }
    }

    pub(in crate::features::transport) fn check(self) -> Result<()> {
        self.control.map_or(Ok(()), Control::check)
    }

    pub(in crate::features::transport) fn committed_page(
        self,
        folder: &str,
        count: u32,
    ) -> Result<()> {
        if let Some(task) = self.control {
            (task.progress)(folder, count);
        }
        self.check()
    }

    pub(in crate::features::transport) fn read(
        self,
        operation: &str,
        input: &[u8],
    ) -> Result<Vec<u8>> {
        self.check()?;
        super::super::worker_with_control(
            self.account,
            super::super::Protocol::Imap,
            operation,
            input,
            self.control,
        )
    }
}
