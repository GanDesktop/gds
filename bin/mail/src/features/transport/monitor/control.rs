//! A cancellation applies to one read job. In-flight remote mutations finish with their original acknowledgement.
use anyhow::{Context, Result, bail};
use std::{
    cell::RefCell,
    io::{Read, Write},
    process::{Child, Output},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone)]
pub(super) struct Control {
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
    fn check(&self) -> Result<()> {
        if self.stopped() {
            bail!("Synchronization cancelled")
        }
        Ok(())
    }
    pub(super) fn run<T>(&self, fnc: impl FnOnce() -> Result<T>) -> Result<T> {
        struct Restore(Option<Control>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.with(|c| c.replace(self.0.take()));
            }
        }
        let _restore = Restore(CURRENT.with(|c| c.replace(Some(self.clone()))));
        self.check()?;
        fnc()
    }
}
thread_local! {static CURRENT:RefCell<Option<Control>>=const{RefCell::new(None)};}
pub(in crate::features::transport) fn managed() -> bool {
    CURRENT.with(|c| c.borrow().is_some())
}
pub(in crate::features::transport) fn check() -> Result<()> {
    CURRENT.with(|c| c.borrow().as_ref().map_or(Ok(()), Control::check))
}
pub(in crate::features::transport) fn page(folder: &str, count: u32) {
    CURRENT.with(|c| {
        if let Some(task) = c.borrow().as_ref() {
            (task.progress)(folder, count);
        }
    });
}

pub(in crate::features::transport) fn output(mut child: Child, input: &[u8]) -> Result<Output> {
    let mut stdin = child.stdin.take().context("Missing mail request pipe")?;
    let mut stdout = child.stdout.take().context("Missing mail response pipe")?;
    let mut stderr = child.stderr.take().context("Missing mail error pipe")?;
    std::thread::scope(|s| -> Result<_> {
        let request = s.spawn(move || stdin.write_all(input));
        let response = s.spawn(move || {
            let mut bytes = Vec::new();
            stdout.read_to_end(&mut bytes).map(|_| bytes)
        });
        let errors = s.spawn(move || {
            let mut bytes = Vec::new();
            stderr.read_to_end(&mut bytes).map(|_| bytes)
        });
        let status = loop {
            if check().is_err() {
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
        check()?;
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
