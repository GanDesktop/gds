//! Animated image playback transport, speed control, timeline scrubber, and thumbnail frame picker.

use gds::{
    i18n::{text, text_untracked},
    t,
    ui::{
        IconButtonProps, IconName, ToggleGroupProps, ToggleGroupSelection, ToggleOption,
        button::ButtonVariant,
    },
};
use zgui::{component, prelude::*, view};
use zgui_ui::SliderProps;
use zgui_ui_primitives::Binding;

use super::{
    super::{
        Page,
        chrome::button,
        commands::Command,
        playback::{AnimationLoadStatus, AnimationUnavailableReason, PlaybackSpeed},
    },
    SectionHeadingProps,
};

#[component]
pub(super) fn AnimationInspector(page: Page) -> impl IntoView {
    let w = page.window();
    let playing = w.playback.playing;
    let frame_index = w.playback.frame_index;
    let status = w.playback.status;
    let speed = w.playback.speed;
    let thumbs_version = w.playback.thumbnails_version;
    let version = w.version;
    let busy = w.busy;
    let load_state = w.load_state;
    let subpage = w.subpage;

    let play_icon = Signal::derive_local(move || {
        if playing.get() {
            IconName::Pause
        } else {
            IconName::Play
        }
    });
    let play_label = Signal::derive_local(move || {
        text(if playing.get() {
            "action-pause"
        } else {
            "action-play"
        })
    });
    let play_disabled = Signal::derive_local(move || {
        version.track();
        busy.track();
        load_state.track();
        subpage.track();
        !page.enabled(Command::TogglePlay)
    });
    let counter = move || {
        let total = status.get().frame_count();
        if total > 1 {
            format!("{} / {total}", frame_index.get() + 1)
        } else {
            "—".to_owned()
        }
    };

    let play_button = AnyView::new(view! {
        IconButton(
            icon = play_icon,
            label = play_label,
            variant = ButtonVariant::Outline,
            disabled = play_disabled,
            shortcut = Command::TogglePlay.shortcut(),
            on:click = move |_| page.action(Command::TogglePlay),
        )
    });

    let speed_options = Signal::stored_local(
        PlaybackSpeed::ALL
            .into_iter()
            .map(|preset| ToggleOption::new(preset.label(), preset.label()))
            .collect::<Vec<_>>(),
    );
    let speed_values = Binding::controlled(
        Signal::derive_local(move || vec![speed.get().label().to_owned()]),
        move |next: Vec<String>| {
            if let Some(selected) = next.first()
                && let Some(preset) = PlaybackSpeed::ALL
                    .into_iter()
                    .find(|candidate| candidate.label() == selected)
            {
                page.set_playback_speed(preset);
            }
        },
    );

    let scrubber = move || {
        let total = status.get().frame_count();
        if total <= 1 {
            return AnyView::new(());
        }
        let binding = Binding::controlled(
            Signal::derive_local(move || (frame_index.get() + 1) as f64),
            move |val: f64| {
                let target = (val.round() as usize).saturating_sub(1).min(total - 1);
                if frame_index.get_untracked() != target {
                    page.seek_frame(target);
                }
            },
        );
        AnyView::new(view! {
            box(class = "images-playback-scrubber") {
                Slider(
                    value = binding,
                    min = 1.0,
                    max = total as f64,
                    step = 1.0,
                    label = text("inspector-frames"),
                )
            }
        })
    };

    let frames_grid = move || match status.get() {
        AnimationLoadStatus::Decoding => Either::Left(view! {
            text(class = "images-style-empty") {{move || text("animation-decoding")}}
        }),
        AnimationLoadStatus::Idle => Either::Left(view! {
            text(class = "images-style-empty") {{move || text("animation-unavailable-fallback")}}
        }),
        AnimationLoadStatus::Unavailable(reason) => {
            let key = match reason {
                AnimationUnavailableReason::UnsupportedFormat => "animation-unavailable-format",
                AnimationUnavailableReason::OverBudget => "animation-unavailable-budget",
                AnimationUnavailableReason::SingleFrame
                | AnimationUnavailableReason::DecodeFailed => "animation-unavailable-fallback",
            };
            Either::Left(view! {
                text(class = "images-style-empty") {{move || text(key)}}
            })
        }
        AnimationLoadStatus::Ready {
            frame_count: total,
            truncated,
        } => {
            let items: Vec<AnyView> = (0..total)
                .map(|idx| {
                    let is_selected = move || frame_index.get() == idx;
                    let number = (idx + 1).to_string();
                    let thumb = move || {
                        thumbs_version.track();
                        if let Some(url) = page.frame_thumbnail_url(idx) {
                            AnyView::new(view! {
                                image(class = "images-frame-thumb", src = {Some(url)})
                            })
                        } else {
                            AnyView::new(())
                        }
                    };
                    AnyView::new(view! {
                        control(
                            class = "images-frame-card",
                            class:images-frame-card-selected = is_selected,
                            tabindex = Focus::Sequential,
                            a11y:role = Role::Button,
                            a11y:toggled_on = is_selected,
                            a11y:label = move || t!("action-select-frame", frame = (idx + 1) as i64),
                            on:click = move |_| page.seek_frame(idx),
                        ) {
                            {thumb}
                            box(class = "images-frame-badge") {
                                text { {number} }
                            }
                        }
                    })
                })
                .collect();
            Either::Right(view! {
                column {
                    row(class = "images-frames-grid") {
                        {items}
                    }
                    {truncated.then(|| view! {
                        text(class = "images-style-empty") {{move || text("animation-frames-truncated")}}
                    })}
                }
            })
        }
    };

    view! {
        column(class = "images-playback-panel") {
            column(class = "images-playback-section") {
                row(class = "images-playback-header") {
                    SectionHeading(label = Signal::derive_local(|| text("inspector-playback")))
                    text(class = "images-frame-counter") {{counter}}
                }
                row(
                    class = "images-playback-transport",
                    a11y:role = Role::Group,
                    a11y:label = move || text("inspector-playback"),
                ) {
                    {button(page, Command::PrevFrame)}
                    {play_button}
                    {button(page, Command::NextFrame)}
                }
                {scrubber}
                ToggleGroup(
                    values = speed_values,
                    options = speed_options,
                    selection = ToggleGroupSelection::Single,
                    compact = true,
                    stretch = true,
                    disallow_empty = true,
                    label = text_untracked("inspector-playback-speed"),
                    class = "images-speed-group",
                )
            }
            column(class = "images-inspector-group images-frames-panel") {
                SectionHeading(label = Signal::derive_local(|| text("inspector-frames")))
                scroll(class = "images-frames-scroll") {
                    {frames_grid}
                }
            }
        }
    }
}
