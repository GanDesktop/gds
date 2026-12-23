use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RwSignal, Signal, UnsyncCallback};
use zgui::view::{Either, ListenerOptions, PropValue, events};
use zgui::vocab::{Key, Modifiers, NamedKey, Role};
use zgui::{component, view};
use zgui_ui::ButtonSize;
use zgui_ui::overlay::OverlayState;
use zgui_ui_primitives::Binding;
use zgui_ui_primitives::prelude::{DismissReason, DismissableLayerProps};

use super::install_about_stylesheets;
use super::metadata::{
    DetailsPage, Section, display_url, is_activate_key, is_back_key, is_http_url, localized,
    open_external_url,
};
use crate::ui::button::IconButtonProps;
use crate::ui::clipboard::CopyButtonProps;
use crate::ui::dialog::{DialogAnchor, DialogSize, ModalDialogProps};
use crate::ui::icon::{IconName, IconProps};
use crate::ui::metadata::{Application, Credit};
use crate::ui::shortcut::Shortcut;
use crate::ui::support::{i18n_signal_or, i18n_text_or};

#[component]
fn BrandHero(application: &'static Application) -> impl IntoView {
    let desktop_icon = application.desktop_icon_image();
    let artwork = application.artwork_svg();
    view! {
        column(class = "gds-about__hero") {
            {match desktop_icon {
                Some(bytes) => Either::Left(
                    view! {
                        image(
                            class = "gds-about__desktop-icon",
                            src = {Some(bytes.url())},
                            a11y:hidden = true,
                        )
                    }
                    .into_view(),
                ),
                None => Either::Right(
                    view! {
                        box(class = "gds-about__emblem") {
                            {match artwork {
                                Some(markup) => Either::Left(
                                    view! {
                                        vector(
                                            class = "gds-about__emblem-svg",
                                            prop:svg = PropValue::from(markup),
                                        )
                                    }
                                    .into_view(),
                                ),
                                None => Either::Right(
                                    view! {
                                        Icon(name = IconName::Info, size = 32.0)
                                    }
                                    .into_view(),
                                ),
                            }}
                        }
                    }
                    .into_view(),
                ),
            }}
            text(
                class = "gds-about__title",
                a11y:role = Role::Heading,
                a11y:level = 1usize,
            ) {{application.name}}
        }
    }
}

#[component]
fn IdentityRow(
    id: &'static str,
    text_id: &'static str,
    label_key: &'static str,
    label_fallback: &'static str,
    value: &'static str,
) -> impl IntoView {
    let field_label = i18n_signal_or(label_key, label_fallback);
    let accessible = Signal::derive_local(move || {
        let label = i18n_text_or(label_key, label_fallback);
        format!("{label}: {value}")
    });
    let copy_tip = i18n_signal_or("gds-about-copy", "Copy");
    let copied_tip = i18n_signal_or("gds-about-copied", "Copied");

    view! {
        row(class = "gds-about__info-row") {
            text(class = "gds-about__info-label") {{move || field_label.get()}}
            row(class = "gds-about__info-value-wrap") {
                text(class = "gds-about__mono-value", attr:data-testid = text_id) {{value}}
                CopyButton(
                    value = Signal::stored_local(value.to_owned()),
                    tooltip = copy_tip,
                    copied_label = copied_tip,
                    a11y_label = accessible,
                    size = ButtonSize::IconSm,
                    reset_ms = 1800,
                    class = "gds-about__copy-btn",
                    attr:data-testid = id,
                )
            }
        }
    }
}

enum AboutRowKind {
    ExternalLink {
        href: &'static str,
        icon: IconName,
        label: Signal<String, LocalStorage>,
    },
    SectionNav {
        icon: IconName,
        label: Signal<String, LocalStorage>,
        meta: Option<&'static str>,
        on_open: UnsyncCallback<()>,
    },
    CreditLink(&'static Credit),
}

#[component]
fn AboutActionRow(id: &'static str, kind: AboutRowKind) -> impl IntoView {
    let (class, role, a11y_label, on_activate, body, trailing_icon, trailing_size) = match kind {
        AboutRowKind::ExternalLink { href, icon, label } => (
            "gds-about__link-card",
            Role::Link,
            label,
            UnsyncCallback::new(move |()| open_external_url(href)),
            AnyView::new(view! {
                Icon(name = icon, size = 15.0, class = "gds-about__row-icon")
                text(class = "gds-about__row-label") {{move || label.get()}}
            }),
            IconName::ArrowUpRight,
            14.0,
        ),
        AboutRowKind::SectionNav {
            icon,
            label,
            meta,
            on_open,
        } => {
            let a11y_label = Signal::derive_local(move || match meta {
                Some(detail) if !detail.is_empty() => format!("{}: {detail}", label.get()),
                _ => label.get(),
            });
            (
                "gds-about__nav-row",
                Role::Button,
                a11y_label,
                on_open,
                AnyView::new(view! {
                    Icon(name = icon, size = 16.0, class = "gds-about__row-icon")
                    text(class = "gds-about__row-label") {{move || label.get()}}
                    {meta.filter(|detail| !detail.is_empty()).map(|detail| {
                        view! {
                            text(class = "gds-about__row-meta") {{detail}}
                        }
                        .into_view()
                    })}
                }),
                IconName::ChevronRight,
                15.0,
            )
        }
        AboutRowKind::CreditLink(credit) => {
            let href = credit.website;
            let subtitle = display_url(href);
            (
                "gds-about__credit-row",
                Role::Link,
                Signal::stored_local(credit.name.to_owned()),
                UnsyncCallback::new(move |()| open_external_url(href)),
                AnyView::new(view! {
                    column(class = "gds-about__credit-copy") {
                        text(class = "gds-about__credit-name") {{credit.name}}
                        text(class = "gds-about__credit-url") {{subtitle}}
                    }
                }),
                IconName::ArrowUpRight,
                14.0,
            )
        }
    };

    view! {
        control(
            class = class,
            tabindex = Focus::Sequential,
            a11y:role = role,
            a11y:label = move || a11y_label.get(),
            attr:data-testid = id,
            on:click = move |_| on_activate.run(()),
            on:key_down = move |ev: &mut EventCx<'_, events::KeyDown>| {
                if is_activate_key(ev, ev.modifiers) {
                    on_activate.run(());
                    ev.prevent_default();
                    ev.stop_propagation();
                }
            },
        ) {
            {body}
            Icon(name = trailing_icon, size = trailing_size, class = "gds-about__row-trailing")
        }
    }
}

#[component]
fn OverviewSection(
    application: &'static Application,
    section: RwSignal<Section, LocalStorage>,
    root_ref: NodeRef,
) -> impl IntoView {
    let has_website = is_http_url(application.website);
    let has_feedback = is_http_url(application.feedback);
    let has_links = has_website || has_feedback;
    let has_credits = !application.authors.is_empty() || !application.credits.is_empty();
    let has_license = !application.license.is_empty() || !application.license_text.is_empty();
    let has_details = has_credits || has_license;

    let open_credits = UnsyncCallback::new(move |()| {
        section.set(Section::Details(DetailsPage::Credits));
        root_ref.focus();
    });
    let open_license = UnsyncCallback::new(move |()| {
        section.set(Section::Details(DetailsPage::License));
        root_ref.focus();
    });

    view! {
        scroll(class = "gds-about__overview-scroll") {
            column(class = "gds-about__overview", attr:data-testid = "about-overview") {
                BrandHero(application = application)

                column(class = "gds-about__group") {
                    IdentityRow(
                        id = "about-version",
                        text_id = "about-version-text",
                        label_key = "gds-about-version",
                        label_fallback = "Version",
                        value = application.version,
                    )
                    IdentityRow(
                        id = "about-build-tag",
                        text_id = "about-build-tag-text",
                        label_key = "gds-about-build-tag",
                        label_fallback = "Build tag",
                        value = application.build_tag,
                    )
                }

                {has_links.then(|| {
                    view! {
                        row(class = "gds-about__links-grid") {
                            {has_website.then(|| {
                                view! {
                                    AboutActionRow(
                                        id = "about-website",
                                        kind = {
                                            AboutRowKind::ExternalLink {
                                                href: application.website,
                                                icon: IconName::Globe,
                                                label: Signal::derive_local(|| {
                                                    localized("gds-about-website", "Website")
                                                }),
                                            }
                                        },
                                    )
                                }
                                .into_view()
                            })}
                            {has_feedback.then(|| {
                                view! {
                                    AboutActionRow(
                                        id = "about-feedback",
                                        kind = {
                                            AboutRowKind::ExternalLink {
                                                href: application.feedback,
                                                icon: IconName::MessageSquare,
                                                label: Signal::derive_local(|| {
                                                    localized("gds-about-feedback", "Feedback")
                                                }),
                                            }
                                        },
                                    )
                                }
                                .into_view()
                            })}
                        }
                    }
                    .into_view()
                })}

                {has_details.then(|| {
                    view! {
                        column(class = "gds-about__group") {
                            {has_credits.then(|| {
                                view! {
                                    AboutActionRow(
                                        id = "about-credits",
                                        kind = {
                                            AboutRowKind::SectionNav {
                                                icon: IconName::Users,
                                                label: Signal::derive_local(|| {
                                                    localized("gds-about-credits", "Credits")
                                                }),
                                                meta: None,
                                                on_open: open_credits,
                                            }
                                        },
                                    )
                                }
                                .into_view()
                            })}
                            {has_license.then(|| {
                                view! {
                                    AboutActionRow(
                                        id = "about-license",
                                        kind = {
                                            AboutRowKind::SectionNav {
                                                icon: IconName::Scale,
                                                label: Signal::derive_local(|| {
                                                    localized("gds-about-license", "License")
                                                }),
                                                meta: Some(application.license),
                                                on_open: open_license,
                                            }
                                        },
                                    )
                                }
                                .into_view()
                            })}
                        }
                    }
                    .into_view()
                })}
            }
        }
    }
}

#[component]
fn CreditsBody(application: &'static Application) -> impl IntoView {
    let has_authors = !application.authors.is_empty();
    let has_credits = !application.credits.is_empty();
    view! {
        column(class = "gds-about__details-inner") {
            {has_authors.then(|| {
                view! {
                    column(class = "gds-about__section") {
                        text(class = "gds-about__section-label") {
                            {move || localized("gds-about-authors", "Developers")}
                        }
                        column(class = "gds-about__group") {
                            for author in move || application.authors.iter().copied(), key = |author| *author {
                                row(class = "gds-about__author-row") {
                                    Icon(name = IconName::User, size = 15.0, class = "gds-about__row-icon")
                                    text(class = "gds-about__author-name") {{author}}
                                }
                            }
                        }
                    }
                }
                .into_view()
            })}

            {has_credits.then(|| {
                view! {
                    column(class = "gds-about__section") {
                        text(class = "gds-about__section-label") {
                            {move || localized("gds-about-projects", "Open-source projects used")}
                        }
                        column(class = "gds-about__group") {
                            for credit in move || application.credits.iter(), key = |credit| credit.name {
                                {if is_http_url(credit.website) {
                                    Either::Left(
                                        view! {
                                            AboutActionRow(
                                                id = credit.name,
                                                kind = AboutRowKind::CreditLink(credit),
                                            )
                                        }
                                        .into_view(),
                                    )
                                } else {
                                    Either::Right(
                                        view! {
                                            column(class = "gds-about__credit-static") {
                                                text(class = "gds-about__credit-name") {{credit.name}}
                                            }
                                        }
                                        .into_view(),
                                    )
                                }}
                            }
                        }
                    }
                }
                .into_view()
            })}
        }
    }
}

#[component]
fn LicenseBody(application: &'static Application) -> impl IntoView {
    let license_body = if application.license_text.is_empty() {
        application.license
    } else {
        application.license_text
    };
    view! {
        column(class = "gds-about__details-inner gds-about__details-inner--license") {
            column(class = "gds-about__group") {
                row(class = "gds-about__license-header") {
                    Icon(name = IconName::Scale, size = 15.0, class = "gds-about__row-icon")
                    text(class = "gds-about__license-id") {{application.license}}
                }
                box(class = "gds-about__license-body") {
                    text(
                        class = "gds-about__license-text",
                        attr:data-testid = "about-license-text",
                    ) {
                        {license_body}
                    }
                }
            }
        }
    }
}

#[component]
fn DetailsSection(
    application: &'static Application,
    which: DetailsPage,
    section: RwSignal<Section, LocalStorage>,
    root_ref: NodeRef,
) -> impl IntoView {
    let (title_key, title_fallback) = match which {
        DetailsPage::Credits => ("gds-about-credits", "Credits"),
        DetailsPage::License => ("gds-about-license", "License"),
    };
    let back_shortcut = Shortcut::new(Key::Named(NamedKey::ArrowLeft), Modifiers::ALT);
    let go_back = move || {
        section.set(Section::Overview);
        root_ref.focus();
    };
    let host_overlay = OverlayState::current();
    let exclude_surface = host_overlay.map_or(root_ref, |overlay| overlay.content());
    let on_dismiss = UnsyncCallback::new(move |reason: DismissReason| match reason {
        DismissReason::EscapeKey => go_back(),
        DismissReason::OutsidePress => {
            if let Some(overlay) = host_overlay {
                overlay.close();
            }
        }
        _ => go_back(),
    });

    view! {
        DismissableLayer(
            layer = OverlayLayer::Modal,
            class = "gds-about__details-wrap",
            exclude = exclude_surface,
            dismiss_on_outside_press = host_overlay.is_some(),
            dismiss_on_escape = true,
            on_dismiss = on_dismiss,
        ) {
            row(class = "gds-about__subheader") {
                IconButton(
                    icon = IconName::ArrowLeft,
                    label = i18n_signal_or("gds-about-back", "Back"),
                    shortcut = back_shortcut,
                    attr:data-testid = "about-back",
                    on:click = move |_| go_back(),
                )
                text(
                    class = "gds-about__subtitle",
                    a11y:role = Role::Heading,
                    a11y:level = 2usize,
                ) {{move || i18n_text_or(title_key, title_fallback)}}
            }
            scroll(class = "gds-about__details", attr:data-testid = "about-details") {
                {match which {
                    DetailsPage::Credits => {
                        Either::Left(view! { CreditsBody(application = application) }.into_view())
                    }
                    DetailsPage::License => {
                        Either::Right(view! { LicenseBody(application = application) }.into_view())
                    }
                }}
            }
        }
    }
}

/// Shared application About view displaying brand identity, copyable version/build rows,
/// external Website/Feedback links, Credits, and embedded Apache-2.0 License subpages.
#[component]
pub fn About(
    application: &'static Application,
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
) -> impl IntoView {
    install_about_stylesheets();
    let section = RwSignal::new_local(Section::Overview);
    let root_ref = NodeRef::new();

    #[cfg(test)]
    super::tests::record_probe(section, root_ref);

    let capture_back = Attrs::new().listener(
        events::KEY_DOWN,
        ListenerOptions::CAPTURE,
        move |ev: &mut EventCx<'_, events::KeyDown>| {
            if !ev.repeat
                && section.get_untracked() != Section::Overview
                && is_back_key(&ev.key, ev.modifiers)
            {
                section.set(Section::Overview);
                root_ref.focus();
                ev.prevent_default();
                ev.stop_propagation();
            }
        },
    );

    view! {
        column(
            class = "gds-about",
            class = class,
            node_ref = root_ref,
            tabindex = Focus::Programmatic,
            attr:data-binary = application.binary,
            attr:data-testid = "about-content",
            {..capture_back},
            {..attrs}
        ) {
            {move || match section.get() {
                Section::Overview => Either::Left(
                    view! {
                        OverviewSection(
                            application = application,
                            section = section,
                            root_ref = root_ref,
                        )
                    }
                    .into_view(),
                ),
                Section::Details(which) => Either::Right(
                    view! {
                        DetailsSection(
                            application = application,
                            which = which,
                            section = section,
                            root_ref = root_ref,
                        )
                    }
                    .into_view(),
                ),
            }}
        }
    }
}

/// Modal dialog wrapper hosting [`About`] with `DialogScope` isolation and `Alt+C` / `Esc` dismissal.
#[component]
pub fn AboutDialog(
    #[prop(into, optional)] open: Binding<bool>,
    application: &'static Application,
    #[prop(optional)] anchor: Option<DialogAnchor>,
    #[prop(optional)] on_close: Option<UnsyncCallback<()>>,
) -> impl IntoView {
    install_about_stylesheets();
    let on_decision = on_close.map(|cb| UnsyncCallback::new(move |_| cb.run(())));

    view! {
        ModalDialog(
            open = open,
            size = DialogSize::Sm,
            disabled = true,
            anchor = anchor,
            on_decision = on_decision,
            class = "gds-about-dialog",
        ) {
            About(application = application)
        }
    }
}
