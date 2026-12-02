use super::{ActiveDesktop, Session, SessionDesktop};

#[test]
fn plasma_and_gnome_sessions_take_precedence_over_standalone_shells() {
    assert_eq!(SessionDesktop::from_env("KDE"), Some(SessionDesktop::Kde));
    assert_eq!(
        SessionDesktop::from_env("custom:kde"),
        Some(SessionDesktop::Kde)
    );
    assert_eq!(
        SessionDesktop::from_env("GNOME"),
        Some(SessionDesktop::Gnome)
    );
    assert_eq!(
        SessionDesktop::from_env("ubuntu:GNOME-Classic:gnome"),
        Some(SessionDesktop::Gnome)
    );
    assert_eq!(SessionDesktop::from_env("niri"), None);
    assert_eq!(SessionDesktop::from_env("Hyprland"), None);
    assert_eq!(SessionDesktop::from_env(""), None);
}

#[cfg(unix)]
#[test]
fn standalone_sessions_require_live_ipc_sockets_and_match_display_scope() {
    use std::os::unix::net::UnixListener;

    let runtime = tempfile::tempdir().expect("isolated runtime dir");
    let dir = runtime.path();

    let stale_dms = dir.join("dms-100.sock");
    let listener = UnixListener::bind(&stale_dms).expect("bind temporary DMS socket");
    drop(listener);
    assert!(stale_dms.exists());
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: Some("wayland-0"),
            dms_socket: None,
        }),
        None
    );

    let _live_dms = UnixListener::bind(dir.join("dms-200.sock")).expect("bind live DMS socket");
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: Some("wayland-0"),
            dms_socket: None,
        }),
        Some(ActiveDesktop::Dms)
    );

    let _live_dmenu = UnixListener::bind(dir.join("noctalia-dmenu-wayland-0.sock"))
        .expect("bind Noctalia dmenu helper socket");
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: None,
            dms_socket: None,
        }),
        Some(ActiveDesktop::Dms)
    );

    let noctalia_socket = dir.join("noctalia-wayland-1.sock");
    let _live_noctalia = UnixListener::bind(&noctalia_socket).expect("bind Noctalia socket");
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: Some("wayland-0"),
            dms_socket: None,
        }),
        Some(ActiveDesktop::Dms)
    );
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: Some("wayland-1"),
            dms_socket: None,
        }),
        Some(ActiveDesktop::Noctalia(noctalia_socket.clone()))
    );
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "niri",
            runtime_dir: dir,
            wayland_display: None,
            dms_socket: None,
        }),
        Some(ActiveDesktop::Noctalia(noctalia_socket))
    );
    assert_eq!(
        ActiveDesktop::detect(&Session {
            desktop: "KDE",
            runtime_dir: dir,
            wayland_display: Some("wayland-1"),
            dms_socket: None,
        }),
        Some(ActiveDesktop::Kde)
    );
}
