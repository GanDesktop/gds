//! Reusable interactive terminal controller and view over the PTY service.

mod geometry;
mod input;
mod instance;
mod palette;
mod preferences;
mod view;

pub use crate::service::terminal::{Shutdown, Status};
pub use instance::Terminal;
pub use preferences::{Preferences, settings_editor};
pub use view::{TerminalView, TerminalViewProps};

/// Observable terminal lifecycle and process title events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Changed,
    TitleChanged(String),
    Bell,
    Closed(Option<i32>),
}
