//! Modal dialogs for image resizing and interactive export.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gds::{
    i18n::{text, text_untracked},
    service::image::{
        metadata::EditableFields,
        ops::{MAX_RESIZE_EDGE_PX, MAX_RESIZE_RGBA_BYTES, validate_resize_dimensions},
        source::Format,
    },
    ui::{
        IconButtonProps, IconName, SpinnerProps, ToggleSwitchProps, ToggleSwitchSize,
        button::ButtonSize,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::InputFieldProps,
    },
};
use image::RgbaImage;
use tokio_util::sync::CancellationToken;
use zgui::{
    component,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    vocab::{Key, NamedKey},
};
use zgui_ui::{SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SliderProps};
use zgui_ui_primitives::Binding;

use super::super::{CachedExport, Page};
use crate::{
    entities::preferences::{MAX_JPEG_QUALITY, MIN_JPEG_QUALITY},
    features::export::{self, EXPORT_FORMATS, ExportOptions, PixelSource},
    shared::format::format_byte_size,
};

const ESTIMATE_DEBOUNCE_MS: u64 = 180;

pub(super) fn parse_positive_dimension(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|&value| (1..=MAX_RESIZE_EDGE_PX).contains(&value))
}

pub(super) fn max_scale_percent_for((ow, oh): (u32, u32)) -> f64 {
    let ow = f64::from(ow.max(1));
    let oh = f64::from(oh.max(1));
    let max_by_edge =
        (f64::from(MAX_RESIZE_EDGE_PX) / ow).min(f64::from(MAX_RESIZE_EDGE_PX) / oh) * 100.0;
    let max_by_bytes = ((MAX_RESIZE_RGBA_BYTES as f64 / 4.0) / (ow * oh)).sqrt() * 100.0;
    max_by_edge.min(max_by_bytes).max(100.0)
}

pub(super) fn parse_scale_percent(text: &str, source_dims: (u32, u32)) -> Option<f64> {
    let limit = max_scale_percent_for(source_dims) + 0.5;
    text.trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|&value| value.is_finite() && value > 0.0 && value <= limit)
}

fn clamp_aspect_pair((ow, oh): (u32, u32), desired_w: f64, desired_h: f64) -> (u32, u32) {
    let ow = f64::from(ow.max(1));
    let oh = f64::from(oh.max(1));
    let mut w = desired_w.max(1.0);
    let mut h = desired_h.max(1.0);
    let edge_cap = f64::from(MAX_RESIZE_EDGE_PX);
    if w > edge_cap || h > edge_cap {
        let shrink = (edge_cap / w).min(edge_cap / h);
        w *= shrink;
        h *= shrink;
    }
    let max_pixels = (MAX_RESIZE_RGBA_BYTES / 4) as f64;
    if w * h > max_pixels {
        let shrink = (max_pixels / (w * h)).sqrt();
        w *= shrink;
        h *= shrink;
    }
    let mut tw = (w.round() as u32).clamp(1, MAX_RESIZE_EDGE_PX);
    let mut th = (h.round() as u32).clamp(1, MAX_RESIZE_EDGE_PX);
    while validate_resize_dimensions(tw, th).is_err() && (tw > 1 || th > 1) {
        if f64::from(tw) / ow >= f64::from(th) / oh && tw > 1 {
            tw -= 1;
        } else if th > 1 {
            th -= 1;
        } else {
            tw -= 1;
        }
    }
    (tw, th)
}

pub(super) fn scale_dimension_preserving_aspect(value: u32, from: u32, to: u32) -> (u32, u32) {
    let ratio = f64::from(to.max(1)) / f64::from(from.max(1));
    let desired_primary = f64::from(value.max(1));
    let desired_secondary = desired_primary * ratio;
    clamp_aspect_pair((from, to), desired_primary, desired_secondary)
}

fn format_scale_percent(pct: f64) -> String {
    let rounded = pct.round();
    if (pct - rounded).abs() < 0.05 {
        format!("{}", rounded as i64)
    } else {
        format!("{pct:.1}")
    }
}

pub(super) fn apply_percent_to_dims((ow, oh): (u32, u32), pct: f64) -> (u32, u32) {
    let factor = pct / 100.0;
    clamp_aspect_pair((ow, oh), f64::from(ow) * factor, f64::from(oh) * factor)
}

const fn format_key(format: Format) -> &'static str {
    match format {
        Format::Png => "png",
        Format::Jpeg => "jpeg",
        Format::WebP => "webp",
        Format::Bmp => "bmp",
        Format::Tiff => "tiff",
        Format::Qoi => "qoi",
        _ => "png",
    }
}

fn parse_format_key(key: &str) -> Option<Format> {
    EXPORT_FORMATS
        .into_iter()
        .find(|&fmt| format_key(fmt) == key)
}

fn format_option_label(format: Format, tracked: bool) -> String {
    let detail_key = match format {
        Format::Png | Format::WebP | Format::Tiff | Format::Qoi => "export-format-lossless",
        Format::Jpeg => "export-format-lossy",
        Format::Bmp => "export-format-uncompressed",
        _ => return format.label().to_owned(),
    };
    let detail = if tracked {
        text(detail_key)
    } else {
        text_untracked(detail_key)
    };
    format!("{} — {detail}", format.label())
}

#[derive(Clone, Copy)]
struct DimensionSignals {
    source_dims: RwSignal<(u32, u32), LocalStorage>,
    width_text: RwSignal<String, LocalStorage>,
    height_text: RwSignal<String, LocalStorage>,
    scale_text: RwSignal<String, LocalStorage>,
    lock_aspect: RwSignal<bool, LocalStorage>,
}

impl DimensionSignals {
    fn new() -> Self {
        Self {
            source_dims: RwSignal::new_local((1u32, 1u32)),
            width_text: RwSignal::new_local(String::new()),
            height_text: RwSignal::new_local(String::new()),
            scale_text: RwSignal::new_local("100".to_owned()),
            lock_aspect: RwSignal::new_local(true),
        }
    }

    fn reset(self, dims: (u32, u32)) {
        self.source_dims.set(dims);
        self.width_text.set(dims.0.to_string());
        self.height_text.set(dims.1.to_string());
        self.scale_text.set("100".to_owned());
        self.lock_aspect.set(true);
    }

    fn parsed_dims(self) -> Memo<Option<(u32, u32)>> {
        Memo::new(move |_| {
            let source = self.source_dims.get();
            let raw_scale = self.scale_text.get();
            if !raw_scale.trim().is_empty() && parse_scale_percent(&raw_scale, source).is_none() {
                return None;
            }
            let tw = parse_positive_dimension(&self.width_text.get())?;
            let th = parse_positive_dimension(&self.height_text.get())?;
            validate_resize_dimensions(tw, th).ok()?;
            Some((tw, th))
        })
    }
}

fn sync_scale_from_dims(dims: DimensionSignals, tw: u32, th: u32) {
    let (ow, oh) = dims.source_dims.get_untracked();
    let px = f64::from(tw) * 100.0 / f64::from(ow.max(1));
    let py = f64::from(th) * 100.0 / f64::from(oh.max(1));
    if dims.lock_aspect.get_untracked() || (px - py).abs() < 0.6 {
        dims.scale_text.set(format_scale_percent(px));
    } else {
        dims.scale_text.set(String::new());
    }
}

#[component]
fn DimensionsScaleFields(dims: DimensionSignals, on_submit: UnsyncCallback<()>) -> impl IntoView {
    let width_binding = Binding::controlled(
        Signal::derive_local(move || dims.width_text.get()),
        move |next: String| {
            dims.width_text.set(next.clone());
            if let Some(tw) = parse_positive_dimension(&next) {
                let (ow, oh) = dims.source_dims.get_untracked();
                let (tw, th) = if dims.lock_aspect.get_untracked() {
                    let (clamped_w, clamped_h) = scale_dimension_preserving_aspect(tw, ow, oh);
                    if clamped_w != tw {
                        dims.width_text.set(clamped_w.to_string());
                    }
                    dims.height_text.set(clamped_h.to_string());
                    (clamped_w, clamped_h)
                } else {
                    (
                        tw,
                        parse_positive_dimension(&dims.height_text.get_untracked()).unwrap_or(oh),
                    )
                };
                sync_scale_from_dims(dims, tw, th);
            }
        },
    );
    let height_binding = Binding::controlled(
        Signal::derive_local(move || dims.height_text.get()),
        move |next: String| {
            dims.height_text.set(next.clone());
            if let Some(th) = parse_positive_dimension(&next) {
                let (ow, oh) = dims.source_dims.get_untracked();
                let (tw, th) = if dims.lock_aspect.get_untracked() {
                    let (clamped_h, clamped_w) = scale_dimension_preserving_aspect(th, oh, ow);
                    if clamped_h != th {
                        dims.height_text.set(clamped_h.to_string());
                    }
                    dims.width_text.set(clamped_w.to_string());
                    (clamped_w, clamped_h)
                } else {
                    (
                        parse_positive_dimension(&dims.width_text.get_untracked()).unwrap_or(ow),
                        th,
                    )
                };
                sync_scale_from_dims(dims, tw, th);
            }
        },
    );
    let scale_binding = Binding::controlled(
        Signal::derive_local(move || dims.scale_text.get()),
        move |next: String| {
            dims.scale_text.set(next.clone());
            let source = dims.source_dims.get_untracked();
            if let Some(pct) = parse_scale_percent(&next, source) {
                let (tw, th) = apply_percent_to_dims(source, pct);
                dims.width_text.set(tw.to_string());
                dims.height_text.set(th.to_string());
            }
        },
    );

    let budget_exceeded = Memo::new(move |_| {
        let Some(tw) = parse_positive_dimension(&dims.width_text.get()) else {
            return false;
        };
        let Some(th) = parse_positive_dimension(&dims.height_text.get()) else {
            return false;
        };
        validate_resize_dimensions(tw, th).is_err()
    });
    let width_invalid = Signal::derive_local(move || {
        parse_positive_dimension(&dims.width_text.get()).is_none() || budget_exceeded.get()
    });
    let height_invalid = Signal::derive_local(move || {
        parse_positive_dimension(&dims.height_text.get()).is_none() || budget_exceeded.get()
    });
    let scale_invalid = Signal::derive_local(move || {
        let raw = dims.scale_text.get();
        !raw.trim().is_empty() && parse_scale_percent(&raw, dims.source_dims.get()).is_none()
    });

    let submit_on_enter = move |ev: &mut EventCx<'_, zgui::view::events::KeyDown>| {
        if ev.key == Key::Named(NamedKey::Enter) {
            on_submit.run(());
            ev.prevent_default();
            ev.stop_propagation();
        }
    };

    let px_unit = || {
        AnyView::new(view! {
            text(class = "images-input-unit") { "px" }
        })
    };
    let pct_unit = AnyView::new(view! {
        text(class = "images-input-unit") { "%" }
    });

    view! {
        column(class = "images-export-section") {
            row(class = "images-form-row") {
                text(class = "images-form-label") { {move || text("resize-scale")} }
                InputField(
                    class = "images-form-control",
                    value = scale_binding,
                    compact = true,
                    placeholder = Signal::stored_local("—".to_owned()),
                    trailing = pct_unit,
                    invalid = scale_invalid,
                    label = Signal::derive_local(|| text("resize-scale")),
                    on:key_down = submit_on_enter,
                )
            }
            row(class = "images-dims-stack") {
                column(class = "images-dims-fields") {
                    row(class = "images-form-row") {
                        text(class = "images-form-label") { {move || text("resize-width")} }
                        InputField(
                            class = "images-form-control",
                            value = width_binding,
                            compact = true,
                            trailing = px_unit(),
                            invalid = width_invalid,
                            label = Signal::derive_local(|| text("resize-width")),
                            on:key_down = submit_on_enter,
                        )
                    }
                    row(class = "images-form-row") {
                        text(class = "images-form-label") { {move || text("resize-height")} }
                        InputField(
                            class = "images-form-control",
                            value = height_binding,
                            compact = true,
                            trailing = px_unit(),
                            invalid = height_invalid,
                            label = Signal::derive_local(|| text("resize-height")),
                            on:key_down = submit_on_enter,
                        )
                    }
                }
                column(class = "images-dims-lock-rail") {
                    box(
                        class = "images-lock-arm images-lock-arm-top",
                        class:images-lock-arm-active = move || dims.lock_aspect.get(),
                    ) {}
                    IconButton(
                        icon = Signal::derive_local(move || {
                            if dims.lock_aspect.get() {
                                IconName::Lock
                            } else {
                                IconName::Unlink
                            }
                        }),
                        size = ButtonSize::IconSm,
                        toggled = Signal::derive_local(move || dims.lock_aspect.get()),
                        label = Signal::derive_local(|| text("resize-lock-aspect")),
                        on:click = move |_| {
                            let now_locked = !dims.lock_aspect.get_untracked();
                            dims.lock_aspect.set(now_locked);
                            if now_locked
                                && let Some(tw) =
                                    parse_positive_dimension(&dims.width_text.get_untracked())
                            {
                                let (ow, oh) = dims.source_dims.get_untracked();
                                let (clamped_w, clamped_h) =
                                    scale_dimension_preserving_aspect(tw, ow, oh);
                                if clamped_w != tw {
                                    dims.width_text.set(clamped_w.to_string());
                                }
                                dims.height_text.set(clamped_h.to_string());
                                sync_scale_from_dims(dims, clamped_w, clamped_h);
                            }
                        },
                    )
                    box(
                        class = "images-lock-arm images-lock-arm-bottom",
                        class:images-lock-arm-active = move || dims.lock_aspect.get(),
                    ) {}
                }
            }
        }
    }
}

#[component]
pub(super) fn ResizeDialog(page: Page) -> impl IntoView {
    let w = page.window();
    let open_signal = w.resize_dialog.open_signal();
    let generation = w.resize_dialog.generation_signal();

    let dims = DimensionSignals::new();

    let sync_on_open = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (open_signal.get(), generation.get());
        if state.0
            && prev != Some(state)
            && let Some((ow, oh)) = page.read(|s| s.doc.as_ref().map(|d| d.output_dimensions()))
        {
            dims.reset((ow, oh));
        }
        state
    });
    on_cleanup_local(move || drop(sync_on_open));

    let parsed_dims = dims.parsed_dims();
    let confirm_disabled = Signal::derive_local(move || {
        let Some(target) = parsed_dims.get() else {
            return true;
        };
        target == dims.source_dims.get()
    });

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm
            && let Some((tw, th)) = parsed_dims.get_untracked()
        {
            page.apply_resize_dimensions(tw, th);
        }
        page.focus();
    });
    let on_submit = UnsyncCallback::new(move |()| {
        if confirm_disabled.get_untracked() {
            return;
        }
        open_signal.set(false);
        on_decision.run(DialogDecision::Confirm);
    });

    view! {
        ModalDialog(
            open = open_signal,
            size = DialogSize::Md,
            generation = generation,
            disabled = confirm_disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("dialog-resize-title")} }
                DialogDescription {
                    text(
                        a11y:role = Role::Label,
                        a11y:label = move || {
                            let (ow, oh) = dims.source_dims.get();
                            match parsed_dims.get() {
                                Some((tw, th)) if (tw, th) != (ow, oh) => {
                                    format!("{ow} × {oh} → {tw} × {th} px")
                                }
                                _ => format!("{ow} × {oh} px"),
                            }
                        },
                    ) {
                        {move || {
                            let (ow, oh) = dims.source_dims.get();
                            match parsed_dims.get() {
                                Some((tw, th)) if (tw, th) != (ow, oh) => {
                                    format!("{ow} × {oh} → {tw} × {th} px")
                                }
                                _ => format!("{ow} × {oh} px"),
                            }
                        }}
                    }
                }
            }
            column(class = "images-dialog-body") {
                DimensionsScaleFields(dims = dims, on_submit = on_submit)
            }
            DialogFooter {
                DialogActions(
                    confirm_label = Signal::derive_local(|| text("dialog-resize-confirm")),
                    disabled = confirm_disabled,
                )
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EstimateState {
    Idle,
    Computing,
    Ready(u64),
    Error,
}

struct ExportSnapshot {
    open_gen: u64,
    epoch: u64,
    edit_revision: u64,
    strip_privacy_on_save: bool,
    rgba: Arc<RgbaImage>,
    existing_exif: Option<Vec<u8>>,
    edits: EditableFields,
}

enum PrepState {
    Pending,
    Ready(ExportSnapshot),
    Failed,
}

#[component]
pub(super) fn ExportDialog(page: Page) -> impl IntoView {
    let w = page.window();
    let open_signal = w.export_dialog.open_signal();
    let generation = w.export_dialog.generation_signal();

    let dims = DimensionSignals::new();
    let format = RwSignal::new_local(Format::Png);
    let jpeg_quality = RwSignal::new_local(92u8);
    let strip_exif = RwSignal::new_local(false);
    let snapshot_rev = RwSignal::new_local(0u64);
    let estimate = RwSignal::new_local(EstimateState::Idle);

    let snapshot = StoredValue::new_local(Rc::new(RefCell::new(PrepState::Pending)));
    let cached_encoded = StoredValue::new_local(Rc::new(RefCell::new(None::<CachedExport>)));
    let prep_cancel = StoredValue::new_local(Rc::new(RefCell::new(CancellationToken::new())));
    let est_cancel = StoredValue::new_local(Rc::new(RefCell::new(CancellationToken::new())));
    let est_gen = StoredValue::new_local(Rc::new(Cell::new(0u64)));
    let est_busy = StoredValue::new_local(Rc::new(Cell::new(false)));
    let est_retrigger = RwSignal::new_local(0u64);

    let sync_on_open = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (open_signal.get(), generation.get());
        if state.0 && prev != Some(state) {
            let open_gen = state.1;
            let cancel_token = page.window().scope.token().child_token();
            prep_cancel
                .get_value()
                .replace(cancel_token.clone())
                .cancel();
            est_cancel.get_value().borrow().cancel();
            *snapshot.get_value().borrow_mut() = PrepState::Pending;
            *cached_encoded.get_value().borrow_mut() = None;

            let epoch = page.window().epoch.get();
            let init = page.read(|s| {
                let doc = s.doc.as_ref()?;
                let (ow, oh) = doc.output_dimensions();
                let fmt = if doc.format().capabilities().can_encode {
                    doc.format()
                } else {
                    Format::Png
                };
                let strip_privacy_on_save =
                    s.metadata.as_ref().is_some_and(|m| m.strip_privacy_on_save);
                let edits = s
                    .metadata
                    .as_ref()
                    .map(|m| m.draft.normalized())
                    .unwrap_or_default();
                Some((
                    ow,
                    oh,
                    fmt,
                    strip_privacy_on_save,
                    doc.edit_revision,
                    PixelSource::from_document(doc),
                    doc.decoded.metadata.raw_exif.clone(),
                    edits,
                ))
            });
            if let Some((
                ow,
                oh,
                fmt,
                strip_privacy_on_save,
                edit_revision,
                pixels,
                existing_exif,
                edits,
            )) = init
            {
                let default_q = page
                    .window()
                    .prefs
                    .state()
                    .with_untracked(|p| p.default_jpeg_quality);
                dims.reset((ow, oh));
                format.set(fmt);
                jpeg_quality.set(default_q);
                strip_exif.set(false);
                estimate.set(EstimateState::Computing);

                let snap_rc = snapshot.get_value();
                page.background(
                    "Prepare export image",
                    move || Ok(pixels.materialize_blocking()?),
                    move |result| {
                        if cancel_token.is_cancelled()
                            || !open_signal.get_untracked()
                            || generation.get_untracked() != open_gen
                        {
                            return;
                        }
                        match result {
                            Ok(rgba) => {
                                *snap_rc.borrow_mut() = PrepState::Ready(ExportSnapshot {
                                    open_gen,
                                    epoch,
                                    edit_revision,
                                    strip_privacy_on_save,
                                    rgba,
                                    existing_exif,
                                    edits,
                                });
                                snapshot_rev.update(|v| *v += 1);
                            }
                            Err(_) => {
                                *snap_rc.borrow_mut() = PrepState::Failed;
                                estimate.set(EstimateState::Error);
                            }
                        }
                    },
                );
            }
        }
        state
    });

    let parsed_dims = dims.parsed_dims();
    let current_options = Memo::new(move |_| {
        let target = parsed_dims.get()?;
        let resize = (target != dims.source_dims.get()).then_some(target);
        Some(ExportOptions {
            format: format.get(),
            jpeg_quality: jpeg_quality.get(),
            resize,
            strip_exif: strip_exif.get(),
        })
    });

    let estimate_fx = RenderEffect::new(move |_: Option<()>| {
        let is_open = open_signal.get();
        let open_gen = generation.get();
        let _rev = snapshot_rev.get();
        let _retry = est_retrigger.get();
        let opts = current_options.get();

        est_cancel.get_value().borrow().cancel();
        if !is_open {
            return;
        }
        let Some(opts) = opts else {
            estimate.set(EstimateState::Idle);
            return;
        };
        let cached_len = {
            let guard = cached_encoded.get_value();
            let borrow = guard.borrow();
            borrow
                .as_ref()
                .filter(|entry| entry.options == opts)
                .map(|entry| entry.bytes.len() as u64)
        };
        if let Some(len) = cached_len {
            estimate.set(EstimateState::Ready(len));
            return;
        }
        enum SnapRead {
            Pending,
            Failed,
            Ready {
                epoch: u64,
                edit_revision: u64,
                strip_privacy_on_save: bool,
                rgba: Arc<RgbaImage>,
                existing_exif: Option<Vec<u8>>,
                edits: EditableFields,
            },
        }
        let snap_read = {
            let guard = snapshot.get_value();
            match &*guard.borrow() {
                PrepState::Pending => SnapRead::Pending,
                PrepState::Failed => SnapRead::Failed,
                PrepState::Ready(snap) if snap.open_gen == open_gen => SnapRead::Ready {
                    epoch: snap.epoch,
                    edit_revision: snap.edit_revision,
                    strip_privacy_on_save: snap.strip_privacy_on_save,
                    rgba: Arc::clone(&snap.rgba),
                    existing_exif: snap.existing_exif.clone(),
                    edits: snap.edits.clone(),
                },
                PrepState::Ready(_) => SnapRead::Pending,
            }
        };
        let SnapRead::Ready {
            epoch,
            edit_revision,
            strip_privacy_on_save,
            rgba,
            existing_exif,
            edits,
        } = snap_read
        else {
            estimate.set(match snap_read {
                SnapRead::Failed => EstimateState::Error,
                _ => EstimateState::Computing,
            });
            return;
        };

        let next_gen = est_gen.get_value().get().wrapping_add(1);
        est_gen.get_value().set(next_gen);
        let token = page.window().scope.token().child_token();
        est_cancel.get_value().replace(token.clone()).cancel();
        estimate.set(EstimateState::Computing);

        if est_busy.get_value().get() {
            return;
        }

        let est_gen_rc = est_gen.get_value();
        let est_busy_rc = est_busy.get_value();
        let cached_rc = cached_encoded.get_value();
        page.local(async move {
            tokio::select! {
                biased;
                () = token.cancelled() => return,
                () = tokio::time::sleep(Duration::from_millis(ESTIMATE_DEBOUNCE_MS)) => {}
            }
            if token.is_cancelled() || est_gen_rc.get() != next_gen || !open_signal.get_untracked()
            {
                return;
            }
            if est_busy_rc.replace(true) {
                return;
            }
            let encode_rgba = Arc::clone(&rgba);
            let encode_edits = edits.clone();
            let result = page
                .spawn_blocking("Estimate export file size", move || {
                    Ok(export::encode_export_bytes_blocking(
                        &encode_rgba,
                        &opts,
                        existing_exif.as_deref(),
                        Some(&encode_edits),
                        strip_privacy_on_save,
                    )?)
                })
                .await;
            est_busy_rc.set(false);
            if !open_signal.get_untracked() {
                return;
            }
            if token.is_cancelled() || est_gen_rc.get() != next_gen {
                est_retrigger.update(|v| *v += 1);
                return;
            }
            match result {
                Ok(bytes) => {
                    let len = bytes.len() as u64;
                    *cached_rc.borrow_mut() = Some(CachedExport {
                        epoch,
                        edit_revision,
                        strip_privacy_on_save,
                        edits,
                        options: opts,
                        bytes: Arc::from(bytes),
                        rgba,
                    });
                    estimate.set(EstimateState::Ready(len));
                }
                Err(_) => estimate.set(EstimateState::Error),
            }
        });
    });

    on_cleanup_local(move || {
        drop(sync_on_open);
        drop(estimate_fx);
        prep_cancel.get_value().borrow().cancel();
        est_cancel.get_value().borrow().cancel();
        *snapshot.get_value().borrow_mut() = PrepState::Pending;
        *cached_encoded.get_value().borrow_mut() = None;
    });

    let confirm_disabled = Signal::derive_local(move || current_options.get().is_none());

    let format_binding = Binding::controlled(
        Signal::derive_local(move || format_key(format.get()).to_owned()),
        move |next: String| {
            if let Some(parsed) = parse_format_key(&next) {
                format.set(parsed);
            }
        },
    );
    let quality_binding = Binding::controlled(
        Signal::derive_local(move || f64::from(jpeg_quality.get())),
        move |val: f64| {
            let clamped = val
                .round()
                .clamp(f64::from(MIN_JPEG_QUALITY), f64::from(MAX_JPEG_QUALITY))
                as u8;
            jpeg_quality.set(clamped);
        },
    );
    let strip_binding = Binding::controlled(
        Signal::derive_local(move || strip_exif.get()),
        move |next: bool| strip_exif.set(next),
    );
    let format_label_ref = NodeRef::new();
    let strip_label_ref = NodeRef::new();

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        prep_cancel.get_value().borrow().cancel();
        est_cancel.get_value().borrow().cancel();
        let cached = cached_encoded.get_value().borrow_mut().take();
        *snapshot.get_value().borrow_mut() = PrepState::Pending;
        if decision == DialogDecision::Confirm
            && let Some(opts) = current_options.get_untracked()
        {
            page.export_with_options(opts, cached);
        } else {
            page.window().export_attach_on_save.set(false);
        }
        page.focus();
    });
    let on_submit = UnsyncCallback::new(move |()| {
        if confirm_disabled.get_untracked() {
            return;
        }
        open_signal.set(false);
        on_decision.run(DialogDecision::Confirm);
    });

    view! {
        ModalDialog(
            open = open_signal,
            size = DialogSize::Md,
            generation = generation,
            disabled = confirm_disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("dialog-export-title")} }
                DialogDescription {
                    text(
                        a11y:role = Role::Label,
                        a11y:label = move || {
                            let (ow, oh) = dims.source_dims.get();
                            match parsed_dims.get() {
                                Some((tw, th)) if (tw, th) != (ow, oh) => {
                                    format!("{} · {ow} × {oh} → {tw} × {th} px", format.get().label())
                                }
                                Some((tw, th)) => format!("{} · {tw} × {th} px", format.get().label()),
                                None => format!("{} · {ow} × {oh} px", format.get().label()),
                            }
                        },
                    ) {
                        {move || {
                            let (ow, oh) = dims.source_dims.get();
                            match parsed_dims.get() {
                                Some((tw, th)) if (tw, th) != (ow, oh) => {
                                    format!("{} · {ow} × {oh} → {tw} × {th} px", format.get().label())
                                }
                                Some((tw, th)) => format!("{} · {tw} × {th} px", format.get().label()),
                                None => format!("{} · {ow} × {oh} px", format.get().label()),
                            }
                        }}
                    }
                }
            }
            column(class = "images-dialog-body") {
                column(class = "images-export-section") {
                    row(class = "images-form-row") {
                        text(node_ref = format_label_ref, class = "images-form-label") {
                            {move || text("export-format")}
                        }
                        box(class = "images-dialog-select") {
                            Select(value = format_binding) {
                                SelectTrigger(
                                    class = "images-dialog-select-trigger",
                                    label = text_untracked("export-format"),
                                    labelled_by = Some(format_label_ref),
                                ) {
                                    text(class = "images-dialog-select-value") {
                                        {move || format_option_label(format.get(), true)}
                                    }
                                }
                                SelectContent {
                                    {EXPORT_FORMATS.into_iter().map(|fmt| {
                                        let key = format_key(fmt).to_owned();
                                        let label = format_option_label(fmt, false);
                                        view! {
                                            SelectItem(value = key, text = label) {
                                                {move || format_option_label(fmt, true)}
                                            }
                                        }
                                        .into_view()
                                    }).collect::<Vec<_>>()}
                                }
                            }
                        }
                    }
                    {move || {
                        (format.get() == Format::Jpeg).then(|| {
                            view! {
                                row(class = "images-form-row") {
                                    text(class = "images-form-label") { {move || text("export-quality")} }
                                    row(class = "images-quality-row") {
                                        box(class = "images-quality-slider") {
                                            Slider(
                                                value = quality_binding,
                                                min = f64::from(MIN_JPEG_QUALITY),
                                                max = f64::from(MAX_JPEG_QUALITY),
                                                step = 1.0,
                                                label = text_untracked("export-quality"),
                                            )
                                        }
                                        text(class = "images-quality-value") {
                                            {move || format!("{}%", jpeg_quality.get())}
                                        }
                                    }
                                }
                            }
                        })
                    }}
                }
                box(class = "images-dialog-divider") {}
                DimensionsScaleFields(dims = dims, on_submit = on_submit)
                box(class = "images-dialog-divider") {}
                row(class = "images-export-row") {
                    text(node_ref = strip_label_ref, class = "images-export-toggle-label") {
                        {move || text("export-strip-exif")}
                    }
                    ToggleSwitch(
                        checked = strip_binding,
                        size = ToggleSwitchSize::Sm,
                        label = text_untracked("export-strip-exif"),
                        labelled_by = Some(strip_label_ref),
                    )
                }
                row(class = "images-export-row images-export-summary") {
                    text(class = "images-field-label") { {move || text("export-estimated-size")} }
                    row(class = "images-export-estimate-val") {
                        {move || match estimate.get() {
                            EstimateState::Computing => Either::Left(view! {
                                row(class = "images-export-estimate-val") {
                                    Spinner(size = 12.0)
                                    text(class = "images-muted") { {move || text("export-calculating")} }
                                }
                            }),
                            EstimateState::Ready(bytes) => Either::Right(view! {
                                text(class = "images-export-size-value") { {format_byte_size(bytes)} }
                            }),
                            EstimateState::Idle | EstimateState::Error => Either::Right(view! {
                                text(class = "images-muted") { "—" }
                            }),
                        }}
                    }
                }
            }
            DialogFooter {
                DialogActions(
                    confirm_label = Signal::derive_local(|| text("dialog-export-confirm")),
                    disabled = confirm_disabled,
                )
            }
        }
    }
}
