//! Shared XDG Settings Portal snapshot and change stream.
use super::mode::{Contrast, Mode};
use futures_lite::StreamExt as _;
use std::{
    cell::Cell,
    collections::HashMap,
    sync::{OnceLock, RwLock},
    time::Duration,
};
use tokio::sync::watch;
use zbus::zvariant::OwnedValue;
use zgui::canvas::zgui_color::Color;

#[cfg(test)]
mod tests;

const NAMESPACE: &str = "org.freedesktop.appearance";
const GNOME_INTERFACE_NAMESPACE: &str = "org.gnome.desktop.interface";
const KDE_ICONS_NAMESPACE: &str = "org.kde.kdeglobals.Icons";
const REDUCED_MOTION_KEY: &str = "reduced-motion";
const COLOR_SCHEME_KEY: &str = "color-scheme";
const ACCENT_COLOR_KEY: &str = "accent-color";
const CONTRAST_KEY: &str = "contrast";
const GNOME_ICON_THEME_KEY: &str = "icon-theme";
const KDE_ICON_THEME_KEY: &str = "Theme";
const PRIME_TIMEOUT: Duration = Duration::from_millis(300);
const MAX_RECONNECT_ATTEMPTS: u32 = 3;
const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_secs(1);

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

#[derive(Debug, thiserror::Error)]
enum ListenerError {
    #[error("portal D-Bus error: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("appearance portal SettingChanged signal stream closed unexpectedly")]
    StreamClosed,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    pub color_scheme: Option<Mode>,
    pub accent_color: Option<Color>,
    pub contrast: Contrast,
    pub icon_theme: Option<String>,
    pub primed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct State {
    reduced_motion: bool,
    appearance: Snapshot,
}

/// Level-triggered portal state published across the watch channel so coalesced
/// updates never drop intermediate appearance, contrast, or icon-theme changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalState {
    pub(crate) reduced_motion: bool,
    pub(crate) snapshot: Snapshot,
    pub(crate) appearance_rev: u64,
    pub(crate) contrast_rev: u64,
    pub(crate) icon_theme_rev: u64,
}

static APPEARANCE: OnceLock<RwLock<Snapshot>> = OnceLock::new();

fn appearance_lock() -> &'static RwLock<Snapshot> {
    APPEARANCE.get_or_init(|| RwLock::new(Snapshot::default()))
}

pub(crate) fn snapshot() -> Snapshot {
    appearance_lock()
        .read()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SnapshotChanges {
    appearance: bool,
    contrast: bool,
    icon_theme: bool,
}

fn update_appearance(next: Snapshot) -> SnapshotChanges {
    update_appearance_in(appearance_lock(), next)
}

fn update_appearance_in(store: &RwLock<Snapshot>, next: Snapshot) -> SnapshotChanges {
    let mut guard = store
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let changes = if guard.primed {
        SnapshotChanges {
            appearance: guard.color_scheme != next.color_scheme
                || guard.accent_color != next.accent_color,
            contrast: guard.contrast != next.contrast,
            icon_theme: guard.icon_theme != next.icon_theme,
        }
    } else {
        SnapshotChanges {
            appearance: next.color_scheme.is_some() || next.accent_color.is_some(),
            contrast: next.contrast.is_more(),
            icon_theme: next.icon_theme.is_some(),
        }
    };
    *guard = next;
    changes
}

/// Prime the initial portal appearance snapshot before synchronous GNOME theme resolution.
pub(crate) async fn prime() {
    if snapshot().primed {
        return;
    }
    let previous = State {
        reduced_motion: false,
        appearance: snapshot(),
    };
    let result = tokio::time::timeout(PRIME_TIMEOUT, async {
        let connection = zbus::Connection::session().await?;
        let proxy = portal_proxy(&connection).await?;
        read(&proxy, &previous).await
    })
    .await;
    match result {
        Ok(Ok(state)) => {
            let _ = update_appearance(state.appearance);
        }
        Ok(Err(error)) => {
            tracing::debug!(%error, "appearance portal unavailable during startup prime");
        }
        Err(_) => {
            tracing::debug!("appearance portal prime timed out; continuing with defaults");
        }
    }
}

thread_local! {
    static FOLLOWING: Cell<Option<u64>> = const { Cell::new(None) };
    static NEXT_FOLLOW_TOKEN: Cell<u64> = const { Cell::new(1) };
}

pub(crate) fn follow(
    scope: crate::service::task_manager::Scope,
    mut on_update: impl FnMut(PortalState) + 'static,
    on_stopped: impl FnOnce() + 'static,
) {
    let Some(token) = FOLLOWING.with(|following| {
        if following.get().is_some() {
            return None;
        }
        let token = NEXT_FOLLOW_TOKEN.with(|next| {
            let id = next.get();
            next.set(id.wrapping_add(1).max(1));
            id
        });
        following.set(Some(token));
        Some(token)
    }) else {
        return;
    };
    let release = move || {
        FOLLOWING.with(|following| {
            if following.get() == Some(token) {
                following.set(None);
            }
        });
    };
    zgui::reactive::on_cleanup_local(release);
    let (sender, mut receiver) = watch::channel(None);
    let cancel = scope.token();
    drop(scope.spawn_named("Watch appearance portal", async move {
        let mut current = PortalState {
            snapshot: snapshot(),
            ..PortalState::default()
        };
        let mut failures: u32 = 0;
        loop {
            let started = std::time::Instant::now();
            let result = tokio::select! {
                _ = cancel.cancelled() => return,
                result = listen(&sender, &mut current) => result,
            };
            let Err(error) = result else {
                return;
            };
            if started.elapsed() >= Duration::from_secs(30) {
                failures = 0;
            }
            failures = failures.saturating_add(1);
            if failures > MAX_RECONNECT_ATTEMPTS {
                tracing::warn!(
                    %error,
                    attempts = failures,
                    "appearance portal listener stopped permanently; keeping the last system preference"
                );
                return;
            }
            let backoff = INITIAL_RECONNECT_BACKOFF.saturating_mul(1_u32 << (failures - 1));
            tracing::warn!(
                %error,
                attempt = failures,
                retry_secs = backoff.as_secs(),
                "appearance portal listener interrupted; retrying"
            );
            tokio::select! {
                _ = cancel.cancelled() => return,
                _ = tokio::time::sleep(backoff) => {}
            }
        }
    }));
    drop(zgui::reactive::spawn_local(async move {
        while receiver.changed().await.is_ok() {
            let state = receiver.borrow_and_update().clone();
            if let Some(state) = state {
                on_update(state);
            }
        }
        release();
        on_stopped();
    }));
}

async fn portal_proxy(connection: &zbus::Connection) -> zbus::Result<zbus::Proxy<'_>> {
    zbus::Proxy::new(
        connection,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )
    .await
}

async fn listen(
    sender: &watch::Sender<Option<PortalState>>,
    current: &mut PortalState,
) -> Result<(), ListenerError> {
    let connection = zbus::Connection::session().await?;
    listen_on(connection, sender, current, appearance_lock()).await
}

async fn listen_on(
    connection: zbus::Connection,
    sender: &watch::Sender<Option<PortalState>>,
    current: &mut PortalState,
    store: &RwLock<Snapshot>,
) -> Result<(), ListenerError> {
    let proxy = portal_proxy(&connection).await?;
    // Subscribe first so a change during the initial read is not lost. ReadAll
    // is available in v1 and avoids the legacy Read method's nested variants.
    let mut changes = proxy.receive_signal("SettingChanged").await?;
    publish(&proxy, sender, current, store).await?;
    while let Some(message) = changes.next().await {
        let (namespace, key, _value): (String, String, OwnedValue) =
            match message.body().deserialize() {
                Ok(fields) => fields,
                Err(error) => {
                    tracing::warn!(
                        %error,
                        "ignoring malformed appearance portal SettingChanged signal"
                    );
                    continue;
                }
            };
        let relevant = (namespace == NAMESPACE
            && matches!(
                key.as_str(),
                REDUCED_MOTION_KEY | COLOR_SCHEME_KEY | ACCENT_COLOR_KEY | CONTRAST_KEY
            ))
            || (namespace == GNOME_INTERFACE_NAMESPACE && key == GNOME_ICON_THEME_KEY)
            || (namespace == KDE_ICONS_NAMESPACE && key == KDE_ICON_THEME_KEY);
        if relevant {
            // Read the current values rather than replay a possibly queued signal
            // from before the initial snapshot. This is event-driven, not polling.
            if let Err(error) = publish(&proxy, sender, current, store).await {
                tracing::warn!(
                    %error,
                    namespace,
                    key,
                    "transient appearance portal ReadAll failure; preserving last good snapshot"
                );
            }
        }
    }
    Err(ListenerError::StreamClosed)
}

async fn publish(
    proxy: &zbus::Proxy<'_>,
    sender: &watch::Sender<Option<PortalState>>,
    current: &mut PortalState,
    store: &RwLock<Snapshot>,
) -> zbus::Result<()> {
    let previous = State {
        reduced_motion: current.reduced_motion,
        appearance: current.snapshot.clone(),
    };
    let next = read(proxy, &previous).await?;
    let changes = update_appearance_in(store, next.appearance.clone());
    current.reduced_motion = next.reduced_motion;
    current.snapshot = next.appearance;
    if changes.appearance {
        current.appearance_rev = current.appearance_rev.wrapping_add(1);
    }
    if changes.contrast {
        current.contrast_rev = current.contrast_rev.wrapping_add(1);
    }
    if changes.icon_theme {
        current.icon_theme_rev = current.icon_theme_rev.wrapping_add(1);
    }
    sender.send_replace(Some(current.clone()));
    Ok(())
}

async fn read(proxy: &zbus::Proxy<'_>, previous: &State) -> zbus::Result<State> {
    let settings: Settings = proxy
        .call(
            "ReadAll",
            &(vec![
                NAMESPACE,
                GNOME_INTERFACE_NAMESPACE,
                KDE_ICONS_NAMESPACE,
            ],),
        )
        .await?;
    Ok(parse_settings(&settings, previous))
}

fn parse_settings(settings: &Settings, previous: &State) -> State {
    let icon_theme = if settings.contains_key(GNOME_INTERFACE_NAMESPACE)
        || settings.contains_key(KDE_ICONS_NAMESPACE)
    {
        parse_icon_theme(settings)
    } else {
        previous.appearance.icon_theme.clone()
    };
    let Some(namespace) = settings.get(NAMESPACE) else {
        return State {
            reduced_motion: previous.reduced_motion,
            appearance: Snapshot {
                color_scheme: previous.appearance.color_scheme,
                accent_color: previous.appearance.accent_color,
                contrast: previous.appearance.contrast,
                icon_theme,
                primed: true,
            },
        };
    };
    let reduced_motion = namespace
        .get(REDUCED_MOTION_KEY)
        .and_then(|value| u32::try_from(value).ok())
        == Some(1);
    let color_scheme = namespace
        .get(COLOR_SCHEME_KEY)
        .and_then(|value| u32::try_from(value).ok())
        .and_then(|value| match value {
            1 => Some(Mode::Dark),
            2 => Some(Mode::Light),
            _ => None,
        });
    let accent_color = namespace.get(ACCENT_COLOR_KEY).and_then(parse_accent_color);
    let contrast = if namespace
        .get(CONTRAST_KEY)
        .and_then(|value| u32::try_from(value).ok())
        == Some(1)
    {
        Contrast::More
    } else {
        Contrast::Normal
    };
    State {
        reduced_motion,
        appearance: Snapshot {
            color_scheme,
            accent_color,
            contrast,
            icon_theme,
            primed: true,
        },
    }
}

fn parse_icon_theme(settings: &Settings) -> Option<String> {
    let gnome = settings
        .get(GNOME_INTERFACE_NAMESPACE)
        .and_then(|ns| ns.get(GNOME_ICON_THEME_KEY))
        .and_then(|value| <&str>::try_from(value).ok())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let kde = settings
        .get(KDE_ICONS_NAMESPACE)
        .and_then(|ns| ns.get(KDE_ICON_THEME_KEY))
        .and_then(|value| <&str>::try_from(value).ok())
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_owned);
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    if desktop
        .split(':')
        .any(|item| item.eq_ignore_ascii_case("KDE"))
    {
        kde.or(gnome)
    } else {
        gnome.or(kde)
    }
}

fn parse_accent_color(value: &OwnedValue) -> Option<Color> {
    let cloned = value.try_clone().ok()?;
    let (r, g, b) = <(f64, f64, f64)>::try_from(cloned).ok()?;
    if [r, g, b]
        .iter()
        .all(|channel| channel.is_finite() && (0.0..=1.0).contains(channel))
    {
        Some(Color::srgb(r as f32, g as f32, b as f32, 1.0))
    } else {
        None
    }
}
