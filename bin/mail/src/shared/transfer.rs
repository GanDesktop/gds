//! A transfer owns its subprocess until reaped. Cancellation can interrupt a blocked socket read.
use anyhow::{Result, bail, ensure};
use std::{
    io::Write,
    process::{Child, ExitStatus},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};
use tokio::sync::watch;

#[derive(Clone)]
pub(crate) struct Export {
    pub name: String,
    pub bytes: Arc<[u8]>,
}

impl Export {
    pub(crate) fn stream(&self, out: &mut dyn Write, control: &Control) -> Result<()> {
        let total = self.bytes.len() as u64;
        let mut done = 0;
        control.progress(done, Some(total));
        for bytes in self.bytes.chunks(64 * 1024) {
            control.check()?;
            out.write_all(bytes)?;
            done += bytes.len() as u64;
            control.progress(done, Some(total));
        }
        Ok(())
    }
}

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const COMMITTING: u8 = 2;

#[derive(Clone)]
pub(crate) struct Control(Arc<Inner>);
struct Inner {
    phase: AtomicU8,
    child: Mutex<Option<Child>>,
    progress: watch::Sender<(u64, Option<u64>)>,
}
impl Control {
    pub fn new() -> Self {
        Self(Arc::new(Inner {
            phase: AtomicU8::new(RUNNING),
            child: Mutex::new(None),
            progress: watch::channel((0, None)).0,
        }))
    }
    pub fn observe(&self) -> watch::Receiver<(u64, Option<u64>)> {
        self.0.progress.subscribe()
    }
    pub fn progress(&self, bytes: u64, total: Option<u64>) {
        self.0.progress.send_replace((bytes, total));
    }
    pub fn cancelled(&self) -> bool {
        self.0.phase.load(Ordering::Acquire) == CANCELLED
    }
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled(), "Transfer cancelled");
        Ok(())
    }
    pub fn cancel(&self) {
        if self
            .0
            .phase
            .compare_exchange(RUNNING, CANCELLED, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
            && let Some(child) = self.0.child.lock().expect("transfer child").as_mut()
        {
            let _ = child.kill();
        }
    }
    pub fn commit(&self) -> Result<()> {
        ensure!(
            self.0
                .phase
                .compare_exchange(RUNNING, COMMITTING, Ordering::AcqRel, Ordering::Acquire)
                .is_ok(),
            "Transfer cancelled"
        );
        Ok(())
    }
    pub fn attach(&self, mut child: Child) -> Result<()> {
        let mut slot = self.0.child.lock().expect("transfer child");
        if self.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Transfer cancelled");
        }
        *slot = Some(child);
        Ok(())
    }
    pub fn reap(&self, abort: bool) -> Result<ExitStatus> {
        loop {
            {
                let mut slot = self.0.child.lock().expect("transfer child");
                let child = slot.as_mut().expect("attached transfer child");
                if abort {
                    let _ = child.kill();
                }
                if let Some(status) = child.try_wait()? {
                    slot.take();
                    return Ok(status);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
}
