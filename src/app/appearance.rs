//! Reactive theme, typography, motion, and Stylo CSS custom property generation.
use super::task_manager::Tasks;
use crate::appearance::{DesktopAppearance, motion, theme, typography};
use crate::service::task_manager::Scope;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use crate::service::task_manager::{self, Owner as TaskOwner};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use std::cell::Cell;
use std::{cell::RefCell, rc::Rc};
use zgui::canvas::zgui_color::Color;
use zgui::reactive::{
    LocalStorage, Mounted, Owner, ReadSignal, RenderEffect, RwSignal, on_cleanup_local, prelude::*,
};
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
use zgui::reactive::{StoredValue, spawn_local};
use zgui::view::{HostHandle, Stylesheet, current_host};
use zgui_ui_tokens::{ColorScheme, Theme as TokensTheme};

struct WindowSheet {
    host: HostHandle,
    refs: usize,
    scope: Mounted,
    sheet: Stylesheet,
}

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
struct PortalContext {
    tasks: Tasks,
    listener: RefCell<Option<TaskOwner>>,
}

#[derive(Clone)]
pub struct Appearance {
    owner: Owner,
    sheets: Rc<RefCell<Vec<WindowSheet>>>,
    theme: Theme,
    typography: Typography,
    motion: Motion,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    portal: StoredValue<PortalContext, LocalStorage>,
}

impl Appearance {
    pub(super) fn new(owner: Owner, tasks: Tasks, desktop: DesktopAppearance) -> Self {
        let theme = Theme::new(owner.clone(), tasks.scope(), desktop);
        Self {
            owner,
            sheets: Rc::new(RefCell::new(Vec::new())),
            theme,
            typography: Typography::new(),
            motion: Motion::new(),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            portal: StoredValue::new_local(PortalContext {
                tasks,
                listener: RefCell::new(None),
            }),
        }
    }

    /// Subscribe to XDG Desktop Portal appearance updates (reduced motion, color scheme,
    /// accent color, contrast, and icon theme) once on the application reactive root.
    pub fn follow_system(&self) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let _ = self.portal.try_with_value(|ctx| {
            if ctx.listener.borrow().is_some() {
                return;
            }
            let motion = self.motion;
            let theme = self.theme.clone();
            motion.system_changed(theme.desktop.snapshot().reduced_motion);
            self.owner.with(|| {
                let listener = ctx.tasks.scope().named_child("Desktop appearance portal");
                let mut last_seen = crate::appearance::portal::PortalState::default();
                crate::appearance::portal::follow(theme.desktop.clone(), &listener, move |state| {
                    motion.system_changed(state.snapshot.reduced_motion);
                    let appearance_changed = state.appearance_rev != last_seen.appearance_rev;
                    let contrast_changed = state.contrast_rev != last_seen.contrast_rev;
                    #[cfg(feature = "ui")]
                    let icon_theme_changed = state.icon_theme_rev != last_seen.icon_theme_rev;
                    last_seen = state;
                    if contrast_changed {
                        theme.refresh_for_portal(theme::PortalRefresh::Contrast);
                    } else if appearance_changed {
                        theme.refresh_for_portal(theme::PortalRefresh::ColorScheme);
                    }
                    #[cfg(feature = "ui")]
                    if icon_theme_changed && let Some(gds) = crate::app::Gds::try_current() {
                        gds.ui().icon_theme().refresh();
                    }
                });
                *ctx.listener.borrow_mut() = Some(listener);
            });
        });
    }

    /// Desktop session shared with startup and background appearance jobs.
    pub fn desktop(&self) -> &DesktopAppearance {
        &self.theme.desktop
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn typography(&self) -> &Typography {
        &self.typography
    }

    pub fn motion(&self) -> &Motion {
        &self.motion
    }

    /// Active `zgui-ui-tokens` scheme matching the currently resolved theme mode.
    pub fn color_scheme(&self) -> ColorScheme {
        self.theme.mode().color_scheme()
    }

    /// Reactively construct a `zgui-ui-tokens::Theme` synchronized with palette, typography,
    /// corner radius, and motion policy.
    pub fn tokens_theme(&self) -> TokensTheme {
        let policy = self.motion.policy.get();
        self.typography.current.with(|typo| {
            self.theme
                .prepared
                .with(|prepared| prepared.tokens_theme(typo, policy))
        })
    }

    /// Reactively generate the `:root` Stylo CSS sheet containing all `--gds-*` custom properties.
    pub fn gds_stylesheet_css(&self) -> String {
        let policy = self.motion.policy.get();
        self.typography.current.with(|typo| {
            self.theme
                .prepared
                .with(|prepared| prepared.gds_stylesheet_css(typo, policy))
        })
    }

    /// Reactively generate the combined `:root` Stylo CSS sheet for `--zui-*` and `--gds-*`.
    pub fn full_stylesheet_css(&self) -> String {
        let policy = self.motion.policy.get();
        self.typography.current.with(|typo| {
            self.theme
                .prepared
                .with(|prepared| prepared.full_stylesheet_css(typo, policy))
        })
    }

    /// Construct the combined `:root` Stylo CSS sheet without subscribing a reactive observer.
    pub fn full_stylesheet_css_untracked(&self) -> String {
        let policy = self.motion.policy.get_untracked();
        self.typography.current.with_untracked(|typo| {
            self.theme
                .prepared
                .with_untracked(|prepared| prepared.full_stylesheet_css(typo, policy))
        })
    }

    fn track_stylesheet_inputs(&self) {
        self.motion.policy.track();
        self.typography.current.track();
        self.theme.prepared.track();
    }

    /// Install and reactively update `"gds-appearance"` inside the current `zgui` window scope.
    ///
    /// Reference-counted per window [`HostHandle`] with the reactive update effect anchored under
    /// the application's root [`Owner`], so mounting a replacement [`crate::ui::Frame`] before an
    /// outgoing `Frame` unmounts never removes `--gds-*` / `--zui-*` tokens from the active window.
    /// Returns `true` when a window document host is active, or `false` in headless contexts.
    pub fn install_window_sheet(&self) -> bool {
        let Some(host) = current_host() else {
            return false;
        };
        let already_installed = {
            let mut entries = self.sheets.borrow_mut();
            if let Some(entry) = entries.iter_mut().find(|entry| entry.host.ptr_eq(&host)) {
                entry.refs += 1;
                true
            } else {
                false
            }
        };
        if !already_installed {
            let initial_css = self.full_stylesheet_css_untracked();
            let Some(sheet) = Stylesheet::install(theme::APPEARANCE_SHEET, &initial_css) else {
                return false;
            };
            let appearance = self.clone();
            let host_for_effect = host.clone();
            let scope = self.owner.with(Mounted::new);
            scope.with(|| {
                let effect = RenderEffect::new(move |previous: Option<()>| {
                    if previous.is_some() {
                        let css = appearance.full_stylesheet_css();
                        host_for_effect.install_stylesheet(theme::APPEARANCE_SHEET, &css);
                    } else {
                        appearance.track_stylesheet_inputs();
                    }
                });
                on_cleanup_local(move || drop(effect));
            });
            self.sheets.borrow_mut().push(WindowSheet {
                host: host.clone(),
                refs: 1,
                scope,
                sheet,
            });
        }
        let sheets = Rc::clone(&self.sheets);
        let host_for_cleanup = host;
        on_cleanup_local(move || {
            let removed = {
                let mut entries = sheets.borrow_mut();
                if let Some(pos) = entries
                    .iter()
                    .position(|entry| entry.host.ptr_eq(&host_for_cleanup))
                {
                    entries[pos].refs -= 1;
                    if entries[pos].refs == 0 {
                        Some(entries.swap_remove(pos))
                    } else {
                        None
                    }
                } else {
                    None
                }
            };
            if let Some(entry) = removed {
                entry.scope.unmount();
                drop(entry.sheet);
            }
        });
        true
    }
}

#[derive(Clone)]
pub struct Theme {
    desktop: DesktopAppearance,
    owner: Owner,
    scope: Scope,
    prepared: RwSignal<theme::Prepared, LocalStorage>,
    reload: Rc<RefCell<Option<theme::HotReload>>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    portal_refresh_owner: Rc<RefCell<Option<TaskOwner>>>,
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    portal_refresh_gen: Rc<Cell<u64>>,
}

impl Theme {
    fn new(owner: Owner, scope: Scope, desktop: DesktopAppearance) -> Self {
        let initial = theme::Appearance {
            source: theme::Source::Builtin,
            ..Default::default()
        }
        .prepare_for_desktop(&desktop.snapshot(), None)
        .expect("embedded theme is valid");
        Self {
            owner,
            scope,
            desktop,
            prepared: RwSignal::new_local(initial),
            reload: Rc::new(RefCell::new(None)),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            portal_refresh_owner: Rc::new(RefCell::new(None)),
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            portal_refresh_gen: Rc::new(Cell::new(0)),
        }
    }

    pub fn prepared(&self) -> ReadSignal<theme::Prepared, LocalStorage> {
        self.prepared.read_only()
    }

    pub fn mode(&self) -> theme::Mode {
        self.prepared.with(theme::Prepared::mode)
    }

    pub fn contrast(&self) -> theme::Contrast {
        self.prepared.with(theme::Prepared::contrast)
    }

    pub fn mode_untracked(&self) -> theme::Mode {
        self.prepared.with_untracked(theme::Prepared::mode)
    }

    pub fn colors(&self) -> theme::Colors {
        self.prepared.with(theme::Prepared::colors)
    }

    pub fn material(&self) -> theme::Material {
        self.prepared.with(theme::Prepared::material)
    }

    pub fn content_background(&self) -> Color {
        self.material().content_background()
    }

    pub fn sidebar_background(&self) -> Color {
        self.material().sidebar_background()
    }

    pub fn rounded_corners(&self) -> bool {
        self.prepared.with(|p| p.appearance().rounded_corners)
    }

    /// # Errors
    /// Propagates source read and palette validation errors without changing the installed theme.
    pub fn apply(&self, appearance: &theme::Appearance) -> Result<theme::Applied, theme::Error> {
        self.install(appearance.prepare_for_desktop(&self.desktop.snapshot(), None)?)
    }

    /// Applies startup appearance with built-in fallback.
    ///
    /// Missing desktop theme integration degrades quietly and updates `appearance` to the built-in
    /// fallback; an invalid user-selected theme returns a user-facing notice while keeping the
    /// stored preference intact so the user can inspect or repair it.
    ///
    /// # Errors
    /// Returns an error if even the built-in fallback theme cannot be initialized.
    pub fn apply_startup(
        &self,
        appearance: &mut theme::Appearance,
    ) -> Result<Option<String>, theme::Error> {
        let Err(error) = self.apply(appearance) else {
            return Ok(None);
        };
        let unavailable_system =
            appearance.source == theme::Source::System && is_system_unavailable(&error);
        let notice = if unavailable_system {
            tracing::warn!(%error, "system theme unavailable; using built-in theme");
            None
        } else {
            Some(error.to_string())
        };
        let fallback = appearance.builtin_fallback();
        if let Err(fallback_error) = self.apply(&fallback) {
            tracing::error!(error = %fallback_error, "cannot initialize the built-in theme");
            return Err(fallback_error);
        }
        if unavailable_system {
            *appearance = fallback;
        }
        Ok(notice)
    }

    fn cancel_portal_refresh(&self) {
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        {
            self.portal_refresh_gen
                .set(self.portal_refresh_gen.get().wrapping_add(1));
            drop(self.portal_refresh_owner.borrow_mut().take());
        }
    }

    /// # Errors
    /// Reports invalid surface opacity, retaining the current appearance.
    pub fn install(&self, prepared: theme::Prepared) -> Result<theme::Applied, theme::Error> {
        theme::validate_opacity("content_opacity", prepared.appearance().content_opacity)?;
        theme::validate_opacity("sidebar_opacity", prepared.appearance().sidebar_opacity)?;
        self.cancel_portal_refresh();
        install_prepared(self.prepared, prepared)
    }

    /// # Errors
    /// Rejects non-finite opacity and values outside 0..=1.
    pub fn update_opacity(&self, content: f32, sidebar: f32) -> Result<(), theme::Error> {
        theme::validate_opacity("content_opacity", content)?;
        theme::validate_opacity("sidebar_opacity", sidebar)?;
        self.cancel_portal_refresh();
        self.prepared.update(|p| {
            let _ = p.set_opacity(content, sidebar);
        });
        if let Some(reload) = self.reload.borrow().as_ref() {
            reload.sync_opacity(content, sidebar);
        }
        Ok(())
    }

    pub fn update_window_corners(&self, rounded: bool) {
        self.cancel_portal_refresh();
        self.prepared.update(|p| p.set_rounded_corners(rounded));
        if let Some(reload) = self.reload.borrow().as_ref() {
            reload.sync_rounded_corners(rounded);
        }
    }

    pub fn configure_hot_reload(&self, appearance: theme::Appearance) {
        self.cancel_portal_refresh();
        let mut reload = self.reload.borrow_mut();
        match reload.as_ref() {
            Some(reload) => reload.configure(appearance),
            None => {
                let scope = self.scope.named_child("Appearance");
                let prepared_signal = self.prepared;
                *reload = Some(self.owner.with(|| {
                    theme::HotReload::new(
                        appearance,
                        self.desktop.clone(),
                        scope,
                        move |prepared| install_prepared(prepared_signal, prepared).map(|_| ()),
                    )
                }));
            }
        }
    }

    /// Update or start hot-reload source watches for an already-prepared palette without
    /// scheduling a redundant immediate background reload.
    pub fn adopt_hot_reload(&self, prepared: &theme::Prepared) {
        self.cancel_portal_refresh();
        let mut reload = self.reload.borrow_mut();
        match reload.as_ref() {
            Some(reload) => reload.adopt(prepared),
            None => {
                let scope = self.scope.named_child("Appearance");
                let prepared_signal = self.prepared;
                *reload = Some(self.owner.with(|| {
                    theme::HotReload::new_adopted(
                        prepared,
                        self.desktop.clone(),
                        scope,
                        move |next| install_prepared(prepared_signal, next).map(|_| ()),
                    )
                }));
            }
        }
    }

    pub fn refresh(&self) {
        if let Some(reload) = self.reload.borrow().as_ref() {
            reload.refresh();
        }
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub(crate) fn refresh_for_portal(&self, trigger: theme::PortalRefresh) {
        if let Some(reload) = self.reload.borrow().as_ref() {
            reload.refresh_for_portal(trigger);
        } else {
            let appearance = self.prepared.with_untracked(|p| p.appearance().clone());
            if !trigger.affects(&appearance) {
                return;
            }
            let desktop = self.desktop.snapshot();
            let generation = self.portal_refresh_gen.get().wrapping_add(1);
            self.portal_refresh_gen.set(generation);
            let child = self.scope.named_child("Portal appearance refresh");
            let cancel = child.token();
            let task = child.spawn_blocking_named("Prepare portal appearance", move || {
                appearance.prepare_for_desktop(&desktop, Some(&cancel))
            });
            let previous = self.portal_refresh_owner.borrow_mut().replace(child);
            drop(previous);

            let theme = self.clone();
            self.owner.with(move || {
                drop(spawn_local(async move {
                    let result = task.await;
                    if theme.portal_refresh_gen.get() != generation {
                        return;
                    }
                    drop(theme.portal_refresh_owner.borrow_mut().take());
                    match result {
                        Ok(Ok(prepared)) => {
                            if let Err(error) = theme.install(prepared) {
                                tracing::warn!(%error, "portal appearance install failed");
                            }
                        }
                        Ok(Err(theme::Error::Cancelled)) | Err(task_manager::Error::Closed(_)) => {}
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "portal appearance preparation failed");
                        }
                        Err(error) => {
                            tracing::warn!(%error, "portal appearance preparation task failed");
                        }
                    }
                }));
            });
        }
    }
}

fn is_system_unavailable(error: &theme::Error) -> bool {
    match error {
        theme::Error::UnsupportedDesktop | theme::Error::NoUserDirectories => true,
        theme::Error::Read { source, .. } => source.kind() == std::io::ErrorKind::NotFound,
        theme::Error::Json { .. }
        | theme::Error::Ini { .. }
        | theme::Error::Invalid { .. }
        | theme::Error::InvalidOpacity { .. }
        | theme::Error::Cancelled
        | theme::Error::Provider { .. }
        | theme::Error::ProviderRetry { .. } => false,
    }
}

fn install_prepared(
    signal: RwSignal<theme::Prepared, LocalStorage>,
    prepared: theme::Prepared,
) -> Result<theme::Applied, theme::Error> {
    theme::validate_opacity("content_opacity", prepared.appearance().content_opacity)?;
    theme::validate_opacity("sidebar_opacity", prepared.appearance().sidebar_opacity)?;
    let applied = prepared.applied();
    if signal.with_untracked(|current| *current != prepared) {
        signal.set(prepared);
    }
    Ok(applied)
}

#[derive(Clone, Copy)]
pub struct Typography {
    current: RwSignal<typography::Resolved, LocalStorage>,
}

impl Typography {
    fn new() -> Self {
        Self {
            current: RwSignal::new_local(
                typography::Preferences::default()
                    .resolve()
                    .expect("default typography is valid"),
            ),
        }
    }

    pub fn resolved(&self) -> ReadSignal<typography::Resolved, LocalStorage> {
        self.current.read_only()
    }

    pub fn family(&self) -> String {
        self.current.with(|value| value.family.clone())
    }

    pub fn mono_family(&self) -> String {
        self.current.with(|value| value.mono_family.clone())
    }

    pub fn size(&self) -> f32 {
        self.current.with(|value| value.size)
    }

    pub fn size_untracked(&self) -> f32 {
        self.current.with_untracked(|value| value.size)
    }

    pub fn scaled(&self, base: f32) -> f32 {
        base * self.size() / typography::DEFAULT_SIZE
    }

    pub fn scaled_untracked(&self, base: f32) -> f32 {
        base * self.size_untracked() / typography::DEFAULT_SIZE
    }

    pub fn installed_families(&self) -> Vec<String> {
        typography::installed_families()
    }

    /// Install typography that was already resolved off the UI thread.
    pub fn install_resolved(&self, resolved: typography::Resolved) -> typography::Applied {
        let applied = typography::Applied {
            family: resolved.family.clone(),
            unavailable: resolved.unavailable.clone(),
        };
        if self.current.with_untracked(|current| *current != resolved) {
            self.current.set(resolved);
        }
        applied
    }

    /// # Errors
    /// Rejects unsupported text sizes, retaining the last applied typography.
    pub fn apply(
        &self,
        preferences: &typography::Preferences,
    ) -> Result<typography::Applied, typography::Error> {
        let resolved = preferences.resolve()?;
        Ok(self.install_resolved(resolved))
    }

    /// Applies startup typography, falling back to default metrics when stored metrics are out of
    /// range while leaving the stored preference untouched.
    pub fn apply_startup(&self, preferences: &typography::Preferences) -> Option<String> {
        match self.apply(preferences) {
            Ok(applied) => {
                if let Some(unavailable) = applied.unavailable {
                    tracing::warn!(
                        "Font family {unavailable:?} is not installed; using the system font."
                    );
                }
                None
            }
            Err(error) => {
                if let Err(fallback) = self.apply(&typography::Preferences::default()) {
                    tracing::error!(error = %fallback, "cannot initialize the default font");
                }
                Some(error.to_string())
            }
        }
    }
}

#[derive(Clone, Copy)]
pub struct Motion {
    policy: RwSignal<motion::Policy, LocalStorage>,
}

impl Motion {
    fn new() -> Self {
        Self {
            policy: RwSignal::new_local(motion::Policy::default()),
        }
    }

    pub fn enabled(&self) -> bool {
        self.policy.with(|policy| !policy.reduced())
    }

    pub fn reduced(&self) -> bool {
        self.policy.with(|policy| policy.reduced())
    }

    pub fn reduced_untracked(&self) -> bool {
        self.policy.with_untracked(|policy| policy.reduced())
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.policy.update(|policy| policy.enabled = enabled);
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn system_changed(&self, reduced: bool) {
        self.policy.update(|policy| policy.system_reduced = reduced);
    }
}
