//! Shared `#[cfg(test)]` rendering and frame-waker helpers for `app`, `appearance`, and `ui`.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use zgui::atlas::{MemorySink, TextureSink};
use zgui::bits::DamageSet;
use zgui::platform::Surface;
use zgui::reactive::{FrameWaker, flush};
use zgui::render::{
    ExternalTexture, FrameOutcome, FrameStats, MemoryReport, RenderCapabilities, RenderTarget,
    Renderer, TextureHandle,
};
use zgui::runtime::AppError;
use zgui::scene::Scene;

#[derive(Debug, Default)]
pub(crate) struct HeadlessRenderer {
    atlas: MemorySink,
    target: Option<RenderTarget>,
}

impl Renderer for HeadlessRenderer {
    fn capabilities(&self) -> RenderCapabilities {
        RenderCapabilities::MINIMAL
    }

    fn configure(&mut self, target: RenderTarget) {
        self.target = Some(target);
    }

    fn target(&self) -> Option<RenderTarget> {
        self.target
    }

    fn register_external(&mut self, _texture: ExternalTexture) -> TextureHandle {
        TextureHandle(1)
    }

    fn release_external(&mut self, _handle: TextureHandle) {}

    fn memory(&self) -> MemoryReport {
        MemoryReport::default()
    }

    fn draw(&mut self, _scene: &Scene, _damage: &DamageSet) -> FrameOutcome {
        FrameOutcome::Presented(FrameStats::default())
    }

    fn texture_sink(&mut self) -> &mut dyn TextureSink {
        &mut self.atlas
    }
}

pub(crate) fn noop_renderer(
    _surface: &Arc<dyn Surface>,
    target: RenderTarget,
) -> Result<Box<dyn Renderer>, AppError> {
    let mut renderer = HeadlessRenderer::default();
    renderer.configure(target);
    Ok(Box::new(renderer))
}

#[derive(Default)]
pub(crate) struct NotifyWaker {
    wakes: Mutex<u64>,
    notify: Condvar,
}

impl FrameWaker for NotifyWaker {
    fn wake(&self) {
        let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
        *wakes += 1;
        self.notify.notify_all();
    }
}

impl NotifyWaker {
    pub(crate) fn wait_until(&self, timeout: Duration, mut settled: impl FnMut() -> bool) {
        let deadline = Instant::now() + timeout;
        loop {
            let seen = *self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            let outcome = flush();
            if settled() {
                return;
            }
            if outcome.needs_another_frame {
                continue;
            }
            let mut wakes = self.wakes.lock().unwrap_or_else(PoisonError::into_inner);
            while *wakes == seen {
                let remaining = deadline
                    .checked_duration_since(Instant::now())
                    .expect("UI frame waker timed out waiting for async event");
                let (guard, wait_result) = self
                    .notify
                    .wait_timeout(wakes, remaining)
                    .unwrap_or_else(PoisonError::into_inner);
                wakes = guard;
                assert!(
                    !wait_result.timed_out() || *wakes != seen,
                    "UI frame waker timed out waiting for async event"
                );
            }
        }
    }
}
