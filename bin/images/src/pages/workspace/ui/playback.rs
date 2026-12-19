//! Drift-free animated image playback controller for GIF, Animated WebP, and APNG documents.

use std::{
    cell::{Cell, RefCell},
    sync::Arc,
    time::Duration,
};

use gds::service::{
    image::{
        PixelRect,
        animation::{Animation, AnimationLimits, decode_animation_bytes},
    },
    task_manager::Owner as TaskOwner,
};
use image::{
    ImageEncoder as _,
    codecs::png::{CompressionType, FilterType, PngEncoder},
};
use zgui::prelude::*;
use zgui_image::ImageBytes;

use super::*;
use crate::features::edit_canvas::ToolMode;

/// Maximum single-tile edge for direct zero-copy animation frame uploads.
/// Larger animated canvases fall back to the tiled compositor pipeline.
const DIRECT_FRAME_MAX_EDGE: u32 = 4096;

/// Target maximum pixel edge for Inspector per-frame selector thumbnails.
const FRAME_THUMB_MAX_EDGE: u32 = 96;

const MIN_SCALED_FRAME_DELAY_SECS: f64 = 0.01;
const MAX_SCALED_FRAME_DELAY_SECS: f64 = 60.0;

/// Discrete playback speed multipliers available in the animation Inspector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum PlaybackSpeed {
    Quarter,
    Half,
    #[default]
    Normal,
    Fast,
    Double,
}

impl PlaybackSpeed {
    pub(super) const ALL: [Self; 5] = [
        Self::Quarter,
        Self::Half,
        Self::Normal,
        Self::Fast,
        Self::Double,
    ];

    pub(super) const fn label(self) -> &'static str {
        match self {
            Self::Quarter => "0.25×",
            Self::Half => "0.5×",
            Self::Normal => "1×",
            Self::Fast => "1.5×",
            Self::Double => "2×",
        }
    }

    pub(super) const fn multiplier(self) -> f64 {
        match self {
            Self::Quarter => 0.25,
            Self::Half => 0.5,
            Self::Normal => 1.0,
            Self::Fast => 1.5,
            Self::Double => 2.0,
        }
    }

    pub(super) fn scale_delay(self, delay: Duration) -> Duration {
        let scaled = delay.as_secs_f64() / self.multiplier();
        Duration::from_secs_f64(
            scaled.clamp(MIN_SCALED_FRAME_DELAY_SECS, MAX_SCALED_FRAME_DELAY_SECS),
        )
    }
}

/// Why animated frame playback could not be enabled for a multi-frame document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnimationUnavailableReason {
    UnsupportedFormat,
    OverBudget,
    SingleFrame,
    DecodeFailed,
}

/// Lifecycle of asynchronous multi-frame animation decoding for the active document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum AnimationLoadStatus {
    #[default]
    Idle,
    Decoding,
    Ready {
        frame_count: usize,
        truncated: bool,
    },
    Unavailable(AnimationUnavailableReason),
}

impl AnimationLoadStatus {
    pub(super) const fn frame_count(self) -> usize {
        match self {
            Self::Ready { frame_count, .. } => frame_count,
            Self::Idle | Self::Decoding | Self::Unavailable(_) => 1,
        }
    }
}

pub(super) struct PlaybackState {
    pub(super) playing: RwSignal<bool, LocalStorage>,
    pub(super) frame_index: RwSignal<usize, LocalStorage>,
    pub(super) status: RwSignal<AnimationLoadStatus, LocalStorage>,
    pub(super) speed: RwSignal<PlaybackSpeed, LocalStorage>,
    pub(super) thumbnails_version: RwSignal<u64, LocalStorage>,
    thumbnails: RefCell<Vec<Option<ImageBytes>>>,
    completed_loops: Cell<u32>,
    scope: RefCell<Option<TaskOwner>>,
    thumb_scope: RefCell<Option<TaskOwner>>,
}

impl PlaybackState {
    pub(super) fn new() -> Self {
        Self {
            playing: RwSignal::new_local(false),
            frame_index: RwSignal::new_local(0),
            status: RwSignal::new_local(AnimationLoadStatus::Idle),
            speed: RwSignal::new_local(PlaybackSpeed::Normal),
            thumbnails_version: RwSignal::new_local(0),
            thumbnails: RefCell::new(Vec::new()),
            completed_loops: Cell::new(0),
            scope: RefCell::new(None),
            thumb_scope: RefCell::new(None),
        }
    }
}

fn fit_thumb_dimensions(w: u32, h: u32, max_edge: u32) -> (u32, u32) {
    if w >= h {
        let th = ((u64::from(h) * u64::from(max_edge)) / u64::from(w.max(1))) as u32;
        (max_edge, th.max(1))
    } else {
        let tw = ((u64::from(w) * u64::from(max_edge)) / u64::from(h.max(1))) as u32;
        (tw.max(1), max_edge)
    }
}

fn encode_frame_thumbnail_png(rgba: &image::RgbaImage) -> Option<Vec<u8>> {
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let resized;
    let src = if w.max(h) > FRAME_THUMB_MAX_EDGE {
        let (tw, th) = fit_thumb_dimensions(w, h, FRAME_THUMB_MAX_EDGE);
        resized = image::imageops::resize(rgba, tw, th, image::imageops::FilterType::Triangle);
        &resized
    } else {
        rgba
    };
    let mut buf = Vec::new();
    let encoder = PngEncoder::new_with_quality(&mut buf, CompressionType::Fast, FilterType::Sub);
    encoder
        .write_image(
            src.as_raw(),
            src.width(),
            src.height(),
            image::ExtendedColorType::Rgba8,
        )
        .ok()?;
    Some(buf)
}

impl Page {
    fn cancel_playback_scope(self) {
        if let Some(scope) = self.window().playback.scope.borrow_mut().take() {
            scope.cancel();
        }
    }

    fn cancel_thumb_scope(self) {
        if let Some(scope) = self.window().playback.thumb_scope.borrow_mut().take() {
            scope.cancel();
        }
    }

    pub(super) fn frame_thumbnail_url(self, index: usize) -> Option<String> {
        self.window()
            .playback
            .thumbnails
            .borrow()
            .get(index)
            .and_then(|slot| slot.as_ref().map(ImageBytes::url))
    }

    fn playback_blocked(self) -> bool {
        let w = self.window();
        w.busy.get_untracked()
            || self.is_loading_untracked()
            || w.subpage.get_untracked().is_open()
            || w.confirm.is_open_untracked()
            || w.resize_dialog.is_open_untracked()
            || w.export_dialog.is_open_untracked()
            || w.metadata_dialog.is_open_untracked()
            || w.about.get_untracked()
    }

    pub(super) fn stop_playback(self) {
        self.cancel_playback_scope();
        self.cancel_thumb_scope();
        let pb = &self.window().playback;
        pb.completed_loops.set(0);
        let had_thumbs = {
            let mut thumbs = pb.thumbnails.borrow_mut();
            let non_empty = !thumbs.is_empty();
            thumbs.clear();
            non_empty
        };
        if had_thumbs {
            pb.thumbnails_version.update(|v| *v += 1);
        }
        if pb.playing.get_untracked() {
            pb.playing.set(false);
        }
        if pb.frame_index.get_untracked() != 0 {
            pb.frame_index.set(0);
        }
        if pb.status.get_untracked() != AnimationLoadStatus::Idle {
            pb.status.set(AnimationLoadStatus::Idle);
        }
        if pb.speed.get_untracked() != PlaybackSpeed::Normal {
            pb.speed.set(PlaybackSpeed::Normal);
        }
    }

    pub(super) fn pause_playback(self) {
        self.cancel_playback_scope();
        let pb = &self.window().playback;
        if pb.playing.get_untracked() {
            pb.playing.set(false);
        }
    }

    pub(super) fn set_playback_speed(self, speed: PlaybackSpeed) {
        let pb = &self.window().playback;
        if pb.speed.get_untracked() == speed {
            return;
        }
        pb.speed.set(speed);
        if pb.playing.get_untracked() {
            // Restart timer immediately so speed changes take effect without waiting out slow frames.
            self.start_playback();
        }
    }

    pub(super) fn start_playback(self) {
        if self.playback_blocked() {
            return;
        }
        let w = self.window();
        let Some((animation, current_index)) = self.read(|s| {
            let doc = s.doc.as_ref()?;
            let anim = doc.animation.as_ref()?;
            (anim.frame_count() > 1).then(|| (Arc::clone(anim), doc.frame_index))
        }) else {
            return;
        };

        // If a finite loop finished on the last frame, restart cleanly from frame 0.
        let loops = w.playback.completed_loops.get();
        let start_index = if animation.next_step(current_index, loops).is_none() {
            w.playback.completed_loops.set(0);
            let moved = self.change(|s| s.doc.as_mut().is_some_and(|d| d.set_frame_index(0)));
            w.playback.frame_index.set(0);
            if moved {
                self.present_active_frame();
            }
            0
        } else {
            current_index
        };

        let Some(raw_delay) = animation.frame(start_index).map(|f| f.delay) else {
            return;
        };
        let first_delay = w.playback.speed.get_untracked().scale_delay(raw_delay);

        self.cancel_playback_scope();
        let epoch = w.epoch.get();
        let playback_scope = w.scope.named_child("Animate image frames");
        let cancel = playback_scope.token();
        *w.playback.scope.borrow_mut() = Some(playback_scope);
        w.playback.playing.set(true);

        self.local(async move {
            let mut deadline = tokio::time::Instant::now() + first_delay;
            loop {
                enum Tick {
                    Cancelled,
                    Advance,
                }
                let tick = tokio::select! {
                    biased;
                    () = cancel.cancelled() => Tick::Cancelled,
                    () = tokio::time::sleep_until(deadline) => Tick::Advance,
                };
                if matches!(tick, Tick::Cancelled) {
                    break;
                }
                let w = self.window();
                if w.epoch.get() != epoch {
                    break;
                }
                if self.playback_blocked() {
                    self.pause_playback();
                    break;
                }

                let loops = w.playback.completed_loops.get();
                let step = self.change(|s| {
                    let doc = s.doc.as_mut()?;
                    let anim = doc.animation.as_ref()?;
                    let next = anim.next_step(doc.frame_index, loops)?;
                    let delay = anim.frame(next.frame_index)?.delay;
                    doc.set_frame_index(next.frame_index);
                    Some((next, delay))
                });

                let Some((next, raw_next_delay)) = step else {
                    self.pause_playback();
                    break;
                };

                let next_delay = w.playback.speed.get_untracked().scale_delay(raw_next_delay);
                w.playback.completed_loops.set(next.completed_loops);
                w.playback.frame_index.set(next.frame_index);
                self.present_active_frame();

                let now = tokio::time::Instant::now();
                let target = deadline + next_delay;
                // Avoid catch-up bursts if the process was suspended or occluded.
                deadline = if target + next_delay < now {
                    now + next_delay
                } else {
                    target
                };
            }
        });
    }

    pub(super) fn toggle_playback(self) {
        if self.window().playback.playing.get_untracked() {
            self.pause_playback();
        } else {
            self.start_playback();
        }
    }

    pub(super) fn step_frame(self, delta: isize) {
        let target = self.read(|s| {
            let doc = s.doc.as_ref()?;
            let count = doc.frame_count();
            (count > 1)
                .then(|| (doc.frame_index as isize + delta).rem_euclid(count as isize) as usize)
        });
        if let Some(target) = target {
            self.seek_frame(target);
        }
    }

    pub(super) fn seek_frame(self, index: usize) {
        let w = self.window();
        if w.busy.get_untracked() || self.is_loading_untracked() {
            return;
        }
        self.pause_playback();
        let moved = self.change(|s| {
            let doc = s.doc.as_mut()?;
            let count = doc.frame_count();
            if count <= 1 {
                return None;
            }
            let target = index.min(count - 1);
            let changed = doc.set_frame_index(target);
            Some((target, changed))
        });
        if let Some((target, changed)) = moved {
            w.playback.completed_loops.set(0);
            if w.playback.frame_index.get_untracked() != target {
                w.playback.frame_index.set(target);
            }
            if changed {
                self.present_active_frame();
            }
        }
    }

    /// Presents the active animation frame immediately via zero-copy single-tile upload when
    /// unedited and within GPU texture bounds, or delegates to the compositor otherwise.
    pub(super) fn present_active_frame(self) {
        let handled_directly = self.change(|s| {
            let Some(doc) = s.doc.as_ref() else {
                return true;
            };
            if doc.has_unbaked_ops() || s.tool.transient_annotations(doc).is_some() {
                return false;
            }
            let rgba = doc.active_frame_rgba();
            let (width, height) = rgba.dimensions();
            if width == 0
                || height == 0
                || width > DIRECT_FRAME_MAX_EDGE
                || height > DIRECT_FRAME_MAX_EDGE
            {
                return false;
            }
            s.frame = Some(PreparedPayload {
                tiles: vec![(PixelRect::new(0, 0, width, height), Arc::clone(rgba))],
                width,
                height,
            });
            true
        });
        if handled_directly {
            self.repaint();
        } else {
            self.render();
        }
    }

    fn generate_frame_thumbnails(self, epoch: u64, animation: Arc<Animation>) {
        self.cancel_thumb_scope();
        let w = self.window();
        let thumb_scope = w.scope.named_child("Generate animation frame thumbnails");
        let cancel = thumb_scope.token();
        *w.playback.thumb_scope.borrow_mut() = Some(thumb_scope);

        self.background(
            "Encode animation frame thumbnails",
            move || {
                let mut encoded = Vec::with_capacity(animation.frames.len());
                for frame in &animation.frames {
                    if cancel.is_cancelled() {
                        return Ok(Vec::new());
                    }
                    encoded.push(encode_frame_thumbnail_png(&frame.rgba));
                }
                Ok(encoded)
            },
            move |result| {
                let w = self.window();
                if w.epoch.get() != epoch {
                    return;
                }
                let Ok(pngs) = result else {
                    return;
                };
                if pngs.is_empty() {
                    return;
                }
                let registered: Vec<Option<ImageBytes>> = pngs
                    .into_iter()
                    .map(|bytes| bytes.map(ImageBytes::new))
                    .collect();
                *w.playback.thumbnails.borrow_mut() = registered;
                w.playback.thumbnails_version.update(|v| *v += 1);
            },
        );
    }

    pub(super) fn attach_animation(self, epoch: u64, animation: Arc<Animation>) {
        let w = self.window();
        if w.epoch.get() != epoch {
            return;
        }
        let count = animation.frame_count();
        if count <= 1 {
            w.playback.status.set(AnimationLoadStatus::Unavailable(
                AnimationUnavailableReason::SingleFrame,
            ));
            return;
        }
        let truncated = animation.truncated;
        let installed = self.change(|s| {
            let doc = s.doc.as_mut()?;
            doc.set_animation(Arc::clone(&animation));
            if !animation.truncated
                && let Ok(exact) = u32::try_from(count)
            {
                doc.decoded.metadata.technical.frame_count = Some(exact);
                if let Some(meta) = s.metadata.as_mut() {
                    meta.bundle.technical.frame_count = Some(exact);
                }
            }
            if !doc.supports_editing() && s.tool.tool.requires_editing() {
                s.tool.set_tool(ToolMode::Pan, &mut s.history);
            }
            let has_edits = doc.has_unbaked_ops() || s.tool.is_pointer_gesture();
            Some(has_edits)
        });
        let Some(has_edits) = installed else {
            return;
        };
        w.playback.completed_loops.set(0);
        w.playback.frame_index.set(0);
        w.playback.status.set(AnimationLoadStatus::Ready {
            frame_count: count,
            truncated,
        });
        self.changed();
        self.generate_frame_thumbnails(epoch, animation);
        if !has_edits {
            self.start_playback();
        }
    }

    pub(super) fn decode_animation_for_current(self, epoch: u64) {
        let w = self.window();
        let cancel = w.cancel.borrow().clone();
        enum AnimPlan {
            None,
            Unsupported,
            Decode {
                bytes: Arc<[u8]>,
                format: gds::service::image::source::Format,
                metadata: gds::service::image::metadata::MetadataBundle,
            },
        }
        let plan = self.read(|s| {
            let Some(doc) = s.doc.as_ref() else {
                return AnimPlan::None;
            };
            if doc.decoded.may_be_animated() {
                AnimPlan::Decode {
                    bytes: Arc::clone(&doc.decoded.source_bytes),
                    format: doc.decoded.format,
                    metadata: doc.decoded.metadata.clone(),
                }
            } else if doc.is_animated_media() {
                AnimPlan::Unsupported
            } else {
                AnimPlan::None
            }
        });
        let (bytes, format, metadata) = match plan {
            AnimPlan::None => {
                w.playback.status.set(AnimationLoadStatus::Idle);
                return;
            }
            AnimPlan::Unsupported => {
                w.playback.status.set(AnimationLoadStatus::Unavailable(
                    AnimationUnavailableReason::UnsupportedFormat,
                ));
                return;
            }
            AnimPlan::Decode {
                bytes,
                format,
                metadata,
            } => (bytes, format, metadata),
        };
        w.playback.status.set(AnimationLoadStatus::Decoding);
        self.background(
            "Decode animation frames",
            move || {
                Ok(decode_animation_bytes(
                    &bytes,
                    format,
                    &metadata,
                    AnimationLimits::default(),
                    &cancel,
                )?)
            },
            move |result| {
                if self.window().epoch.get() != epoch {
                    return;
                }
                match result {
                    Ok(Some(animation)) if animation.frame_count() > 1 => {
                        self.attach_animation(epoch, Arc::new(animation));
                    }
                    Ok(Some(_) | None) => {
                        let is_animated_media = self.read(|s| {
                            s.doc
                                .as_ref()
                                .is_some_and(DocumentState::is_animated_media)
                        });
                        self.window().playback.status.set(if is_animated_media {
                            AnimationLoadStatus::Unavailable(
                                AnimationUnavailableReason::SingleFrame,
                            )
                        } else {
                            AnimationLoadStatus::Idle
                        });
                    }
                    Err(err) => {
                        if matches!(
                            err.downcast_ref::<gds::service::image::Error>(),
                            Some(gds::service::image::Error::Cancelled)
                        ) {
                            return;
                        }
                        tracing::warn!(error = %err, "animation frame decoding failed; keeping first frame");
                        let reason = match err.downcast_ref::<gds::service::image::Error>() {
                            Some(
                                gds::service::image::Error::TooLarge { .. }
                                | gds::service::image::Error::DimensionsTooLarge { .. },
                            ) => AnimationUnavailableReason::OverBudget,
                            _ => AnimationUnavailableReason::DecodeFailed,
                        };
                        self.window()
                            .playback
                            .status
                            .set(AnimationLoadStatus::Unavailable(reason));
                    }
                }
            },
        );
    }
}
