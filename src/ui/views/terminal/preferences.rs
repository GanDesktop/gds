use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use zgui::prelude::*;
use zgui::reactive::{LocalStorage, RenderEffect, RwSignal, on_cleanup_local};
use zgui::view;
use zgui_ui_primitives::Binding;

use crate::service::terminal::{LaunchTarget, SpawnOptions};
use crate::ui::settings::{
    NumberRange, font_setting, number_setting, optional_path_setting, string_list_setting,
    toggle_setting,
};

const TERMINAL_FONT_SIZE_RANGE: NumberRange = NumberRange {
    min: 8.0,
    max: 48.0,
    step: 1.0,
};

const TERMINAL_SCROLLBACK_RANGE: NumberRange = NumberRange {
    min: 0.0,
    max: 100_000.0,
    step: 1000.0,
};

/// Persisted by the owning application, not by the terminal library.
/// Shell changes affect future sessions; visual changes apply to existing views.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub shell: Option<PathBuf>,
    pub shell_args: Vec<String>,
    pub login_shell: bool,
    pub font_family: String,
    pub font_size: f32,
    pub scrollback_lines: usize,
    pub cursor_blink: bool,
    pub alt_sends_escape: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            shell: None,
            shell_args: Vec::new(),
            login_shell: false,
            font_family: "monospace".into(),
            font_size: 14.,
            scrollback_lines: 10_000,
            cursor_blink: true,
            alt_sends_escape: true,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Terminal font size must be finite and between 8 and 48 px")]
    FontSize,
    #[error("Terminal scrollback must not exceed 100,000 lines")]
    Scrollback,
    #[error("Shell executable must be an absolute path, or use the default")]
    ShellPath,
    #[error("Terminal font family must not be empty")]
    FontFamily,
}

impl Preferences {
    /// # Errors
    /// Rejects invalid numeric ranges, empty fonts, and relative shell paths.
    pub fn validate(&self) -> Result<(), Error> {
        if !self.font_size.is_finite() || !(8. ..=48.).contains(&self.font_size) {
            return Err(Error::FontSize);
        }
        if self.scrollback_lines > 100_000 {
            return Err(Error::Scrollback);
        }
        if self.shell.as_ref().is_some_and(|path| !path.is_absolute()) {
            return Err(Error::ShellPath);
        }
        if self.font_family.trim().is_empty() {
            return Err(Error::FontFamily);
        }
        Ok(())
    }
    pub(crate) fn normalized(mut self) -> Self {
        if !self.font_size.is_finite() {
            self.font_size = Self::default().font_size;
        }
        self.font_size = self.font_size.clamp(8., 48.);
        if self.font_family.trim().is_empty() {
            self.font_family = Self::default().font_family;
        }
        self.scrollback_lines = self.scrollback_lines.min(100_000);
        self
    }

    pub(crate) fn apply_to_spawn(&self, options: &mut SpawnOptions) {
        if let LaunchTarget::Shell(shell) = &mut options.target {
            if shell.shell.is_none() {
                shell.shell.clone_from(&self.shell);
            }
            if shell.args.is_empty() && !self.shell_args.is_empty() {
                shell.args.clone_from(&self.shell_args);
            }
        }
        let default_options = SpawnOptions::default();
        if options.scrollback == default_options.scrollback {
            options.scrollback = self.scrollback_lines;
        }
    }
}

fn prefs_field<T: Clone + PartialEq + 'static>(
    value: Binding<Preferences>,
    get: impl Fn(Preferences) -> T + Copy + 'static,
    set: impl Fn(&mut Preferences, T) + Copy + 'static,
) -> Binding<T> {
    Binding::controlled(
        Signal::derive_local(move || get(value.get().unwrap_or_default())),
        move |next| {
            let mut updated = value.get_untracked().unwrap_or_default();
            set(&mut updated, next);
            value.write(updated);
        },
    )
}

/// Renders the shared settings rows for editing [`Preferences`].
pub fn settings_editor(value: Binding<Preferences>, focus: NodeRef) -> AnyView {
    let defaults = Preferences::default();
    let shell_error: RwSignal<Option<String>, LocalStorage> = RwSignal::new_local(None);
    let last_shell = std::cell::RefCell::new(value.get_untracked().and_then(|p| p.shell));
    let sync_shell_error = RenderEffect::new(move |_| {
        let current = value.get().and_then(|p| p.shell);
        if *last_shell.borrow() != current {
            *last_shell.borrow_mut() = current;
            shell_error.set(None);
        }
    });
    on_cleanup_local(move || drop(sync_shell_error));

    let shell = Binding::controlled(
        Signal::derive_local(move || value.get().and_then(|p| p.shell)),
        move |next: Option<PathBuf>| {
            let mut updated = value.get_untracked().unwrap_or_default();
            updated.shell = next;
            if let Err(err) = updated.validate() {
                shell_error.set(Some(err.to_string()));
            } else {
                shell_error.set(None);
                value.write(updated);
            }
        },
    );
    let shell_args = prefs_field(value, |p| p.shell_args, |p, v| p.shell_args = v);
    let login_shell = prefs_field(value, |p| p.login_shell, |p, v| p.login_shell = v);
    let font_family = Binding::controlled(
        Signal::derive_local(move || Some(value.get().unwrap_or_default().font_family)),
        move |next: Option<String>| {
            if let Some(family) = next
                && !family.trim().is_empty()
            {
                let mut updated = value.get_untracked().unwrap_or_default();
                updated.font_family = family;
                value.write(updated);
            }
        },
    );
    let font_size = prefs_field(
        value,
        |p| f64::from(TERMINAL_FONT_SIZE_RANGE.quantize(p.font_size)),
        |p, next: f64| p.font_size = TERMINAL_FONT_SIZE_RANGE.quantize(next as f32),
    );
    let scrollback = prefs_field(
        value,
        |p| f64::from(TERMINAL_SCROLLBACK_RANGE.quantize(p.scrollback_lines as f32)),
        |p, next: f64| {
            p.scrollback_lines = TERMINAL_SCROLLBACK_RANGE.quantize(next as f32).round() as usize
        },
    );
    let cursor_blink = prefs_field(value, |p| p.cursor_blink, |p, v| p.cursor_blink = v);
    let alt_sends_escape =
        prefs_field(value, |p| p.alt_sends_escape, |p, v| p.alt_sends_escape = v);

    AnyView::new(view! {
        column(class = "gds-setting-form") {
            {optional_path_setting(
                "gds-terminal-settings-shell",
                Some("gds-terminal-settings-shell-hint"),
                shell,
                Some(shell_error.into()),
                focus,
            )}
            {string_list_setting(
                "gds-terminal-settings-arguments",
                Some("gds-terminal-settings-arguments-hint"),
                shell_args,
                focus,
            )}
            {toggle_setting("gds-terminal-settings-login", None, login_shell, defaults.login_shell, focus)}
            {font_setting("gds-terminal-settings-font", font_family, Some(defaults.font_family), false, focus)}
            {number_setting("gds-terminal-settings-font-size", None, font_size, TERMINAL_FONT_SIZE_RANGE, " px", f64::from(defaults.font_size), focus)}
            {number_setting("gds-terminal-settings-scrollback", None, scrollback, TERMINAL_SCROLLBACK_RANGE, "", defaults.scrollback_lines as f64, focus)}
            {toggle_setting("gds-terminal-settings-cursor-blink", None, cursor_blink, defaults.cursor_blink, focus)}
            {toggle_setting("gds-terminal-settings-alt-escape", None, alt_sends_escape, defaults.alt_sends_escape, focus)}
        }
    })
}

#[cfg(test)]
mod tests;
