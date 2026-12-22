//! Multi-`VALARM` reminder editor for [`super::EventEditorDialog`].

use gds::{
    i18n::text_untracked as text,
    ui::{
        IconButtonProps, IconName, IconProps, SelectFieldProps, SelectOption,
        button::{ButtonProps, ButtonSize, ButtonVariant},
    },
};
use zgui::{prelude::*, view};
use zgui_ui_primitives::Binding;

use crate::{entities::AlarmTrigger, shared::time::format_reminder_minutes};

const ADD_ALARM_OPTIONS: &[(&str, &str)] = &[
    ("0", "cal-rem-0"),
    ("5", "cal-rem-5"),
    ("10", "cal-rem-10"),
    ("15", "cal-rem-15"),
    ("30", "cal-rem-30"),
    ("60", "cal-rem-60"),
    ("120", "cal-rem-120"),
    ("1440", "cal-rem-1440"),
];

pub(super) fn render_alarms_editor(alarms: RwSignal<Vec<AlarmTrigger>, LocalStorage>) -> AnyView {
    let picker = RwSignal::new_local("15".to_owned());
    let picker_bind = Binding::controlled(
        Signal::derive_local(move || picker.get()),
        move |v: String| picker.set(v),
    );

    AnyView::new(view! {
        column(class = "cal-ed-field") {
            text(class = "cal-ed-label") { {move || text("cal-reminders")} }
            column(class = "cal-ed-list") {
                {move || {
                    let list = alarms.get();
                    if list.is_empty() {
                        return vec![AnyView::new(view! {
                            text(class = "cal-ed-sub") { {text("cal-no-reminder")} }
                        })];
                    }
                    list.into_iter()
                        .enumerate()
                        .map(|(idx, alarm)| {
                            let lbl = alarm
                                .minutes_before_start()
                                .map(format_reminder_minutes)
                                .unwrap_or_else(|| text("cal-custom-alarm"));
                            AnyView::new(view! {
                                row(class = "cal-ed-list-item") {
                                    row(class = "cal-ed-list-main") {
                                        Icon(name = IconName::Bell, size = 12.0, class = "cal-muted")
                                        text(class = "cal-ed-list-title") { {lbl} }
                                    }
                                    IconButton(
                                        icon = IconName::X,
                                        size = ButtonSize::IconXs,
                                        label = text("cal-delete"),
                                        on:click = move |_| {
                                            alarms.update(|items| {
                                                if idx < items.len() {
                                                    items.remove(idx);
                                                }
                                            });
                                        },
                                    )
                                }
                            })
                        })
                        .collect::<Vec<_>>()
                }}
            }
            row(class = "cal-ed-add-row") {
                box(class = "cal-ed-flex") {
                    SelectField(
                        value = picker_bind,
                        compact = true,
                        options = Signal::derive_local(|| {
                            ADD_ALARM_OPTIONS
                                .iter()
                                .map(|&(val, key)| SelectOption::new(val, text(key)))
                                .collect::<Vec<_>>()
                        }),
                    )
                }
                Button(
                    variant = ButtonVariant::Outline,
                    size = ButtonSize::Sm,
                    icon = IconName::Plus,
                    on:click = move |_| {
                        if let Ok(mins) = picker.get_untracked().parse::<i64>() {
                            let trigger = AlarmTrigger::before_start(mins);
                            alarms.update(|items| {
                                if !items.contains(&trigger) {
                                    items.push(trigger);
                                }
                            });
                        }
                    },
                ) { {move || text("cal-add")} }
            }
        }
    })
}
