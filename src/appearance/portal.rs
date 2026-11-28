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

type Settings = HashMap<String, HashMap<String, OwnedValue>>;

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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Update {
    pub(crate) reduced_motion: bool,
    pub(crate) appearance_changed: bool,
    pub(crate) contrast_changed: bool,
    pub(crate) icon_theme_changed: bool,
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

fn update_appearance(next: Snapshot) -> (bool, bool, bool) {
    let mut guard = appearance_lock()
        .write()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (appearance_changed, contrast_changed, icon_theme_changed) = if guard.primed {
        (
            guard.color_scheme != next.color_scheme || guard.accent_color != next.accent_color,
            guard.contrast != next.contrast,
            guard.icon_theme != next.icon_theme,
        )
    } else {
        (
            next.color_scheme.is_some() || next.accent_color.is_some(),
            next.contrast.is_more(),
            next.icon_theme.is_some(),
        )
    };
    *guard = next;
    (appearance_changed, contrast_changed, icon_theme_changed)
}

/// Prime the initial portal appearance snapshot before synchronous GNOME theme resolution.
pub(crate) async fn prime() {
    if snapshot().primed {
        return;
    }
    let result = tokio::time::timeout(PRIME_TIMEOUT, async {
        let connection = zbus::Connection::session().await?;
        let proxy = portal_proxy(&connection).await?;
        read(&proxy).await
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
    static FOLLOWING: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn follow(
    scope: crate::service::task_manager::Scope,
    on_update: impl Fn(Update) + 'static,
) {
    if FOLLOWING.with(|following| following.replace(true)) {
        return;
    }
    zgui::reactive::on_cleanup_local(|| FOLLOWING.with(|following| following.set(false)));
    let (sender, receiver) = watch::channel(None);
    let cancel = scope.token();
    drop(scope.spawn_named("Watch appearance portal", async move {
        let result = tokio::select! {
            _ = cancel.cancelled() => return,
            result = listen(sender) => result,
        };
        if let Err(error) = result {
            tracing::warn!(%error, "appearance portal unavailable; keeping the last system preference");
        }
    }));
    drop(zgui::tokio::spawn_watch(receiver, move |update| {
        if let Some(update) = update {
            on_update(update);
        }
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

async fn listen(sender: watch::Sender<Option<Update>>) -> zbus::Result<()> {
    let connection = zbus::Connection::session().await?;
    listen_on(connection, sender).await
}

async fn listen_on(
    connection: zbus::Connection,
    sender: watch::Sender<Option<Update>>,
) -> zbus::Result<()> {
    let proxy = portal_proxy(&connection).await?;
    // Subscribe first so a change during the initial read is not lost. ReadAll
    // is available in v1 and avoids the legacy Read method's nested variants.
    let mut changes = proxy.receive_signal("SettingChanged").await?;
    publish(&proxy, &sender).await?;
    while let Some(message) = changes.next().await {
        let (namespace, key, _value): (String, String, OwnedValue) =
            message.body().deserialize()?;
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
            publish(&proxy, &sender).await?;
        }
    }
    Ok(())
}

async fn publish(
    proxy: &zbus::Proxy<'_>,
    sender: &watch::Sender<Option<Update>>,
) -> zbus::Result<()> {
    let state = read(proxy).await?;
    let (appearance_changed, contrast_changed, icon_theme_changed) =
        update_appearance(state.appearance);
    sender.send_replace(Some(Update {
        reduced_motion: state.reduced_motion,
        appearance_changed,
        contrast_changed,
        icon_theme_changed,
    }));
    Ok(())
}

async fn read(proxy: &zbus::Proxy<'_>) -> zbus::Result<State> {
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
    Ok(parse_settings(&settings))
}

fn parse_settings(settings: &Settings) -> State {
    let icon_theme = parse_icon_theme(settings);
    let Some(namespace) = settings.get(NAMESPACE) else {
        return State {
            reduced_motion: false,
            appearance: Snapshot {
                color_scheme: None,
                accent_color: None,
                contrast: Contrast::Normal,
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
