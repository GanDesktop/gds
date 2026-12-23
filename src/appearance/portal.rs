//! Shared XDG Settings Portal snapshot and change stream.
use super::{
    DesktopAppearance, DesktopSnapshot as Snapshot,
    mode::{Contrast, Mode},
};
use ashpd::desktop::settings::{
    ACCENT_COLOR_SCHEME_KEY as ACCENT_COLOR_KEY, APPEARANCE_NAMESPACE as NAMESPACE,
    COLOR_SCHEME_KEY, CONTRAST_KEY, ColorScheme, Contrast as PortalContrast, Namespace,
    REDUCED_MOTION_KEY, ReducedMotion, Settings as SettingsProxy,
};
use futures_lite::StreamExt as _;
use std::{collections::HashMap, time::Duration};
use tokio::sync::watch;
use zbus::zvariant::OwnedValue;
use zgui::canvas::zgui_color::Color;

#[cfg(test)]
mod tests;

const GNOME_INTERFACE_NAMESPACE: &str = "org.gnome.desktop.interface";
const KDE_ICONS_NAMESPACE: &str = "org.kde.kdeglobals.Icons";
const GNOME_ICON_THEME_KEY: &str = "icon-theme";
const KDE_ICON_THEME_KEY: &str = "Theme";
const PRIME_TIMEOUT: Duration = Duration::from_millis(300);
const INITIAL_RECONNECT_BACKOFF: Duration = Duration::from_secs(1);
const MAX_RECONNECT_BACKOFF: Duration = Duration::from_secs(30);

type Settings = HashMap<String, Namespace>;

#[derive(Debug, thiserror::Error)]
enum ListenerError {
    #[error("portal D-Bus error: {0}")]
    Dbus(#[from] zbus::Error),
    #[error("settings portal error: {0}")]
    Portal(#[from] ashpd::Error),
    #[error("appearance portal SettingChanged signal stream closed unexpectedly")]
    StreamClosed,
}

/// Level-triggered portal state published across the watch channel so coalesced
/// updates never drop intermediate appearance, contrast, or icon-theme changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PortalState {
    pub(crate) snapshot: Snapshot,
    pub(crate) appearance_rev: u64,
    pub(crate) contrast_rev: u64,
    pub(crate) icon_theme_rev: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SnapshotChanges {
    appearance: bool,
    contrast: bool,
    icon_theme: bool,
}

fn snapshot_changes(previous: &Snapshot, next: &Snapshot) -> SnapshotChanges {
    if previous.primed {
        SnapshotChanges {
            appearance: previous.color_scheme != next.color_scheme
                || previous.accent_color != next.accent_color,
            contrast: previous.contrast != next.contrast,
            icon_theme: previous.icon_theme != next.icon_theme,
        }
    } else {
        SnapshotChanges {
            appearance: next.color_scheme.is_some() || next.accent_color.is_some(),
            contrast: next.contrast.is_more(),
            icon_theme: next.icon_theme.is_some(),
        }
    }
}

/// Prime the initial portal appearance snapshot before synchronous GNOME theme resolution.
pub(crate) async fn prime(
    desktop: &DesktopAppearance,
    connect: impl Future<Output = zbus::Result<zbus::Connection>>,
) {
    if desktop.snapshot().primed {
        return;
    }
    let result = tokio::time::timeout(PRIME_TIMEOUT, async {
        let connection = connect.await.map_err(ListenerError::from)?;
        let proxy = SettingsProxy::with_connection(connection).await?;
        read(&proxy).await.map_err(ListenerError::from)
    })
    .await;
    match result {
        Ok(Ok(settings)) => {
            // A listener might already have published a newer read.
            let mut current = desktop.write();
            if !current.primed {
                *current = parse_settings(&settings, &current);
            }
        }
        Ok(Err(error)) => {
            tracing::debug!(%error, "appearance portal unavailable during startup prime");
        }
        Err(_) => {
            tracing::debug!("appearance portal prime timed out; continuing with defaults");
        }
    }
}

pub(crate) fn follow(
    desktop: DesktopAppearance,
    scope: &crate::service::task_manager::Scope,
    mut on_update: impl FnMut(PortalState) + 'static,
) {
    let (sender, mut receiver) = watch::channel(None);
    drop(
        scope.spawn_cancellable_named("Watch appearance portal", async move {
            watch_session(
                &sender,
                &desktop,
                zbus::Connection::session,
                tokio::time::sleep,
            )
            .await;
        }),
    );
    drop(zgui::reactive::spawn_local(async move {
        while receiver.changed().await.is_ok() {
            let state = receiver.borrow_and_update().clone();
            if let Some(state) = state {
                on_update(state);
            }
        }
    }));
}

async fn watch_session<Connect, Wait>(
    sender: &watch::Sender<Option<PortalState>>,
    desktop: &DesktopAppearance,
    mut connect: impl FnMut() -> Connect,
    mut wait: impl FnMut(Duration) -> Wait,
) where
    Connect: Future<Output = zbus::Result<zbus::Connection>>,
    Wait: Future<Output = ()>,
{
    let mut current = PortalState {
        snapshot: desktop.snapshot(),
        ..PortalState::default()
    };
    let mut delay = INITIAL_RECONNECT_BACKOFF;
    loop {
        let started = tokio::time::Instant::now();
        let result = match connect().await {
            Ok(connection) => listen_on(connection, sender, &mut current, desktop).await,
            Err(error) => Err(ListenerError::Dbus(error)),
        };
        let Err(error) = result else { return };
        if started.elapsed() >= MAX_RECONNECT_BACKOFF {
            delay = INITIAL_RECONNECT_BACKOFF;
        }
        tracing::warn!(%error, retry_secs = delay.as_secs(), "appearance portal listener interrupted; retrying");
        wait(delay).await;
        delay = delay.saturating_mul(2).min(MAX_RECONNECT_BACKOFF);
    }
}

async fn listen_on(
    connection: zbus::Connection,
    sender: &watch::Sender<Option<PortalState>>,
    current: &mut PortalState,
    desktop: &DesktopAppearance,
) -> Result<(), ListenerError> {
    let proxy = SettingsProxy::with_connection(connection).await?;
    // Subscribe first so a change during the initial read is not lost. ReadAll
    // is available in v1 and avoids the legacy Read method's nested variants.
    let mut changes = proxy.receive_setting_changed().await?;
    publish(&proxy, sender, current, desktop).await?;
    while let Some(setting) = changes.next().await {
        let namespace = setting.namespace();
        let key = setting.key();
        let relevant = (namespace == NAMESPACE
            && matches!(
                key,
                REDUCED_MOTION_KEY | COLOR_SCHEME_KEY | ACCENT_COLOR_KEY | CONTRAST_KEY
            ))
            || (namespace == GNOME_INTERFACE_NAMESPACE && key == GNOME_ICON_THEME_KEY)
            || (namespace == KDE_ICONS_NAMESPACE && key == KDE_ICON_THEME_KEY);
        if relevant {
            // Read the current values rather than replay a possibly queued signal
            // from before the initial snapshot. This is event-driven, not polling.
            if let Err(error) = publish(&proxy, sender, current, desktop).await {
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
    proxy: &SettingsProxy,
    sender: &watch::Sender<Option<PortalState>>,
    current: &mut PortalState,
    desktop: &DesktopAppearance,
) -> Result<(), ashpd::Error> {
    let settings = read(proxy).await?;
    let next = {
        let mut stored = desktop.write();
        let next = parse_settings(&settings, &stored);
        *stored = next.clone();
        next
    };
    let changes = snapshot_changes(&current.snapshot, &next);
    current.snapshot = next;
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

async fn read(proxy: &SettingsProxy) -> Result<Settings, ashpd::Error> {
    proxy
        .read_all(&[NAMESPACE, GNOME_INTERFACE_NAMESPACE, KDE_ICONS_NAMESPACE])
        .await
}

fn parse_settings(settings: &Settings, previous: &Snapshot) -> Snapshot {
    let icon_theme = if settings.contains_key(GNOME_INTERFACE_NAMESPACE)
        || settings.contains_key(KDE_ICONS_NAMESPACE)
    {
        parse_icon_theme(settings)
    } else {
        previous.icon_theme.clone()
    };
    let Some(namespace) = settings.get(NAMESPACE) else {
        return Snapshot {
            icon_theme,
            primed: true,
            ..previous.clone()
        };
    };
    let reduced_motion = namespace
        .get(REDUCED_MOTION_KEY)
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| ReducedMotion::try_from(value).ok())
        == Some(ReducedMotion::ReducedMotion);
    let color_scheme = namespace
        .get(COLOR_SCHEME_KEY)
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| ColorScheme::try_from(value).ok())
        .and_then(|scheme| match scheme {
            ColorScheme::PreferDark => Some(Mode::Dark),
            ColorScheme::PreferLight => Some(Mode::Light),
            ColorScheme::NoPreference => None,
        });
    let accent_color = namespace.get(ACCENT_COLOR_KEY).and_then(parse_accent_color);
    let contrast = if namespace
        .get(CONTRAST_KEY)
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| PortalContrast::try_from(value).ok())
        == Some(PortalContrast::High)
    {
        Contrast::More
    } else {
        Contrast::Normal
    };
    Snapshot {
        reduced_motion,
        color_scheme,
        accent_color,
        contrast,
        icon_theme,
        primed: true,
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
