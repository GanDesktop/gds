use super::{Appearance, Error, Mode, ModePreference, Source, validate_opacity};
use crate::app::Gds;
use crate::service::task_manager::Scope;
use zgui::reactive::{Mounted, install, prelude::*};

#[test]
fn appearance_defaults_follow_system_without_changing_explicit_legacy_choices() {
    let appearance: Appearance = serde_json::from_str("{}").expect("valid settings JSON");
    assert_eq!(appearance, Appearance::default());
    assert_eq!(appearance.source, Source::System);
    assert_eq!(appearance.mode, ModePreference::System);
    assert!(!appearance.rounded_corners);
    let explicit: Appearance = toml::from_str("source = 'dms'").expect("explicit DMS selection");
    assert_eq!(explicit.source, Source::System);
    let encoded = toml::to_string(&explicit).expect("system appearance serialization");
    assert!(encoded.contains("source = \"system\""));
    assert_eq!(
        toml::from_str::<Appearance>(&encoded).expect("system appearance"),
        explicit
    );
    for removed in ["qt5ct", "qt6ct"] {
        assert!(toml::from_str::<Appearance>(&format!("source = '{removed}'")).is_err());
    }
    for (stored, expected) in [
        ("light", ModePreference::Light),
        ("dark", ModePreference::Dark),
    ] {
        let source = format!("source = 'builtin'\nmode = '{stored}'\n");
        let legacy: Appearance = toml::from_str(&source).expect("legacy appearance configuration");
        assert_eq!(legacy.source, Source::Builtin);
        assert_eq!(legacy.builtin, super::BuiltinTheme::Bamboo);
        assert_eq!(legacy.mode, expected);
        let encoded = serde_json::to_value(legacy).expect("serializable appearance");
        assert_eq!(encoded["mode"], stored);
    }
}

#[test]
fn builtin_fallback_keeps_the_mode_intent_and_uses_safe_material_defaults() {
    for mode in [
        ModePreference::System,
        ModePreference::Light,
        ModePreference::Dark,
    ] {
        let requested = Appearance {
            source: Source::System,
            builtin: Default::default(),
            mode,
            content_opacity: f32::NAN,
            sidebar_opacity: -1.0,
            rounded_corners: true,
        };
        let fallback = requested.builtin_fallback();
        assert_eq!(fallback.source, Source::Builtin);
        assert_eq!(fallback.mode, mode);
        assert!(fallback.rounded_corners);
        assert_eq!(
            fallback.content_opacity,
            Appearance::default().content_opacity
        );
        assert_eq!(
            fallback.sidebar_opacity,
            Appearance::default().sidebar_opacity
        );
        assert_eq!(requested.source, Source::System);
        assert!(requested.content_opacity.is_nan());
    }
}

#[test]
fn missing_palette_fallback_preserves_valid_opacity_and_selected_builtin() {
    let directory = tempfile::tempdir().expect("isolated theme directory");
    let requested = Appearance {
        source: Source::Custom(directory.path().join("missing.toml")),
        builtin: super::BuiltinTheme::Neon,
        mode: ModePreference::Light,
        content_opacity: 1.0,
        sidebar_opacity: 0.8,
        rounded_corners: true,
    };
    assert!(requested.prepare(Mode::Dark).is_err());
    let fallback = requested.builtin_fallback();
    let prepared = fallback.prepare(Mode::Dark).expect("local fallback");
    assert_eq!(prepared.appearance.content_opacity, 1.0);
    assert_eq!(prepared.appearance.sidebar_opacity, 0.8);
    assert_eq!(prepared.appearance.builtin, super::BuiltinTheme::Neon);
    assert_eq!(prepared.loaded.mode, Mode::Light);
    assert!(prepared.appearance.rounded_corners);
}

#[test]
fn platform_appearance_is_only_used_for_system_mode() {
    assert_eq!(ModePreference::System.resolve(Mode::Light), Mode::Light);
    assert_eq!(ModePreference::System.resolve(Mode::Dark), Mode::Dark);
    assert_eq!(ModePreference::Light.resolve(Mode::Dark), Mode::Light);
    assert_eq!(ModePreference::Dark.resolve(Mode::Light), Mode::Dark);
}

#[test]
fn invalid_opacity_is_rejected_instead_of_silently_clamped() {
    for value in [f32::NAN, f32::INFINITY, -0.1, 1.1] {
        assert!(matches!(
            validate_opacity("content_opacity", value),
            Err(Error::InvalidOpacity { .. })
        ));
    }
    assert!(validate_opacity("content_opacity", 0.0).is_ok());
    assert!(validate_opacity("content_opacity", 1.0).is_ok());
}

#[test]
fn theme_and_typography_updates_reach_public_stylesheet_tokens() {
    fn property<'a>(css: &'a str, name: &str) -> &'a str {
        css.split(['{', ';', '}'])
            .filter_map(|declaration| declaration.split_once(':'))
            .find_map(|(key, value)| (key.trim() == name).then(|| value.trim()))
            .unwrap_or_else(|| panic!("missing CSS property {name}"))
    }

    fn pixels(css: &str, name: &str) -> f32 {
        property(css, name)
            .strip_suffix("px")
            .expect("CSS pixels")
            .parse()
            .expect("numeric length")
    }

    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| {
        let gds = Gds::install(Scope::default());
        let app = gds.appearance();
        let initial_css = app.full_stylesheet_css();
        let initial_row = pixels(&initial_css, "--gds-list-row-height");
        let initial_font = pixels(&initial_css, "--gds-font-size");

        app.theme()
            .apply(&Appearance {
                source: Source::Builtin,
                builtin: super::BuiltinTheme::Neon,
                mode: ModePreference::Light,
                content_opacity: 0.75,
                sidebar_opacity: 0.5,
                rounded_corners: true,
            })
            .expect("apply builtin neon light");
        assert_eq!(app.theme().mode(), Mode::Light);
        assert!(app.theme().rounded_corners());
        assert!(app.theme().material().is_translucent());
        assert!((app.theme().content_background().alpha() - 0.75).abs() < 1e-4);

        let updated_css = app.full_stylesheet_css();
        assert_eq!(property(&updated_css, "color-scheme"), "light");
        assert_eq!(
            property(&updated_css, "--gds-primary"),
            super::color::color_css(app.theme().colors().primary)
        );
        assert_eq!(
            property(&updated_css, "--zui-color-primary"),
            property(&updated_css, "--gds-primary")
        );
        assert_eq!(
            property(&updated_css, "--gds-sidebar-opacity")
                .parse::<f32>()
                .unwrap(),
            0.5
        );
        assert_eq!(
            property(&updated_css, "--gds-content-opacity")
                .parse::<f32>()
                .unwrap(),
            0.75
        );

        app.typography()
            .apply(&crate::appearance::typography::Preferences {
                family: None,
                size: 20.0,
            })
            .expect("apply font scale");
        assert_eq!(app.typography().size(), 20.0);
        let scaled_css = app.gds_stylesheet_css();
        assert_eq!(pixels(&scaled_css, "--gds-font-size"), 20.0);
        let row_scale = pixels(&scaled_css, "--gds-list-row-height") / initial_row;
        assert!((row_scale - 20.0 / initial_font).abs() < 0.001);
    });
    root.unmount();
}

#[test]
fn contrast_more_lifts_all_builtin_themes_to_wcag_floors_and_forces_opaque_surfaces() {
    use super::color::{color_css, contrast_ratio};
    use super::{BuiltinTheme, Contrast};

    let typo = crate::appearance::typography::Preferences::default()
        .resolve()
        .expect("default typography");
    let motion = crate::appearance::motion::Policy::default();

    for theme in BuiltinTheme::ALL {
        for mode in [Mode::Light, Mode::Dark] {
            let appearance = Appearance {
                source: Source::Builtin,
                builtin: theme,
                mode: match mode {
                    Mode::Light => ModePreference::Light,
                    Mode::Dark => ModePreference::Dark,
                },
                content_opacity: 0.65,
                sidebar_opacity: 0.45,
                rounded_corners: false,
            };
            let normal = appearance
                .prepare_with_contrast(mode, Contrast::Normal)
                .expect("normal contrast palette");
            let enhanced = appearance
                .prepare_with_contrast(mode, Contrast::More)
                .expect("high contrast palette");

            assert_eq!(normal.contrast(), Contrast::Normal);
            assert_eq!(enhanced.contrast(), Contrast::More);

            // Opacity is forced opaque under Contrast::More without altering saved preferences.
            assert!((enhanced.appearance().content_opacity - 0.65).abs() < 1e-4);
            assert!(!enhanced.material().is_translucent());
            assert!((enhanced.material().content_opacity - 1.0).abs() < 1e-4);
            assert!((enhanced.material().sidebar_opacity - 1.0).abs() < 1e-4);

            let c = enhanced.colors();
            assert!(
                contrast_ratio(c.foreground, c.content) >= 6.95,
                "{theme:?} {mode:?} foreground contrast"
            );
            assert!(
                contrast_ratio(c.sidebar_foreground, c.sidebar) >= 6.95,
                "{theme:?} {mode:?} sidebar_foreground contrast"
            );
            assert!(
                contrast_ratio(c.muted_foreground, c.content) >= 4.95,
                "{theme:?} {mode:?} muted_foreground contrast"
            );
            assert!(
                contrast_ratio(c.border, c.content) >= 3.45,
                "{theme:?} {mode:?} border contrast"
            );
            assert!(
                contrast_ratio(c.outline, c.content) >= 4.95,
                "{theme:?} {mode:?} outline contrast"
            );
            assert!(
                contrast_ratio(c.primary, c.content) >= 4.45,
                "{theme:?} {mode:?} primary contrast"
            );
            assert!(
                contrast_ratio(c.primary_foreground, c.primary) >= 6.95,
                "{theme:?} {mode:?} primary_foreground contrast"
            );
            assert!(
                contrast_ratio(c.selection, c.content) >= 1.34,
                "{theme:?} {mode:?} selection surface contrast"
            );
            assert!(
                contrast_ratio(c.selection_foreground, c.selection) >= 6.95,
                "{theme:?} {mode:?} selection_foreground contrast"
            );
            assert!(
                contrast_ratio(c.link, c.content) >= 5.45,
                "{theme:?} {mode:?} link contrast"
            );
            assert!(
                contrast_ratio(c.error, c.content) >= 4.45,
                "{theme:?} {mode:?} error contrast"
            );
            assert!(
                contrast_ratio(c.success, c.content) >= 4.45,
                "{theme:?} {mode:?} success contrast"
            );
            assert!(
                contrast_ratio(c.warning, c.content) >= 4.45,
                "{theme:?} {mode:?} warning contrast"
            );

            // CSS tokens reflect stronger focus outline and full control outline border.
            let tokens = enhanced.tokens_theme(&typo, motion);
            assert_eq!(tokens.focus.ring_outline, "2px solid var(--zui-color-ring)");
            assert_eq!(tokens.focus.ring_offset, "-2px");
            assert_eq!(tokens.control.outline_border, color_css(c.outline));
            let css = enhanced.gds_stylesheet_css(&typo, motion);
            assert!(css.contains("--gds-contrast: more;"));
            assert!(css.contains("--gds-content-opacity: 1;"));

            // Dedicated HighContrast theme already exceeds core floors and passes through untouched.
            if theme == BuiltinTheme::HighContrast {
                assert_eq!(c.content, normal.colors().content);
                assert_eq!(c.foreground, normal.colors().foreground);
                assert_eq!(c.border, normal.colors().border);
                assert_eq!(c.outline, normal.colors().outline);
            }
        }
    }
}

#[test]
fn apply_startup_reports_invalid_opacity_without_overwriting_system_source() {
    install().expect("install reactive runtime");
    let root = Mounted::new();
    root.with(|| {
        let gds = Gds::install(Scope::default());
        let theme = gds.appearance().theme();
        let mut appearance = Appearance {
            source: Source::System,
            content_opacity: 1.5,
            ..Appearance::default()
        };

        let notice = theme
            .apply_startup(&mut appearance)
            .expect("built-in fallback should still apply for the session");

        let message = notice.expect("invalid opacity must surface a user-facing notice");
        assert!(
            message.contains("content_opacity"),
            "unexpected notice: {message}"
        );
        assert_eq!(appearance.source, Source::System);
        assert_eq!(appearance.content_opacity, 1.5);
        assert_eq!(
            theme
                .prepared()
                .with_untracked(|p| p.appearance().source.clone()),
            Source::Builtin
        );
        assert_eq!(
            theme
                .prepared()
                .with_untracked(|p| p.appearance().content_opacity),
            Appearance::default().content_opacity
        );
    });
    root.unmount();
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[test]
fn portal_refresh_is_cancelled_by_newer_user_edits() {
    use crate::service::task_manager::Supervisor;
    use zgui::reactive::flush;

    let supervisor = Supervisor::new(false).expect("start supervisor");
    install().expect("install reactive runtime");
    let root = Mounted::new();
    let theme = root.with(|| {
        let gds = Gds::install(supervisor.scope());
        let theme = gds.appearance().theme().clone();
        theme
            .apply(&Appearance {
                source: Source::Builtin,
                mode: ModePreference::System,
                content_opacity: 1.0,
                sidebar_opacity: 1.0,
                rounded_corners: false,
                ..Appearance::default()
            })
            .expect("apply initial builtin theme");
        theme.refresh_for_portal(super::PortalRefresh::Contrast);
        theme
            .update_opacity(0.6, 0.5)
            .expect("apply newer opacity edit");
        theme.update_window_corners(true);
        theme
    });

    supervisor.shutdown();
    flush();

    root.with(|| {
        let active = theme.prepared().with_untracked(|p| p.appearance().clone());
        assert!((active.content_opacity - 0.6).abs() < 1e-4);
        assert!((active.sidebar_opacity - 0.5).abs() < 1e-4);
        assert!(active.rounded_corners);
    });
    root.unmount();
}
