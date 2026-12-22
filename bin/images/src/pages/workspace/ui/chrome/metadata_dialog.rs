//! Modal editor for the 7 editable EXIF/PNG metadata fields and `user.xdg.tags`.

use gds::{
    i18n::{text, text_untracked},
    service::image::metadata::EditableFields,
    ui::{
        BannerTone, FormFieldOrientation, FormFieldProps, IconButtonProps, IconName,
        InlineBannerProps, SegmentedControlProps, SegmentedOption, SegmentedSize, SeparatorProps,
        button::ButtonSize,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::{InputFieldProps, TagsInputFieldProps, TextareaFieldProps},
    },
};
use zgui::{
    component,
    prelude::*,
    reactive::{RenderEffect, UnsyncCallback},
    view,
    vocab::{Key, NamedKey, Role},
};
use zgui_ui_primitives::Binding;

use super::super::Page;
use crate::features::metadata_edit::{
    CapturedAtError, GpsParseError, format_gps_coord, merge_and_validate_tags, parse_captured_at,
    parse_gps_pair,
};

#[derive(Clone, Copy)]
struct MetadataFormSignals {
    doc_subtitle: RwSignal<String, LocalStorage>,
    title: RwSignal<String, LocalStorage>,
    description: RwSignal<String, LocalStorage>,
    artist: RwSignal<String, LocalStorage>,
    copyright: RwSignal<String, LocalStorage>,
    rating: RwSignal<Option<u8>, LocalStorage>,
    captured_at: RwSignal<String, LocalStorage>,
    latitude: RwSignal<String, LocalStorage>,
    longitude: RwSignal<String, LocalStorage>,
    tags: RwSignal<Vec<String>, LocalStorage>,
    tags_draft: RwSignal<String, LocalStorage>,
    is_local_file: RwSignal<bool, LocalStorage>,
    can_write_exif_in_place: RwSignal<bool, LocalStorage>,
    privacy_staged: RwSignal<bool, LocalStorage>,
}

impl MetadataFormSignals {
    fn new() -> Self {
        Self {
            doc_subtitle: RwSignal::new_local(String::new()),
            title: RwSignal::new_local(String::new()),
            description: RwSignal::new_local(String::new()),
            artist: RwSignal::new_local(String::new()),
            copyright: RwSignal::new_local(String::new()),
            rating: RwSignal::new_local(None),
            captured_at: RwSignal::new_local(String::new()),
            latitude: RwSignal::new_local(String::new()),
            longitude: RwSignal::new_local(String::new()),
            tags: RwSignal::new_local(Vec::new()),
            tags_draft: RwSignal::new_local(String::new()),
            is_local_file: RwSignal::new_local(false),
            can_write_exif_in_place: RwSignal::new_local(true),
            privacy_staged: RwSignal::new_local(false),
        }
    }

    fn load_from_page(self, page: Page) {
        let snapshot = page.read(|s| {
            let doc = s.doc.as_ref()?;
            let meta = s.metadata.as_ref()?;
            let subtitle = format!(
                "{} · {}",
                doc.decoded.origin.display_name(),
                doc.format().label()
            );
            let is_local = doc.decoded.origin.path().is_some();
            let can_write_in_place = doc.format().capabilities().can_losslessly_rewrite_metadata
                && !doc.decoded.is_preview_downscaled;
            Some((
                subtitle,
                meta.draft.clone(),
                meta.tags.clone(),
                is_local,
                can_write_in_place,
                meta.strip_privacy_on_save,
            ))
        });
        let Some((subtitle, draft, tags, is_local, can_write_in_place, privacy_staged)) = snapshot
        else {
            return;
        };
        self.doc_subtitle.set(subtitle);
        self.title.set(draft.title.unwrap_or_default());
        self.description.set(draft.description.unwrap_or_default());
        self.artist.set(draft.artist.unwrap_or_default());
        self.copyright.set(draft.copyright.unwrap_or_default());
        self.rating.set(draft.rating.map(|r| r.min(5)));
        self.captured_at.set(draft.captured_at.unwrap_or_default());
        if let Some(gps) = draft.gps {
            self.latitude.set(format_gps_coord(gps.latitude));
            self.longitude.set(format_gps_coord(gps.longitude));
        } else {
            self.latitude.set(String::new());
            self.longitude.set(String::new());
        }
        self.tags.set(tags);
        self.tags_draft.set(String::new());
        self.is_local_file.set(is_local);
        self.can_write_exif_in_place.set(can_write_in_place);
        self.privacy_staged.set(privacy_staged);
    }

    fn build_validated(self) -> Option<(EditableFields, Vec<String>)> {
        let captured_at = parse_captured_at(&self.captured_at.get_untracked()).ok()?;
        let gps = parse_gps_pair(
            &self.latitude.get_untracked(),
            &self.longitude.get_untracked(),
        )
        .ok()?;
        let tags = if self.is_local_file.get_untracked() {
            let committed = self.tags.get_untracked();
            let raw_draft = self.tags_draft.get_untracked();
            let validated = merge_and_validate_tags(&committed, &raw_draft).ok()?;
            if !raw_draft.trim().is_empty() {
                self.tags.set(validated.clone());
                self.tags_draft.set(String::new());
            }
            validated
        } else {
            Vec::new()
        };
        let fields = EditableFields {
            title: Some(self.title.get_untracked()),
            description: Some(self.description.get_untracked()),
            artist: Some(self.artist.get_untracked()),
            copyright: Some(self.copyright.get_untracked()),
            rating: self.rating.get_untracked(),
            captured_at,
            gps,
        }
        .normalized();
        Some((fields, tags))
    }
}

fn controlled_text(signal: RwSignal<String, LocalStorage>) -> Binding<String> {
    Binding::controlled(
        Signal::derive_local(move || signal.get()),
        move |next: String| signal.set(next),
    )
}

#[component]
pub(super) fn MetadataDialog(page: Page) -> impl IntoView {
    let w = page.window();
    let open_signal = w.metadata_dialog.open_signal();
    let generation = w.metadata_dialog.generation_signal();

    let form = MetadataFormSignals::new();

    let sync_on_open = RenderEffect::new(move |prev: Option<(bool, u64)>| {
        let state = (open_signal.get(), generation.get());
        if state.0 && prev != Some(state) {
            form.load_from_page(page);
        }
        state
    });
    on_cleanup_local(move || drop(sync_on_open));

    let captured_at_error = Memo::new(move |_| {
        parse_captured_at(&form.captured_at.get())
            .err()
            .map(|err| match err {
                CapturedAtError::InvalidFormat => "metadata-error-captured-format",
                CapturedAtError::OutOfRange => "metadata-error-captured-range",
            })
    });
    let gps_error = Memo::new(move |_| {
        parse_gps_pair(&form.latitude.get(), &form.longitude.get())
            .err()
            .map(|err| match err {
                GpsParseError::IncompletePair => "metadata-error-gps-pair",
                GpsParseError::InvalidLatitude => "metadata-error-gps-lat",
                GpsParseError::InvalidLongitude => "metadata-error-gps-lon",
            })
    });
    let tags_error = Memo::new(move |_| {
        if !form.is_local_file.get() {
            return None;
        }
        merge_and_validate_tags(&form.tags.get(), &form.tags_draft.get()).err()
    });

    let captured_at_invalid = Signal::derive_local(move || captured_at_error.get().is_some());
    let lat_invalid = Signal::derive_local(move || {
        matches!(
            parse_gps_pair(&form.latitude.get(), &form.longitude.get()),
            Err(GpsParseError::IncompletePair | GpsParseError::InvalidLatitude)
        )
    });
    let lon_invalid = Signal::derive_local(move || {
        matches!(
            parse_gps_pair(&form.latitude.get(), &form.longitude.get()),
            Err(GpsParseError::IncompletePair | GpsParseError::InvalidLongitude)
        )
    });
    let tags_invalid = Signal::derive_local(move || tags_error.get().is_some());

    let captured_error_text = Signal::derive_local(move || captured_at_error.get().map(text));
    let gps_error_text = Signal::derive_local(move || gps_error.get().map(text));
    let tags_error_text = Signal::derive_local(move || {
        tags_error
            .get()
            .map(|_| text("metadata-error-tags-invalid"))
    });

    let confirm_disabled = Signal::derive_local(move || {
        captured_at_error.get().is_some() || gps_error.get().is_some() || tags_error.get().is_some()
    });

    let on_decision = UnsyncCallback::new(move |decision: DialogDecision| {
        if decision == DialogDecision::Confirm
            && let Some((fields, tags)) = form.build_validated()
        {
            page.apply_metadata_edit(fields, tags);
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
    let submit_on_enter = move |ev: &mut EventCx<'_, zgui::view::events::KeyDown>| {
        if ev.key == Key::Named(NamedKey::Enter) {
            on_submit.run(());
            ev.prevent_default();
            ev.stop_propagation();
        }
    };

    let rating_options = Signal::derive_local(|| {
        [None, Some(1u8), Some(2), Some(3), Some(4), Some(5)]
            .into_iter()
            .map(|choice| match choice {
                None => SegmentedOption::new("0", "—").a11y_label(text("metadata-rating-none")),
                Some(n) => SegmentedOption::new(n.to_string(), format!("{n}★"))
                    .a11y_label(gds::t!("metadata-rating-stars", count = i64::from(n))),
            })
            .collect::<Vec<_>>()
    });
    let rating_value = Signal::derive_local(move || {
        form.rating
            .get()
            .map_or_else(|| "0".to_owned(), |n| n.to_string())
    });

    let has_gps_input = Memo::new(move |_| {
        !form.latitude.get().trim().is_empty() || !form.longitude.get().trim().is_empty()
    });

    let notice_banner = move || {
        let privacy_staged = form.privacy_staged.get();
        let export_only = !form.can_write_exif_in_place.get();
        if privacy_staged || export_only {
            let tone = if privacy_staged {
                BannerTone::Warning
            } else {
                BannerTone::Muted
            };
            let key = if privacy_staged {
                "metadata-notice-privacy-staged"
            } else {
                "metadata-notice-export-only"
            };
            Either::Left(
                view! {
                    InlineBanner(
                        compact = true,
                        tone = tone,
                        summary = Signal::derive_local(move || text(key)),
                    )
                }
                .into_view(),
            )
        } else {
            Either::Right(())
        }
    };

    let title_label = NodeRef::new();
    let desc_label = NodeRef::new();
    let artist_label = NodeRef::new();
    let copyright_label = NodeRef::new();
    let captured_label = NodeRef::new();
    let tags_label = NodeRef::new();

    let tags_section = move || {
        form.is_local_file.get().then(|| {
            let tags_binding = Binding::controlled(
                Signal::derive_local(move || form.tags.get()),
                move |next: Vec<String>| form.tags.set(next),
            );
            view! {
                Separator()
                column(class = "images-export-section") {
                    FormField(
                        orientation = FormFieldOrientation::Horizontal,
                        label = Signal::derive_local(|| text("metadata-field-tags")),
                        label_ref = tags_label,
                        description = Signal::derive_local(|| text("metadata-tags-hint")),
                        error = tags_error_text,
                    ) {
                        TagsInputField(
                            attr:data-testid = "metadata-tags-input",
                            values = tags_binding,
                            draft = controlled_text(form.tags_draft),
                            compact = true,
                            placeholder = Signal::derive_local(|| text("metadata-tags-placeholder")),
                            invalid = tags_invalid,
                            label = Signal::derive_local(|| text("metadata-field-tags")),
                            labelled_by = Some(tags_label),
                            on:key_down = submit_on_enter,
                        )
                    }
                }
            }
        })
    };

    view! {
        ModalDialog(
            open = open_signal,
            size = DialogSize::Md,
            generation = generation,
            disabled = confirm_disabled,
            on_decision = on_decision,
            attr:data-testid = "metadata-dialog",
        ) {
            DialogHeader {
                DialogTitle { {move || text("dialog-metadata-title")} }
                DialogDescription {
                    text(
                        a11y:role = Role::Label,
                        a11y:label = move || form.doc_subtitle.get(),
                    ) { {move || form.doc_subtitle.get()} }
                }
            }
            scroll(class = "images-metadata-scroll") {
                column(class = "images-dialog-body images-metadata-form") {
                    {notice_banner}
                    column(class = "images-export-section") {
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-title")),
                            label_ref = title_label,
                        ) {
                            InputField(
                                attr:data-testid = "metadata-title-input",
                                value = controlled_text(form.title),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-title")),
                                labelled_by = Some(title_label),
                                on:key_down = submit_on_enter,
                            )
                        }
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-description")),
                            label_ref = desc_label,
                        ) {
                            TextareaField(
                                class = "images-metadata-textarea",
                                attr:data-testid = "metadata-description-input",
                                value = controlled_text(form.description),
                                label = text_untracked("metadata-field-description"),
                                labelled_by = Some(desc_label),
                            )
                        }
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-artist")),
                            label_ref = artist_label,
                        ) {
                            InputField(
                                attr:data-testid = "metadata-artist-input",
                                value = controlled_text(form.artist),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-artist")),
                                labelled_by = Some(artist_label),
                                on:key_down = submit_on_enter,
                            )
                        }
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-copyright")),
                            label_ref = copyright_label,
                        ) {
                            InputField(
                                attr:data-testid = "metadata-copyright-input",
                                value = controlled_text(form.copyright),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-copyright")),
                                labelled_by = Some(copyright_label),
                                on:key_down = submit_on_enter,
                            )
                        }
                    }
                    Separator()
                    column(class = "images-export-section") {
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-rating")),
                        ) {
                            SegmentedControl(
                                class = "images-rating-control",
                                size = SegmentedSize::Sm,
                                options = rating_options,
                                value = rating_value,
                                label = Signal::derive_local(|| text("metadata-field-rating")),
                                on_change = UnsyncCallback::new(move |next: String| {
                                    form.rating
                                        .set(next.parse::<u8>().ok().filter(|&n| (1..=5).contains(&n)));
                                }),
                            )
                        }
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-captured")),
                            label_ref = captured_label,
                            error = captured_error_text,
                        ) {
                            InputField(
                                attr:data-testid = "metadata-captured-input",
                                value = controlled_text(form.captured_at),
                                compact = true,
                                placeholder = Signal::stored_local("YYYY:MM:DD HH:MM:SS".to_owned()),
                                invalid = captured_at_invalid,
                                label = Signal::derive_local(|| text("metadata-field-captured")),
                                labelled_by = Some(captured_label),
                                on:key_down = submit_on_enter,
                            )
                        }
                        FormField(
                            orientation = FormFieldOrientation::Horizontal,
                            label = Signal::derive_local(|| text("metadata-field-gps")),
                            error = gps_error_text,
                        ) {
                            row(class = "images-gps-row") {
                                InputField(
                                    class = "images-form-control",
                                    attr:data-testid = "metadata-lat-input",
                                    value = controlled_text(form.latitude),
                                    compact = true,
                                    placeholder = Signal::derive_local(|| text("metadata-gps-lat-placeholder")),
                                    invalid = lat_invalid,
                                    label = Signal::derive_local(|| text("metadata-gps-lat")),
                                    on:key_down = submit_on_enter,
                                )
                                InputField(
                                    class = "images-form-control",
                                    attr:data-testid = "metadata-lon-input",
                                    value = controlled_text(form.longitude),
                                    compact = true,
                                    placeholder = Signal::derive_local(|| text("metadata-gps-lon-placeholder")),
                                    invalid = lon_invalid,
                                    label = Signal::derive_local(|| text("metadata-gps-lon")),
                                    on:key_down = submit_on_enter,
                                ) {}
                                {move || has_gps_input.get().then(|| view! {
                                    IconButton(
                                        icon = IconName::X,
                                        size = ButtonSize::IconSm,
                                        label = Signal::derive_local(|| text("metadata-gps-clear")),
                                        on:click = move |_| {
                                            form.latitude.set(String::new());
                                            form.longitude.set(String::new());
                                        },
                                    )
                                }.into_view())}
                            }
                        }
                    }
                    {tags_section}
                }
            }
            DialogFooter {
                DialogActions(
                    primary_label = Signal::derive_local(|| text("dialog-metadata-apply")),
                    disabled = confirm_disabled,
                )
            }
        }
    }
}
