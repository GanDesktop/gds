use crate::appearance::theme::color::{color_css, contrast_ratio};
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
            let track = palette.switch_off_for(expected_mode);
            let thumb = palette.switch_thumb_off_for(expected_mode);
            assert!(
                contrast_ratio(track, thumb) >= 3.0,
                "unchecked switch in {builtin:?} {expected_mode:?}"
            );
            assert!(
                contrast_ratio(palette.primary, palette.primary_foreground) >= 3.0,
                "checked switch in {builtin:?} {expected_mode:?}"
            );
            assert!(
                contrast_ratio(palette.control, palette.control_foreground) >= 4.5,
                "control text in {builtin:?} {expected_mode:?}"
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
            assert_eq!(tokens.control.switch_off, color_css(track));
            assert_eq!(tokens.control.switch_thumb, color_css(thumb));
        }
    }
}

#[test]
fn write_css_declarations_uses_explicit_mode_matching_tokens_theme() {
    let typo = typography::Preferences::default()
        .resolve()
        .expect("default typography");
    let motion_policy = motion::Policy::default();
    let prepared = Appearance {
        source: Source::Builtin,
        builtin: BuiltinTheme::Bamboo,
        mode: ModePreference::Dark,
        ..Appearance::default()
    }
    .prepare(Mode::Dark)
    .expect("prepare dark builtin theme");
    let palette = prepared.colors();
    assert_ne!(
        palette.switch_thumb_off_for(Mode::Light),
        palette.switch_thumb_off_for(Mode::Dark)
    );

    let contrast = crate::appearance::theme::Contrast::Normal;
    let mut css = String::new();
    palette.write_css_declarations(Mode::Light, contrast, &mut css);
    let tokens = palette.tokens_theme(Mode::Light, &typo, motion_policy, false, contrast);

    assert!(css.contains(&format!("--gds-switch-off: {};", tokens.control.switch_off)));
    assert!(css.contains(&format!(
        "--gds-switch-thumb-off: {};",
        tokens.control.switch_thumb
    )));
}
