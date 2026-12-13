//! CLI flags for GDS Calendar (`calendar [FILES.ics...] --vdir --date --view --status-json --caldav-demo`).

use std::path::PathBuf;

use chrono::NaiveDate;
use clap::Parser;

use crate::{
    features::workspace_state::{CalendarView, DEMO_TODAY},
    shared::parse_date_input,
};

pub const APP_ID: &str = "io.github.GanDesktop.GdsCalendar";

#[derive(Debug, Parser)]
#[command(
    name = "gds-calendar",
    about = "Native Linux & Wayland calendar built on zgui and the GDS Visual Language"
)]
pub struct Cli {
    /// Optional `.ics` files to preview and import on launch.
    #[arg(value_name = "FILES.ics")]
    pub files: Vec<PathBuf>,

    /// Override the vdir collections root directory.
    #[arg(long, value_name = "PATH")]
    pub vdir: Option<PathBuf>,

    /// Initial anchor date (`YYYY-MM-DD`). Defaults to 2026-12-13 for the bundled demo dataset.
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub date: Option<String>,

    /// Initial view (`month`, `week`, `day`, `agenda`, or `year`).
    #[arg(long, value_name = "VIEW", default_value = "week")]
    pub view: String,

    /// Print single-line Waybar / DankMaterialShell / Noctalia status JSON to stdout and exit.
    #[arg(long)]
    pub status_json: bool,

    /// Print pretty-formatted Wayland status bar JSON to stdout and exit.
    #[arg(long)]
    pub status_json_pretty: bool,

    /// Auto-start the local Loopback CalDAV + `webcal://` sync demo server on launch.
    #[arg(long)]
    pub caldav_demo: bool,

    /// Enable opt-in in-memory logs and the debug/task viewer (`Ctrl+Shift+L`).
    #[arg(long)]
    pub enable_logs: bool,
}

impl Cli {
    pub fn initial_date(&self) -> NaiveDate {
        self.date
            .as_deref()
            .and_then(parse_date_input)
            .unwrap_or(DEMO_TODAY)
    }

    pub fn initial_view(&self) -> CalendarView {
        CalendarView::from_str_opt(&self.view).unwrap_or(CalendarView::Week)
    }
}
