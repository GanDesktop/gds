use super::{self as noctalia, TEMPLATE};
use crate::appearance::theme::{Error, Mode, ModePreference, provider::color::rgb};
use std::path::Path;
use zgui::canvas::zgui_color::Color;

fn color(value: u32) -> Color {
    rgb(value)
}

fn rendered_template(active_mode: &str) -> String {
    let overrides: &[(&str, &str)] = &[
        ("surface.dark", "#101214"),
        ("surface_container_lowest.dark", "#0b0e10"),
        ("surface_container_low.dark", "#181c20"),
        ("surface_container_high.dark", "#262a2f"),
        ("surface_container_highest.dark", "#31353a"),
        ("primary_container.dark", "#00497d"),
        ("on_primary_container.dark", "#d1e4ff"),
        ("secondary_container.dark", "#3a4857"),
        ("on_secondary_container.dark", "#d5e4f7"),
        ("tertiary_container.dark", "#514060"),
        ("error_container.dark", "#93000a"),
        ("terminal_foreground.dark", "#d0d4dc"),
        ("terminal_background.dark", "#0c0e11"),
        ("terminal_cursor.dark", "#9ecaff"),
        ("terminal_cursor_text.dark", "#003258"),
        ("terminal_selection_bg.dark", "#243b55"),
        ("terminal_selection_fg.dark", "#eef4ff"),
        ("terminal_normal_black.dark", "#110000"),
        ("terminal_normal_white.dark", "#110007"),
        ("terminal_bright_black.dark", "#220000"),
        ("terminal_bright_white.dark", "#220007"),
        ("surface.light", "#f8f9ff"),
        ("surface_container_lowest.light", "#ffffff"),
        ("secondary_container.light", "#d5e4f7"),
        ("terminal_background.light", "#f5f7fc"),
        ("terminal_selection_bg.light", "#cfe4ff"),
        ("terminal_selection_fg.light", "#082038"),
        ("terminal_normal_black.light", "#aa0000"),
        ("terminal_bright_white.light", "#bb0007"),
    ];
    let mut out = TEMPLATE.replace("{{ mode }}", active_mode);
    let mut idx = 0u32;
    while let Some(start) = out.find("{{ colors.") {
        let end = out[start..].find(" }}").expect("closing placeholder") + start + 3;
        let inner = &out[start + 10..end - 3];
        let key = inner.strip_suffix(".hex").unwrap_or(inner);
        let value = overrides
            .iter()
            .find_map(|(k, v)| (*k == key).then_some(*v))
            .map(str::to_owned)
            .unwrap_or_else(|| {
                idx += 1;
                format!("#{:06x}", 0x203040 + idx)
            });
        out.replace_range(start..end, &value);
    }
    out
}

#[test]
fn canonical_template_renders_valid_dark_and_light_palettes_including_terminal_roles() {
    let dark = noctalia::parse(
        &rendered_template("dark"),
        Path::new("noctalia.json"),
        ModePreference::System,
    )
    .expect("rendered dark Noctalia template");
    assert_eq!(dark.mode, Mode::Dark);
    assert_eq!(dark.palette.content, color(0x101214));
    assert_eq!(dark.palette.sidebar, color(0x181c20));
    assert_eq!(dark.palette.panel, color(0x262a2f));
    assert_eq!(dark.palette.surface_container_lowest, color(0x0b0e10));
    assert_eq!(dark.palette.surface_container_highest, color(0x31353a));
    assert_eq!(dark.palette.control, color(0x31353a));
    assert_eq!(dark.palette.secondary_container, color(0x3a4857));
    assert_eq!(dark.palette.on_secondary_container, color(0xd5e4f7));
    assert_eq!(dark.palette.tertiary_container, color(0x514060));
    assert_eq!(dark.palette.error_container, color(0x93000a));
    assert_eq!(dark.palette.selection, color(0x00497d));
    assert_eq!(dark.palette.selection_foreground, color(0xd1e4ff));
    assert_eq!(dark.palette.terminal.foreground, color(0xd0d4dc));
    assert_eq!(dark.palette.terminal.background, color(0x0c0e11));
    assert_eq!(dark.palette.terminal.cursor, color(0x9ecaff));
    assert_eq!(dark.palette.terminal.cursor_text, color(0x003258));
    assert_eq!(dark.palette.terminal.selection, color(0x243b55));
    assert_eq!(dark.palette.terminal.selection_text, color(0xeef4ff));
    assert_eq!(dark.palette.terminal.normal[0], color(0x110000));
    assert_eq!(dark.palette.terminal.normal[7], color(0x110007));
    assert_eq!(dark.palette.terminal.bright[0], color(0x220000));
    assert_eq!(dark.palette.terminal.bright[7], color(0x220007));

    let light_override = noctalia::parse(
        &rendered_template("dark"),
        Path::new("noctalia.json"),
        ModePreference::Light,
    )
    .expect("explicit light mode selects light UI and terminal schemes");
    assert_eq!(light_override.mode, Mode::Light);
    assert_eq!(light_override.palette.content, color(0xf8f9ff));
    assert_eq!(
        light_override.palette.surface_container_lowest,
        color(0xffffff)
    );
    assert_eq!(light_override.palette.control, color(0xffffff));
    assert_eq!(light_override.palette.secondary_container, color(0xd5e4f7));
    assert_eq!(light_override.palette.terminal.background, color(0xf5f7fc));
    assert_eq!(light_override.palette.terminal.selection, color(0xcfe4ff));
    assert_eq!(
        light_override.palette.terminal.selection_text,
        color(0x082038)
    );
    assert_eq!(light_override.palette.terminal.normal[0], color(0xaa0000));
    assert_eq!(light_override.palette.terminal.bright[7], color(0xbb0007));
}

#[test]
fn terminal_section_is_optional_when_absent_and_atomic_when_present() {
    let minimal = r##"{
        "mode": "dark",
        "colors": {
            "dark": {
                "surface": "#101010",
                "on_surface": "#eeeeee",
                "primary": "#888888",
                "on_primary": "#111111"
            }
        }
    }"##;
    let fallback = noctalia::parse(minimal, Path::new("noctalia.json"), ModePreference::System)
        .expect("absent terminal section uses fallback");
    assert_eq!(
        fallback.palette.terminal.background,
        fallback.palette.content
    );
    assert_eq!(
        fallback.palette.terminal.foreground,
        fallback.palette.foreground
    );

    let mut null_terminal: serde_json::Value =
        serde_json::from_str(&rendered_template("dark")).expect("valid fixture");
    null_terminal["terminal"] = serde_json::Value::Null;
    assert!(
        noctalia::parse(
            &null_terminal.to_string(),
            Path::new("noctalia.json"),
            ModePreference::Dark
        )
        .is_err()
    );

    let mut short_ansi: serde_json::Value =
        serde_json::from_str(&rendered_template("dark")).expect("valid fixture");
    short_ansi["terminal"]["dark"]["normal"] = serde_json::json!(["#000000"]);
    assert!(
        noctalia::parse(
            &short_ansi.to_string(),
            Path::new("noctalia.json"),
            ModePreference::Dark
        )
        .is_err()
    );
}

#[test]
fn unsupported_schema_version_is_rejected() {
    let mut future: serde_json::Value =
        serde_json::from_str(&rendered_template("dark")).expect("valid fixture");
    future["schema_version"] = serde_json::json!(2);
    assert!(matches!(
        noctalia::parse(
            &future.to_string(),
            Path::new("noctalia.json"),
            ModePreference::System
        ),
        Err(Error::Invalid { field, .. }) if field == "schema_version"
    ));
}

#[cfg(unix)]
fn accept_ipc_command(listener: &std::os::unix::net::UnixListener) -> String {
    use std::io::{Read, Write};
    let (mut stream, _) = listener.accept().expect("accept Noctalia IPC connection");
    let mut command = String::new();
    stream
        .read_to_string(&mut command)
        .expect("read Noctalia IPC command");
    stream
        .write_all(b"ok\n")
        .expect("acknowledge Noctalia IPC command");
    command
}

#[cfg(unix)]
#[test]
fn cold_start_provisions_template_and_renders_via_ipc_while_respecting_user_config() {
    let sandbox = tempfile::tempdir().expect("isolated Noctalia sandbox");
    let cache_dir = sandbox.path().join("cache");
    let config_dir = sandbox.path().join("config/noctalia");
    let socket = sandbox.path().join("noctalia-wayland-0.sock");
    let listener =
        std::os::unix::net::UnixListener::bind(&socket).expect("bind fake Noctalia socket");
    let output = noctalia::output_path(&cache_dir);
    let rendered = rendered_template("dark");
    let output_for_server = output.clone();

    let server = std::thread::spawn(move || {
        let reload = accept_ipc_command(&listener);
        let apply = accept_ipc_command(&listener);
        std::fs::create_dir_all(output_for_server.parent().expect("output parent"))
            .expect("create output parent");
        std::fs::write(&output_for_server, rendered).expect("write rendered Noctalia export");
        (reload, apply)
    });

    let env = noctalia::Environment {
        cache_dir: &cache_dir,
        config_dir: config_dir.clone(),
        socket: &socket,
    };
    let loaded = noctalia::load_with(&env, ModePreference::System)
        .expect("bootstrap Noctalia template and load rendered palette");
    let (reload, apply) = server.join().expect("IPC server thread");

    assert_eq!(reload, "config-reload");
    assert_eq!(apply, "templates-apply");
    assert_eq!(loaded.mode, Mode::Dark);
    assert_eq!(loaded.source_path.as_deref(), Some(output.as_path()));
    assert_eq!(
        std::fs::read_to_string(cache_dir.join("gds/theme/noctalia-template.json"))
            .expect("staged template"),
        TEMPLATE
    );

    let custom_config = "[theme.templates.user.gds]\ninput_path = \"/custom/gds.json\"\n";
    let config_path = config_dir.join("gds.toml");
    std::fs::write(&config_path, custom_config).expect("write custom user gds.toml");
    let steady = noctalia::load_with(&env, ModePreference::Light)
        .expect("steady-state load reuses existing export without IPC");
    assert_eq!(steady.mode, Mode::Light);
    assert_eq!(
        std::fs::read_to_string(&config_path).expect("read preserved user gds.toml"),
        custom_config
    );
}

#[cfg(unix)]
#[test]
fn ipc_rejection_and_cancellation_surface_structured_diagnostics() {
    use std::{
        io::{Read, Write},
        time::{Duration, Instant},
    };
    use tokio_util::sync::CancellationToken;

    let sandbox = tempfile::tempdir().expect("isolated Noctalia sandbox");
    let cache_dir = sandbox.path().join("cache");
    let config_dir = sandbox.path().join("config/noctalia");
    let socket = sandbox.path().join("noctalia-reject.sock");
    let listener =
        std::os::unix::net::UnixListener::bind(&socket).expect("bind rejecting Noctalia socket");

    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept IPC");
            let mut command = String::new();
            let _ = stream.read_to_string(&mut command);
            let _ = stream.write_all(b"err: template engine disabled\n");
        }
    });

    let env = noctalia::Environment {
        cache_dir: &cache_dir,
        config_dir: config_dir.clone(),
        socket: &socket,
    };
    let err = noctalia::load_with(&env, ModePreference::System)
        .expect_err("IPC rejection without export must report structured error");
    server.join().expect("rejecting IPC thread");
    assert!(
        matches!(
            &err,
            Error::ProviderRetry { provider: "Noctalia", initial, .. }
                if matches!(
                    initial.as_ref(),
                    Error::Provider {
                        provider: "Noctalia",
                        operation: "ipc_command",
                        detail,
                    } if detail.contains("template engine disabled")
                )
        ),
        "expected structured ProviderRetry preserving IPC rejection, got {err:?}"
    );

    // Cancellation during render wait must abort promptly instead of blocking for 750ms.
    let slow_socket = sandbox.path().join("noctalia-slow.sock");
    let slow_listener = std::os::unix::net::UnixListener::bind(&slow_socket).expect("bind socket");
    let cancel = CancellationToken::new();
    let cancel_after_ipc = cancel.clone();
    let slow_server = std::thread::spawn(move || {
        let _ = accept_ipc_command(&slow_listener);
        cancel_after_ipc.cancel();
    });

    let slow_env = noctalia::Environment {
        cache_dir: &cache_dir,
        config_dir,
        socket: &slow_socket,
    };
    let started = Instant::now();
    let cancelled = noctalia::load_with_cancel(&slow_env, ModePreference::System, Some(&cancel))
        .expect_err("cancelled wait must return Error::Cancelled");
    let elapsed = started.elapsed();
    slow_server.join().expect("slow server");
    assert!(matches!(cancelled, Error::Cancelled));
    assert!(
        elapsed < Duration::from_millis(400),
        "cancellation should abort wait promptly, took {elapsed:?}"
    );
}
