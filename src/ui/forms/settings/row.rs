use zgui::prelude::*;
use zgui::{component, view};

use super::install_settings_stylesheets;
use crate::ui::support::slot_component;

slot_component!(
    /// A setting's label column and aligned action controls.
    SettingRow,
    row,
    "gds-setting-row",
    install_settings_stylesheets
);
slot_component!(
    /// The flexible label column, optionally containing a description.
    SettingLabel,
    column,
    "gds-setting-label",
    install_settings_stylesheets
);
slot_component!(
    /// Secondary setting text; validation and persistence remain with the caller.
    SettingDescription,
    text,
    "gds-setting-description",
    install_settings_stylesheets
);
slot_component!(
    /// The shared control column, keeping controls aligned between rows.
    SettingControl,
    box,
    "gds-setting-control",
    install_settings_stylesheets
);
slot_component!(
    /// The row's control group, including optional reset actions.
    SettingActions,
    row,
    "gds-setting-actions",
    install_settings_stylesheets
);

/// Reserves the reset target's space even when no action is shown.
#[component]
pub fn SettingReset(
    #[prop(into, optional)] class: Classes,
    #[prop(attrs)] attrs: Attrs,
    #[prop(optional)] children: Option<Children>,
) -> impl IntoView {
    install_settings_stylesheets();
    view! {
        box(class = "gds-setting-reset", class = class, {..attrs}) {
            {children.map(Children::into_view_once)}
        }
    }
}
