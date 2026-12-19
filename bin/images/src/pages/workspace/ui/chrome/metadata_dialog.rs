//! Modal editor for the 7 editable EXIF/PNG metadata fields and `user.xdg.tags`.

use gds::{
    i18n::{text, text_untracked},
    service::image::metadata::EditableFields,
    ui::{
        IconButtonProps, IconName,
        button::ButtonSize,
        dialog::{
            DialogActionsProps, DialogDecision, DialogDescriptionProps, DialogFooterProps,
            DialogHeaderProps, DialogSize, DialogTitleProps, ModalDialogProps,
        },
        field::{InputFieldProps, TextareaFieldProps},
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
    CapturedAtError, GpsParseError, format_gps_coord, format_tags_input, parse_captured_at,
    parse_gps_pair, parse_tags_input,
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
    tags: RwSignal<String, LocalStorage>,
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
            tags: RwSignal::new_local(String::new()),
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
        self.tags.set(format_tags_input(&tags));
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
            parse_tags_input(&self.tags.get_untracked()).ok()?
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
        parse_tags_input(&form.tags.get()).err()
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

    let build_rating_choices = move || -> Vec<AnyView> {
        [None, Some(1u8), Some(2), Some(3), Some(4), Some(5)]
            .into_iter()
            .map(|choice| {
                let selected = move || form.rating.get() == choice;
                let text_label = match choice {
                    None => "—".to_owned(),
                    Some(n) => format!("{n}★"),
                };
                let a11y_label = move || match choice {
                    None => text("metadata-rating-none"),
                    Some(n) => gds::t!("metadata-rating-stars", count = i64::from(n)),
                };
                AnyView::new(view! {
                    control(
                        class = "images-chip images-rating-chip",
                        class:images-chip-selected = selected,
                        tabindex = Focus::Sequential,
                        a11y:role = Role::Button,
                        a11y:toggled_on = selected,
                        a11y:label = a11y_label,
                        on:click = move |_| form.rating.set(choice),
                    ) {
                        text { {text_label} }
                    }
                })
            })
            .collect()
    };

    let has_gps_input = Memo::new(move |_| {
        !form.latitude.get().trim().is_empty() || !form.longitude.get().trim().is_empty()
    });

    let notice_banner = move || {
        if form.privacy_staged.get() {
            Either::Left(view! {
                box(class = "images-metadata-note images-metadata-note-warning") {
                    text { {move || text("metadata-notice-privacy-staged")} }
                }
            })
        } else if !form.can_write_exif_in_place.get() {
            Either::Left(view! {
                box(class = "images-metadata-note") {
                    text { {move || text("metadata-notice-export-only")} }
                }
            })
        } else {
            Either::Right(())
        }
    };

    let tags_section = move || {
        form.is_local_file.get().then(|| {
            view! {
                box(class = "images-dialog-divider") {}
                column(class = "images-export-section") {
                    row(class = "images-form-row") {
                        text(class = "images-metadata-label") {
                            {move || text("metadata-field-tags")}
                        }
                        InputField(
                            class = "images-form-control",
                            attr:data-testid = "metadata-tags-input",
                            value = controlled_text(form.tags),
                            compact = true,
                            placeholder = Signal::derive_local(|| text("metadata-tags-placeholder")),
                            invalid = tags_invalid,
                            label = Signal::derive_local(|| text("metadata-field-tags")),
                            on:key_down = submit_on_enter,
                        )
                    }
                    {move || match tags_error.get() {
                        Some(_) => Either::Left(view! {
                            text(class = "images-field-error") {
                                {move || text("metadata-error-tags-invalid")}
                            }
                        }),
                        None => Either::Right(view! {
                            text(class = "images-metadata-hint") {
                                {move || text("metadata-tags-hint")}
                            }
                        }),
                    }}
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
                column(class = "images-dialog-body") {
                    {notice_banner}
                    column(class = "images-export-section") {
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-title")}
                            }
                            InputField(
                                class = "images-form-control",
                                attr:data-testid = "metadata-title-input",
                                value = controlled_text(form.title),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-title")),
                                on:key_down = submit_on_enter,
                            )
                        }
                        row(class = "images-form-row images-form-row-top") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-description")}
                            }
                            TextareaField(
                                class = "images-form-control images-metadata-textarea",
                                attr:data-testid = "metadata-description-input",
                                value = controlled_text(form.description),
                                label = text_untracked("metadata-field-description"),
                            )
                        }
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-artist")}
                            }
                            InputField(
                                class = "images-form-control",
                                attr:data-testid = "metadata-artist-input",
                                value = controlled_text(form.artist),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-artist")),
                                on:key_down = submit_on_enter,
                            )
                        }
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-copyright")}
                            }
                            InputField(
                                class = "images-form-control",
                                attr:data-testid = "metadata-copyright-input",
                                value = controlled_text(form.copyright),
                                compact = true,
                                label = Signal::derive_local(|| text("metadata-field-copyright")),
                                on:key_down = submit_on_enter,
                            )
                        }
                    }
                    box(class = "images-dialog-divider") {}
                    column(class = "images-export-section") {
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-rating")}
                            }
                            row(
                                class = "images-rating-row",
                                a11y:role = Role::Group,
                                a11y:label = move || text("metadata-field-rating"),
                            ) {
                                {build_rating_choices()}
                            }
                        }
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-captured")}
                            }
                            InputField(
                                class = "images-form-control",
                                attr:data-testid = "metadata-captured-input",
                                value = controlled_text(form.captured_at),
                                compact = true,
                                placeholder = Signal::stored_local("YYYY:MM:DD HH:MM:SS".to_owned()),
                                invalid = captured_at_invalid,
                                label = Signal::derive_local(|| text("metadata-field-captured")),
                                on:key_down = submit_on_enter,
                            )
                        }
                        {move || captured_at_error.get().map(|key| view! {
                            text(class = "images-field-error") { {move || text(key)} }
                        })}
                        row(class = "images-form-row") {
                            text(class = "images-metadata-label") {
                                {move || text("metadata-field-gps")}
                            }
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
                        {move || gps_error.get().map(|key| view! {
                            text(class = "images-field-error") { {move || text(key)} }
                        })}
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
