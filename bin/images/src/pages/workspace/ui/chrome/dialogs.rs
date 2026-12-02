//! Modal dialogs for image resizing and interactive export.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gds::{
    i18n::{text, text_untracked},
    service::image::{metadata::EditableFields, source::Format},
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
};
use zgui_ui::{SelectContentProps, SelectItemProps, SelectProps, SelectTriggerProps, SliderProps};
use zgui_ui_primitives::Binding;

use super::super::Page;
use crate::{
    entities::preferences::{MAX_JPEG_QUALITY, MIN_JPEG_QUALITY},
    features::export::{self, EXPORT_FORMATS, ExportOptions, PixelSource},
    shared::format::format_byte_size,
};

const MAX_RESIZE_EDGE: u32 = 32_768;
const MAX_SCALE_PERCENT: f64 = 1000.0;
const ESTIMATE_DEBOUNCE_MS: u64 = 180;

pub(super) fn parse_positive_dimension(text: &str) -> Option<u32> {
    text.trim()
        .parse::<u32>()
        .ok()
        .filter(|&value| (1..=MAX_RESIZE_EDGE).contains(&value))
}

pub(super) fn parse_scale_percent(text: &str) -> Option<f64> {
    text.trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|&value| value.is_finite() && value > 0.0 && value <= MAX_SCALE_PERCENT)
}

pub(super) fn scale_dimension_preserving_aspect(value: u32, from: u32, to: u32) -> u32 {
    let ratio = f64::from(to.max(1)) / f64::from(from.max(1));
    ((f64::from(value) * ratio).round() as u32).clamp(1, MAX_RESIZE_EDGE)
}

fn format_scale_percent(pct: f64) -> String {
    let rounded = pct.round();
    if (pct - rounded).abs() < 0.05 {
        format!("{}", rounded as i64)
    } else {
        format!("{pct:.1}")
    }
}

fn apply_percent_to_dims((ow, oh): (u32, u32), pct: f64) -> (u32, u32) {
    let factor = pct / 100.0;
    let tw = ((f64::from(ow) * factor).round() as u32).clamp(1, MAX_RESIZE_EDGE);
    let th = ((f64::from(oh) * factor).round() as u32).clamp(1, MAX_RESIZE_EDGE);
    (tw, th)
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
            let tw = parse_positive_dimension(&self.width_text.get())?;
            let th = parse_positive_dimension(&self.height_text.get())?;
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
fn DimensionsScaleFields(dims: DimensionSignals) -> impl IntoView {
    let width_binding = Binding::controlled(
        Signal::derive_local(move || dims.width_text.get()),
        move |next: String| {
            dims.width_text.set(next.clone());
            if let Some(tw) = parse_positive_dimension(&next) {
                let (ow, oh) = dims.source_dims.get_untracked();
                let th = if dims.lock_aspect.get_untracked() {
                    let scaled = scale_dimension_preserving_aspect(tw, ow, oh);
                    dims.height_text.set(scaled.to_string());
                    scaled
                } else {
                    parse_positive_dimension(&dims.height_text.get_untracked()).unwrap_or(oh)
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
                let tw = if dims.lock_aspect.get_untracked() {
                    let scaled = scale_dimension_preserving_aspect(th, oh, ow);
                    dims.width_text.set(scaled.to_string());
                    scaled
                } else {
                    parse_positive_dimension(&dims.width_text.get_untracked()).unwrap_or(ow)
                };
                sync_scale_from_dims(dims, tw, th);
            }
        },
    );
    let scale_binding = Binding::controlled(
        Signal::derive_local(move || dims.scale_text.get()),
        move |next: String| {
            dims.scale_text.set(next.clone());
            if let Some(pct) = parse_scale_percent(&next) {
                let (tw, th) = apply_percent_to_dims(dims.source_dims.get_untracked(), pct);
                dims.width_text.set(tw.to_string());
                dims.height_text.set(th.to_string());
            }
        },
    );

    let width_invalid =
        Signal::derive_local(move || parse_positive_dimension(&dims.width_text.get()).is_none());
    let height_invalid =
        Signal::derive_local(move || parse_positive_dimension(&dims.height_text.get()).is_none());
    let scale_invalid = Signal::derive_local(move || {
        let raw = dims.scale_text.get();
        !raw.trim().is_empty() && parse_scale_percent(&raw).is_none()
    });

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
                                let th = scale_dimension_preserving_aspect(tw, ow, oh);
                                dims.height_text.set(th.to_string());
                                sync_scale_from_dims(dims, tw, th);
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

    let open_binding = Binding::controlled(
        Signal::derive_local(move || open_signal.get()),
        move |next| open_signal.set(next),
    );
    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm
            && let Some((tw, th)) = parsed_dims.get_untracked()
        {
            page.apply_resize_dimensions(tw, th);
        }
        page.focus();
    });

    view! {
        ModalDialog(
            open = open_binding,
            size = DialogSize::Md,
            generation = generation,
            disabled = confirm_disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("dialog-resize-title")} }
                DialogDescription {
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
            column(class = "images-dialog-body") {
                DimensionsScaleFields(dims = dims)
            }
            DialogFooter {
                DialogActions(
                    confirm_label = Signal::derive_local(|| text("dialog-resize-confirm")),
                    cancel_label = Signal::derive_local(|| text("dialog-trash-cancel")),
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
    rgba: Arc<RgbaImage>,
    existing_exif: Option<Vec<u8>>,
    edits: EditableFields,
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

    let snapshot = StoredValue::new_local(Rc::new(RefCell::new(None::<ExportSnapshot>)));
    let cached_encoded =
        StoredValue::new_local(Rc::new(RefCell::new(None::<(ExportOptions, Arc<[u8]>)>)));
    let prep_cancel = StoredValue::new_local(Rc::new(RefCell::new(CancellationToken::new())));
    let est_cancel = StoredValue::new_local(Rc::new(RefCell::new(CancellationToken::new())));
    let est_gen = StoredValue::new_local(Rc::new(Cell::new(0u64)));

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
            *snapshot.get_value().borrow_mut() = None;
            *cached_encoded.get_value().borrow_mut() = None;

            let init = page.read(|s| {
                let doc = s.doc.as_ref()?;
                let (ow, oh) = doc.output_dimensions();
                let fmt = if doc.format().capabilities().can_encode {
                    doc.format()
                } else {
                    Format::Png
                };
                let strip = s.metadata.as_ref().is_some_and(|m| m.strip_privacy_on_save);
                let edits = s
                    .metadata
                    .as_ref()
                    .map(|m| m.draft.normalized())
                    .unwrap_or_default();
                Some((
                    ow,
                    oh,
                    fmt,
                    strip,
                    PixelSource::from_document(doc),
                    doc.decoded.metadata.raw_exif.clone(),
                    edits,
                ))
            });
            if let Some((ow, oh, fmt, strip, pixels, existing_exif, edits)) = init {
                let default_q = page
                    .window()
                    .prefs
                    .state()
                    .with_untracked(|p| p.default_jpeg_quality);
                dims.reset((ow, oh));
                format.set(fmt);
                jpeg_quality.set(default_q);
                strip_exif.set(strip);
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
                                *snap_rc.borrow_mut() = Some(ExportSnapshot {
                                    open_gen,
                                    rgba,
                                    existing_exif,
                                    edits,
                                });
                                snapshot_rev.update(|v| *v += 1);
                            }
                            Err(_) => estimate.set(EstimateState::Error),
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
        let opts = current_options.get();

        est_cancel.get_value().borrow().cancel();
        if !is_open {
            return;
        }
        let Some(opts) = opts else {
            estimate.set(EstimateState::Idle);
            return;
        };
        if let Some((cached_opts, cached_bytes)) = cached_encoded.get_value().borrow().as_ref()
            && *cached_opts == opts
        {
            estimate.set(EstimateState::Ready(cached_bytes.len() as u64));
            return;
        }
        let snap_parts = {
            let guard = snapshot.get_value();
            let borrow = guard.borrow();
            borrow
                .as_ref()
                .filter(|snap| snap.open_gen == open_gen)
                .map(|snap| {
                    (
                        Arc::clone(&snap.rgba),
                        snap.existing_exif.clone(),
                        snap.edits.clone(),
                    )
                })
        };
        let Some((rgba, existing_exif, edits)) = snap_parts else {
            estimate.set(EstimateState::Computing);
            return;
        };

        let next_gen = est_gen.get_value().get().wrapping_add(1);
        est_gen.get_value().set(next_gen);
        let token = page.window().scope.token().child_token();
        est_cancel.get_value().replace(token.clone()).cancel();
        estimate.set(EstimateState::Computing);

        let est_gen_rc = est_gen.get_value();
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
            let result = page
                .spawn_blocking("Estimate export file size", move || {
                    Ok(export::encode_export_bytes_blocking(
                        &rgba,
                        &opts,
                        existing_exif.as_deref(),
                        Some(&edits),
                    )?)
                })
                .await;
            if token.is_cancelled() || est_gen_rc.get() != next_gen || !open_signal.get_untracked()
            {
                return;
            }
            match result {
                Ok(bytes) => {
                    let len = bytes.len() as u64;
                    *cached_rc.borrow_mut() = Some((opts, Arc::from(bytes)));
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
        *snapshot.get_value().borrow_mut() = None;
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
    let open_binding = Binding::controlled(
        Signal::derive_local(move || open_signal.get()),
        move |next| open_signal.set(next),
    );
    let format_label_ref = NodeRef::new();

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        prep_cancel.get_value().borrow().cancel();
        est_cancel.get_value().borrow().cancel();
        let cached = cached_encoded.get_value().borrow_mut().take();
        *snapshot.get_value().borrow_mut() = None;
        if decision == DialogDecision::Confirm
            && let Some(opts) = current_options.get_untracked()
        {
            page.export_with_options(opts, cached);
        }
        page.focus();
    });

    view! {
        ModalDialog(
            open = open_binding,
            size = DialogSize::Md,
            generation = generation,
            disabled = confirm_disabled,
            on_decision = on_decision,
        ) {
            DialogHeader {
                DialogTitle { {move || text("dialog-export-title")} }
                DialogDescription {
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
                                                label = text("export-quality"),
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
                DimensionsScaleFields(dims = dims)
                box(class = "images-dialog-divider") {}
                row(class = "images-export-row") {
                    text(class = "images-export-toggle-label") { {move || text("export-strip-exif")} }
                    ToggleSwitch(
                        checked = strip_binding,
                        size = ToggleSwitchSize::Sm,
                        label = text("export-strip-exif"),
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
                    cancel_label = Signal::derive_local(|| text("dialog-trash-cancel")),
                    disabled = confirm_disabled,
                )
            }
        }
    }
}
