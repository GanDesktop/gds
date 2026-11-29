use crate::appearance::theme::{Appearance, BuiltinTheme, Mode, ModePreference, Source};
use crate::appearance::{motion, typography};

#[test]
fn switch_and_control_palette_tokens_are_emitted_and_contrast_across_all_builtin_themes() {
    let typo = typography::Preferences::default()
        .resolve()
        .expect("default typography");
    let motion_policy = motion::Policy::default();

    for builtin in BuiltinTheme::ALL {
        for (pref, expected_mode) in [
            (ModePreference::Light, Mode::Light),
            (ModePreference::Dark, Mode::Dark),
        ] {
            let prepared = Appearance {
                source: Source::Builtin,
                builtin,
                mode: pref,
                ..Appearance::default()
            }
            .prepare(expected_mode)
            .expect("prepare builtin theme");

            let palette = prepared.colors();
            assert_ne!(
                palette.switch_off_for(expected_mode),
                palette.switch_thumb_off_for(expected_mode),
                "unchecked switch track and thumb must contrast in {builtin:?} {expected_mode:?}"
            );
            assert_ne!(
                palette.primary, palette.primary_foreground,
                "checked switch track and thumb must contrast in {builtin:?} {expected_mode:?}"
            );
            assert_ne!(
                palette.control, palette.control_foreground,
                "neutral control fill and ink must contrast in {builtin:?} {expected_mode:?}"
            );
            assert_ne!(
                palette.control, palette.panel,
                "neutral control fill must stand apart from dialog panel in {builtin:?} {expected_mode:?}"
            );

            let css = prepared.gds_stylesheet_css(&typo, motion_policy);
            for token in [
                "--gds-control:",
                "--gds-control-foreground:",
                "--gds-control-hover:",
                "--gds-control-pressed:",
                "--gds-control-border:",
                "--gds-surface-container-lowest:",
                "--gds-surface-container-highest:",
                "--gds-secondary:",
                "--gds-secondary-container:",
                "--gds-tertiary:",
                "--gds-tertiary-container:",
                "--gds-error-container:",
                "--gds-inverse-surface:",
                "--gds-switch-off:",
                "--gds-switch-thumb-off:",
            ] {
                assert!(css.contains(token), "missing {token} in {builtin:?}");
            }

            let tokens = prepared.tokens_theme(&typo, motion_policy);
            assert_ne!(tokens.control.switch_off, tokens.control.switch_thumb);
            assert!(!tokens.control.switch_thumb_on.is_empty());
        }
    }
}
