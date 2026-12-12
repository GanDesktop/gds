//! Workspace modal dialog renderers for name forms, volume unlocks, and transfer conflicts.

mod conflict;
mod name_form;
mod plugin_input;
mod unlock_volume;

pub(in crate::pages::workspace) use conflict::render_conflict_dialog;
pub(in crate::pages::workspace) use name_form::render_name_form;
pub(in crate::pages::workspace) use plugin_input::{
    PluginInputSnapshot, render_plugin_input_dialog,
};
pub(in crate::pages::workspace) use unlock_volume::render_unlock_volume_dialog;
