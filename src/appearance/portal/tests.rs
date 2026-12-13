use super::*;
use crate::service::task_manager::{self, Scope};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Notify, Semaphore, mpsc};
use zbus::zvariant::Value;

struct Portal {
    reduced_motion: Arc<AtomicU32>,
    color_scheme: Arc<AtomicU32>,
    accent_color: Arc<Mutex<(f64, f64, f64)>>,
    contrast: Arc<AtomicU32>,
    icon_theme: Arc<Mutex<String>>,
    fail_read_all: Arc<AtomicBool>,
    read_all_failed: Arc<Notify>,
    omit_appearance_ns: Arc<AtomicBool>,
}

#[zbus::interface(name = "org.freedesktop.portal.Settings")]
impl Portal {
    fn read_all(&self, namespaces: Vec<String>) -> zbus::fdo::Result<Settings> {
        assert_eq!(
            namespaces,
            [NAMESPACE, GNOME_INTERFACE_NAMESPACE, KDE_ICONS_NAMESPACE]
        );
        if self.fail_read_all.load(Ordering::SeqCst) {
            self.read_all_failed.notify_one();
            return Err(zbus::fdo::Error::Failed(
                "simulated transient portal failure".into(),
            ));
        }
        let accent = *self.accent_color.lock().expect("accent color test state");
        let accent_value = Value::from(accent)
            .try_to_owned()
            .expect("valid DBus struct accent color");
        let icon_theme = self
            .icon_theme
            .lock()
            .expect("icon theme test state")
            .clone();
        let icon_theme_val = Value::from(icon_theme)
            .try_to_owned()
            .expect("valid DBus string icon theme");
        let mut settings = HashMap::from([(
            GNOME_INTERFACE_NAMESPACE.into(),
            HashMap::from([(GNOME_ICON_THEME_KEY.into(), icon_theme_val)]),
        )]);
        if !self.omit_appearance_ns.load(Ordering::SeqCst) {
            settings.insert(
                NAMESPACE.into(),
                HashMap::from([
                    (
                        REDUCED_MOTION_KEY.into(),
                        self.reduced_motion.load(Ordering::SeqCst).into(),
                    ),
                    (
                        COLOR_SCHEME_KEY.into(),
                        self.color_scheme.load(Ordering::SeqCst).into(),
                    ),
                    (ACCENT_COLOR_KEY.into(), accent_value),
                    (
                        CONTRAST_KEY.into(),
                        self.contrast.load(Ordering::SeqCst).into(),
                    ),
                ]),
            );
        }
        Ok(settings)
    }

    #[zbus(signal)]
    async fn setting_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        namespace: &str,
        key: &str,
        value: OwnedValue,
    ) -> zbus::Result<()>;

    #[zbus(signal, name = "SettingChanged")]
    async fn malformed_setting_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        broken_payload: u32,
    ) -> zbus::Result<()>;
}

#[tokio::test]
async fn portal_snapshot_and_live_changes_share_one_subscription() {
    // In-process D-Bus peers exercise the real protocol without a daemon or
    // fork inheriting unrelated file locks from concurrently running tests,
    // and use an isolated Snapshot store so parallel theme tests are never polluted.
    zgui::reactive::install().expect("UI executor");
    let root = zgui::reactive::Mounted::new();
    let scope = Scope::with_handle(tokio::runtime::Handle::current(), false);
    let gds = root.with(|| crate::app::Gds::install(scope.clone()));
    let desktop = gds.appearance().desktop().clone();
    let independent = DesktopAppearance::default();
    let (server_socket, client_socket) = tokio::net::UnixStream::pair().expect("portal sockets");
    let reduced = Arc::new(AtomicU32::new(1));
    let color_scheme = Arc::new(AtomicU32::new(1));
    let accent_color = Arc::new(Mutex::new((0.2, 0.5, 0.9)));
    let contrast = Arc::new(AtomicU32::new(0));
    let icon_theme = Arc::new(Mutex::new("Papirus".to_owned()));
    let fail_read_all = Arc::new(AtomicBool::new(false));
    let read_all_failed = Arc::new(Notify::new());
    let omit_appearance_ns = Arc::new(AtomicBool::new(false));
    let server = zbus::connection::Builder::unix_stream(server_socket)
        .server(zbus::Guid::generate())
        .expect("server guid")
        .p2p()
        .serve_at(
            "/org/freedesktop/portal/desktop",
            Portal {
                reduced_motion: reduced.clone(),
                color_scheme: color_scheme.clone(),
                accent_color: accent_color.clone(),
                contrast: contrast.clone(),
                icon_theme: icon_theme.clone(),
                fail_read_all: fail_read_all.clone(),
                read_all_failed: read_all_failed.clone(),
                omit_appearance_ns: omit_appearance_ns.clone(),
            },
        )
        .expect("portal interface")
        .build();
    let client = zbus::connection::Builder::unix_stream(client_socket)
        .p2p()
        .build();
    let (service, client) = tokio::try_join!(server, client).expect("private portal peers");
    let (sender, mut receiver) = watch::channel(None);
    prime(&desktop, std::future::ready(Ok(client.clone()))).await;
    assert!(desktop.snapshot().primed);
    assert!(desktop.snapshot().reduced_motion);
    assert_eq!(desktop.snapshot().icon_theme(), Some("Papirus"));
    let store_task = desktop.clone();
    // Bring the portal online after seven interrupted connections, advancing each retry
    // explicitly. The gate remains closed on the next disconnect.
    let (retry_tx, mut retries) = mpsc::unbounded_channel();
    let task = scope.spawn_cancellable_named("Test portal listener", async move {
        let interrupted = || Err(zbus::Error::Failure("portal offline".into()));
        let mut connections = std::iter::repeat_with(interrupted)
            .take(7)
            .chain([Ok(client)]);
        let gate = Semaphore::new(7);
        watch_session(
            &sender,
            &store_task,
            || std::future::ready(connections.next().expect("a connection was scheduled")),
            |delay| {
                retry_tx.send(delay).expect("test retry receiver");
                async { gate.acquire().await.expect("test retry permit").forget() }
            },
        )
        .await;
    });

    tokio::time::timeout(Duration::from_secs(5), receiver.changed())
        .await
        .expect("initial portal response deadline")
        .expect("reader alive");
    let delays: Vec<_> = std::iter::from_fn(|| retries.try_recv().ok())
        .map(|delay| delay.as_secs())
        .collect();
    assert_eq!(delays, [1, 2, 4, 8, 16, 30, 30]);
    let mut last_seen = receiver
        .borrow_and_update()
        .clone()
        .expect("initial portal state");
    assert!(last_seen.snapshot.reduced_motion);
    let initial = desktop.snapshot();
    assert!(initial.primed);
    assert_eq!(initial.color_scheme, Some(Mode::Dark));
    assert_eq!(initial.accent_color, Some(Color::srgb(0.2, 0.5, 0.9, 1.0)));
    assert_eq!(initial.contrast, Contrast::Normal);

    let interface = service
        .object_server()
        .interface::<_, Portal>("/org/freedesktop/portal/desktop")
        .await
        .expect("private portal fixture");

    for (
        signal_key,
        next_reduced,
        next_scheme,
        next_accent,
        next_contrast,
        expected_reduced,
        expected_scheme,
        expected_accent,
        expected_contrast,
        expected_contrast_changed,
    ) in [
        (
            COLOR_SCHEME_KEY,
            0,
            2,
            (-1.0, -1.0, -1.0),
            1,
            false,
            Some(Mode::Light),
            None,
            Contrast::More,
            true,
        ),
        (
            CONTRAST_KEY,
            1,
            0,
            (0.8, 0.3, 0.1),
            0,
            true,
            None,
            Some(Color::srgb(0.8, 0.3, 0.1, 1.0)),
            Contrast::Normal,
            true,
        ),
    ] {
        reduced.store(next_reduced, Ordering::SeqCst);
        color_scheme.store(next_scheme, Ordering::SeqCst);
        *accent_color.lock().expect("accent lock") = next_accent;
        contrast.store(next_contrast, Ordering::SeqCst);
        let signal_value: OwnedValue = if signal_key == CONTRAST_KEY {
            next_contrast.into()
        } else {
            next_scheme.into()
        };
        Portal::setting_changed(
            interface.signal_emitter(),
            NAMESPACE,
            signal_key,
            signal_value,
        )
        .await
        .expect("private portal signal");

        tokio::time::timeout(Duration::from_secs(5), receiver.changed())
            .await
            .expect("portal update deadline")
            .expect("reader alive");
        let state = receiver.borrow_and_update().clone().expect("portal update");
        assert_eq!(state.snapshot.reduced_motion, expected_reduced);
        assert_ne!(state.appearance_rev, last_seen.appearance_rev);
        assert_eq!(
            state.contrast_rev != last_seen.contrast_rev,
            expected_contrast_changed
        );
        last_seen = state;
        let current = desktop.snapshot();
        assert_eq!(current.color_scheme, expected_scheme);
        assert_eq!(current.accent_color, expected_accent);
        assert_eq!(current.contrast, expected_contrast);
    }

    // Emit two back-to-back updates (appearance + icon theme) BEFORE reading the receiver:
    // level-triggered revision counters must preserve BOTH changes without coalescing either away.
    color_scheme.store(2, Ordering::SeqCst);
    Portal::setting_changed(
        interface.signal_emitter(),
        NAMESPACE,
        COLOR_SCHEME_KEY,
        2_u32.into(),
    )
    .await
    .expect("appearance signal");
    *icon_theme.lock().expect("icon theme lock") = "Papirus-Dark".to_owned();
    Portal::setting_changed(
        interface.signal_emitter(),
        GNOME_INTERFACE_NAMESPACE,
        GNOME_ICON_THEME_KEY,
        Value::from("Papirus-Dark")
            .try_to_owned()
            .expect("valid DBus icon theme signal value"),
    )
    .await
    .expect("icon theme signal");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        tokio::time::timeout_at(deadline, receiver.changed())
            .await
            .expect("coalesced portal update deadline")
            .expect("reader alive");
        let state = receiver.borrow_and_update().clone().expect("portal state");
        if state.snapshot.icon_theme.as_deref() == Some("Papirus-Dark") {
            assert_ne!(
                state.appearance_rev, last_seen.appearance_rev,
                "appearance revision must survive coalescing with subsequent icon theme signal"
            );
            assert_ne!(
                state.icon_theme_rev, last_seen.icon_theme_rev,
                "icon theme revision must advance"
            );
            last_seen = state;
            break;
        }
    }

    // Malformed SettingChanged signal and transient ReadAll failure must not kill the listener,
    // and omitting org.freedesktop.appearance in ReadAll must preserve the last good appearance.
    Portal::malformed_setting_changed(interface.signal_emitter(), 42)
        .await
        .expect("malformed signal");

    fail_read_all.store(true, Ordering::SeqCst);
    Portal::setting_changed(
        interface.signal_emitter(),
        NAMESPACE,
        COLOR_SCHEME_KEY,
        1_u32.into(),
    )
    .await
    .expect("transient failing signal");
    tokio::time::timeout(Duration::from_secs(5), read_all_failed.notified())
        .await
        .expect("transient ReadAll failure should be observed");
    assert_eq!(desktop.snapshot().color_scheme, Some(Mode::Light));

    fail_read_all.store(false, Ordering::SeqCst);
    omit_appearance_ns.store(true, Ordering::SeqCst);
    *icon_theme.lock().expect("icon theme lock") = "Breeze".to_owned();
    Portal::setting_changed(
        interface.signal_emitter(),
        GNOME_INTERFACE_NAMESPACE,
        GNOME_ICON_THEME_KEY,
        Value::from("Breeze")
            .try_to_owned()
            .expect("valid DBus string"),
    )
    .await
    .expect("recovery signal");

    tokio::time::timeout(Duration::from_secs(5), receiver.changed())
        .await
        .expect("recovery update deadline")
        .expect("reader alive");
    let recovered = receiver
        .borrow_and_update()
        .clone()
        .expect("recovered state");
    assert_ne!(recovered.icon_theme_rev, last_seen.icon_theme_rev);
    assert_eq!(recovered.snapshot.icon_theme.as_deref(), Some("Breeze"));
    assert_eq!(
        recovered.snapshot.color_scheme,
        Some(Mode::Light),
        "partial ReadAll omitting appearance namespace must preserve last good color scheme"
    );

    // Captured desktop inputs can drive a worker without a UI root. A second session
    // sees neither this portal's primed values nor its later updates.
    let worker = desktop.clone();
    let prepared = tokio::task::spawn_blocking(move || {
        let snapshot = worker.snapshot();
        assert_eq!(snapshot.icon_theme(), Some("Breeze"));
        crate::appearance::theme::Appearance::default()
            .builtin_fallback()
            .prepare_for_desktop(&snapshot, None)
            .expect("worker palette")
    })
    .await
    .expect("worker task");
    assert_eq!(prepared.mode(), Mode::Light);
    assert_eq!(prepared.contrast(), recovered.snapshot.contrast);
    // A standalone root can follow portal updates without configuring file-based hot reload.
    struct AsyncFrameWaker(Arc<Notify>);
    impl zgui::reactive::FrameWaker for AsyncFrameWaker {
        fn wake(&self) {
            self.0.notify_one();
        }
    }
    let frame_wake = Arc::new(Notify::new());
    zgui::reactive::set_frame_waker(Arc::new(AsyncFrameWaker(frame_wake.clone())));
    let theme = gds.appearance().theme();
    assert_eq!(theme.mode_untracked(), Mode::Dark);
    theme.refresh_for_portal(crate::appearance::theme::PortalRefresh::ColorScheme);
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let notified = frame_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let outcome = zgui::reactive::flush();
            if theme.mode_untracked() == prepared.mode() {
                break;
            }
            if outcome.needs_another_frame {
                tokio::task::yield_now().await;
                continue;
            }
            notified.await;
        }
    })
    .await
    .expect("standalone theme adopts the latest desktop mode");
    root.with(|| {
        let prefs = crate::appearance::theme::Appearance::default().builtin_fallback();
        let ui = gds
            .appearance()
            .theme()
            .apply(&prefs)
            .expect("root palette");
        assert_eq!(ui.mode, prepared.mode());
        assert_eq!(gds.appearance().theme().contrast(), prepared.contrast());
        assert_eq!(
            prefs
                .prepare(Mode::Light)
                .expect("UI compatibility API")
                .contrast(),
            prepared.contrast()
        );
    });
    assert_eq!(independent.snapshot(), Snapshot::default());

    drop(interface);
    drop(service);
    tokio::time::timeout(Duration::from_secs(5), retries.recv())
        .await
        .expect("retry after the live connection closes")
        .expect("listener scheduled another attempt");
    scope.cancel();
    let exit = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("cancellation interrupts a blocked retry");
    assert!(matches!(exit, Err(task_manager::Error::Closed(_))));
    root.unmount();
}

#[test]
fn process_snapshot_is_available_before_mount_and_isolated_from_embedded_roots() {
    use crate::app::{Gds, ProcessResources};
    use zgui::reactive::{Mounted, install};

    install().expect("UI executor");
    let process = ProcessResources::new(
        false,
        #[cfg(feature = "logs")]
        None,
    )
    .expect("process services");
    let snapshot = Snapshot {
        color_scheme: Some(Mode::Light),
        contrast: Contrast::More,
        reduced_motion: true,
        primed: true,
        ..Default::default()
    };
    *process.desktop_appearance.write() = snapshot.clone();

    let isolated = Mounted::new();
    let scope = process.supervisor.scope().named_child("Embedded root");
    isolated.with(|| {
        let app = Gds::install((*scope).clone());
        assert_eq!(app.appearance().desktop().snapshot(), Snapshot::default());
    });
    isolated.unmount();

    let root = Mounted::new();
    root.with(|| {
        let app = process.install_gds();
        assert_eq!(app.appearance().desktop().snapshot(), snapshot);
        assert_eq!(app.appearance().theme().mode_untracked(), Mode::Light);
    });
    root.unmount();
    process.supervisor.shutdown();
}

#[test]
fn repeated_follow_from_transient_owners_keeps_one_root_subscription() {
    use crate::app::Gds;
    use zgui::reactive::{Mounted, install};

    install().expect("UI runtime");
    // Drive this executor only after unmount so the test never contacts the host portal.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("Tokio runtime");
    let scope = Scope::with_runtime(&runtime, true);
    let root = Mounted::new();
    let appearance = root.with(|| {
        let gds = Gds::install(scope.clone());
        gds.appearance().desktop().write().reduced_motion = true;
        gds.appearance().clone()
    });
    let child = root.with(Mounted::new);
    child.with(|| appearance.follow_system());
    assert!(
        appearance.motion().reduced_untracked(),
        "follow applies primed motion before connecting"
    );
    child.unmount();
    root.with(|| appearance.follow_system());

    let active = scope.snapshot().tasks;
    let mut subscriptions = active
        .iter()
        .filter(|task| task.name == "Watch appearance portal");
    assert!(
        !subscriptions
            .next()
            .expect("listener belongs to the root")
            .cancelling
    );
    assert!(subscriptions.next().is_none());
    root.unmount();
    runtime.block_on(scope.shutdown());
    assert!(scope.snapshot().tasks.is_empty());
}
