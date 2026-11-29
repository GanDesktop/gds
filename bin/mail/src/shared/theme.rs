use gds::appearance::theme::{Appearance, ModePreference, Source};

pub(crate) fn theme(dark: bool) -> Appearance {
    Appearance {
        source: Source::Builtin,
        mode: if dark {
            ModePreference::Dark
        } else {
            ModePreference::Light
        },
        ..Appearance::default()
    }
}
