//! Calendar domain slice: RFC 5545 model and codec, vdir storage with optimistic disk concurrency,
//! recurrence expansion, view layout, Year heatmap, `xdg_positioner` popup placement, quick-add
//! parsing, reminder scheduling, CalDAV/webcal sync (`MKCALENDAR`, RFC 6578, conflict resolution),
//! Wayland status-bar JSON, `VFREEBUSY` availability, `VTODO` tasks, multi-MIME Wayland clipboard,
//! timeline drag math, `org.freedesktop.Application` D-Bus activation, and `login1`/`timedate1`
//! system-bus watchers. UI-free and `zgui`-free.

// Domain facade mounted inside an example binary target; individual consumers may not call
// every public helper method.
#![allow(dead_code)]

mod accounts;
mod alt_calendar;
mod caldav;
mod clipboard;
mod command_palette;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod dbus_app;
mod freebusy;
mod ics;
#[cfg(test)]
mod interop_tests;
mod ipc;
mod keyring;
mod layout;
mod model;
mod oauth;
mod positioner;
mod providers;
mod quick_add;
mod recurrence;
mod reminder_store;
mod reminders;
mod reschedule;
mod rscale;
mod status_bar;
mod store;
mod sync_runner;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod system_bus;
#[cfg(test)]
mod tests;
mod todos;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod tray;
mod vdir;
mod year_grid;

#[allow(unused_imports)]
pub use accounts::*;
#[allow(unused_imports)]
pub use alt_calendar::*;
#[allow(unused_imports)]
pub use caldav::*;
#[allow(unused_imports)]
pub use clipboard::*;
#[allow(unused_imports)]
pub use command_palette::*;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[allow(unused_imports)]
pub use dbus_app::*;
#[allow(unused_imports)]
pub use freebusy::*;
#[allow(unused_imports)]
pub use ics::*;
#[allow(unused_imports)]
pub use ipc::*;
#[allow(unused_imports)]
pub use keyring::*;
#[allow(unused_imports)]
pub use layout::*;
#[allow(unused_imports)]
pub use model::*;
#[allow(unused_imports)]
pub use oauth::*;
#[allow(unused_imports)]
pub use positioner::*;
#[allow(unused_imports)]
pub use providers::*;
#[allow(unused_imports)]
pub use quick_add::*;
#[allow(unused_imports)]
pub use recurrence::*;
#[allow(unused_imports)]
pub use reminder_store::*;
#[allow(unused_imports)]
pub use reminders::*;
#[allow(unused_imports)]
pub use reschedule::*;
#[allow(unused_imports)]
pub use rscale::*;
#[allow(unused_imports)]
pub use status_bar::*;
#[allow(unused_imports)]
pub use store::*;
#[allow(unused_imports)]
pub use sync_runner::*;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[allow(unused_imports)]
pub use system_bus::*;
#[allow(unused_imports)]
pub use todos::*;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
#[allow(unused_imports)]
pub use tray::*;
#[allow(unused_imports)]
pub use vdir::*;
#[allow(unused_imports)]
pub use year_grid::*;
