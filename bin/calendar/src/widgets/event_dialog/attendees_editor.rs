//! `ATTENDEE` participant editor for [`super::EventEditorDialog`].

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, SelectFieldProps, SelectOption, TagProps, TagSize,
        button::{ButtonProps, ButtonSize, ButtonVariant},
        field::InputFieldProps,
    },
};
use zgui::{prelude::*, view};
use zgui_ui_primitives::Binding;

use crate::entities::{PartStat, Participant, ParticipantRole};

fn role_badge(role: ParticipantRole) -> &'static str {
    match role {
        ParticipantRole::Chair => "CHAIR",
        ParticipantRole::Required => "REQ",
        ParticipantRole::Optional => "OPT",
        ParticipantRole::NonParticipant => "FYI",
    }
}

fn partstat_label(stat: PartStat) -> String {
    match stat {
        PartStat::Accepted => text("cal-status-accepted"),
        PartStat::Tentative => text("cal-status-tentative"),
        PartStat::Declined => text("cal-status-declined"),
        PartStat::NeedsAction => text("cal-status-pending"),
    }
}

pub(super) fn render_attendees_editor(
    attendees: RwSignal<Vec<Participant>, LocalStorage>,
) -> AnyView {
    let email_in = RwSignal::new_local(String::new());
    let name_in = RwSignal::new_local(String::new());
    let role_in = RwSignal::new_local("required".to_owned());

    let email_bind = Binding::controlled(
        Signal::derive_local(move || email_in.get()),
        move |v: String| email_in.set(v),
    );
    let name_bind = Binding::controlled(
        Signal::derive_local(move || name_in.get()),
        move |v: String| name_in.set(v),
    );
    let role_bind = Binding::controlled(
        Signal::derive_local(move || role_in.get()),
        move |v: String| role_in.set(v),
    );
    let add_disabled = Signal::derive_local(move || email_in.with(|e| e.trim().is_empty()));

    AnyView::new(view! {
        column(class = "cal-ed-field") {
            text(class = "cal-ed-label") { {move || text("cal-people")} }
            column(class = "cal-ed-list") {
                {move || {
                    attendees
                        .get()
                        .into_iter()
                        .enumerate()
                        .map(|(idx, person)| {
                            let primary = person.display_name().to_owned();
                            let secondary = person
                                .common_name
                                .as_deref()
                                .filter(|n| !n.is_empty())
                                .map(|_| person.address.clone());
                            let role_lbl = role_badge(person.role);
                            let stat_lbl = partstat_label(person.partstat);
                            AnyView::new(view! {
                                row(class = "cal-ed-list-item") {
                                    row(class = "cal-ed-list-main") {
                                        Icon(name = IconName::User, size = 12.0, class = "cal-muted")
                                        column(class = "cal-ed-list-text") {
                                            text(class = "cal-ed-list-title cal-ellipsis") { {primary} }
                                            {secondary.map(|addr| AnyView::new(view! {
                                                text(class = "cal-ed-sub cal-ellipsis") { {addr} }
                                            }))}
                                        }
                                    }
                                    row(class = "cal-ed-badges") {
                                        Tag(size = TagSize::Xs) { {role_lbl} }
                                        Tag(size = TagSize::Xs) { {stat_lbl} }
                                        IconButton(
                                            icon = IconName::X,
                                            size = ButtonSize::IconXs,
                                            label = text("cal-delete"),
                                            on:click = move |_| {
                                                attendees.update(|items| {
                                                    if idx < items.len() {
                                                        items.remove(idx);
                                                    }
                                                });
                                            },
                                        )
                                    }
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }
            row(class = "cal-ed-add-row") {
                InputField(
                    class = "cal-ed-flex",
                    value = email_bind,
                    compact = true,
                    placeholder = Signal::derive_local(|| text("cal-att-email-ph")),
                    label = Signal::derive_local(|| text("cal-att-email-ph")),
                )
                InputField(
                    class = "cal-ed-flex",
                    value = name_bind,
                    compact = true,
                    placeholder = Signal::derive_local(|| text("cal-att-name-ph")),
                    label = Signal::derive_local(|| text("cal-att-name-ph")),
                )
            }
            row(class = "cal-ed-add-row") {
                box(class = "cal-ed-flex") {
                    SelectField(
                        value = role_bind,
                        compact = true,
                        options = Signal::derive_local(|| {
                            vec![
                                SelectOption::new("required", text("cal-att-required")),
                                SelectOption::new("optional", text("cal-att-optional")),
                            ]
                        }),
                    )
                }
                Button(
                    variant = ButtonVariant::Outline,
                    size = ButtonSize::Sm,
                    icon = IconName::Plus,
                    disabled = add_disabled,
                    on:click = move |_| {
                        let raw_email = email_in.get_untracked();
                        let email = raw_email.trim().trim_start_matches("mailto:").to_owned();
                        if email.is_empty() {
                            return;
                        }
                        let raw_name = name_in.get_untracked();
                        let common_name = (!raw_name.trim().is_empty()).then(|| raw_name.trim().to_owned());
                        let role = if role_in.get_untracked() == "optional" {
                            ParticipantRole::Optional
                        } else {
                            ParticipantRole::Required
                        };
                        attendees.update(|items| {
                            if !items.iter().any(|p| p.is(&email)) {
                                items.push(Participant {
                                    address: email,
                                    common_name,
                                    role,
                                    partstat: PartStat::NeedsAction,
                                    rsvp: true,
                                });
                            }
                        });
                        email_in.set(String::new());
                        name_in.set(String::new());
                    },
                ) { {move || text("cal-add")} }
            }
        }
    })
}
