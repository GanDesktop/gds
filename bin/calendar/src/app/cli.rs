//! CLI flags for `gds-calendar`.

use std::path::PathBuf;

use chrono::{NaiveDate, Utc};
use chrono_tz::Tz;
use clap::{Parser, Subcommand};

use crate::{
    features::workspace_state::{CalendarView, DEMO_TODAY},
    shared::parse_date_input,
};

pub const APP_ID: &str = "io.github.GanDesktop.GdsCalendar";

#[derive(Debug, Parser)]
#[command(
    name = "gds-calendar",
    about = "Native Linux & Wayland calendar built on zgui and the GDS Visual Language",
    subcommand_precedence_over_arg = true
)]
pub struct Cli {
    /// Subcommand to invoke over Unix-domain socket IPC (or offline when supported).
    #[command(subcommand)]
    pub command: Option<Command>,

    /// Override the Unix-domain IPC socket path (`$XDG_RUNTIME_DIR/gds-calendar.sock`).
    #[arg(long, global = true, value_name = "PATH")]
    pub socket: Option<PathBuf>,

    /// Optional `.ics` files to preview and import on launch.
    #[arg(value_name = "FILES.ics")]
    pub files: Vec<PathBuf>,

    /// Override the vdir collections root directory.
    #[arg(long, global = true, value_name = "PATH")]
    pub vdir: Option<PathBuf>,

    /// Initial anchor date (`YYYY-MM-DD`). Defaults to today (or 2026-12-13 with `--demo-seed`).
    #[arg(long, value_name = "YYYY-MM-DD")]
    pub date: Option<String>,

    /// Initial view (`month`, `week`, `day`, `agenda`, or `year`).
    #[arg(long, value_name = "VIEW", default_value = "week")]
    pub view: String,

    /// Open the Create Event dialog on launch (or delegate `new-event` to a running instance).
    #[arg(long)]
    pub new_event: bool,

    /// Jump to today (or delegate `today` to a running instance).
    #[arg(long)]
    pub today: bool,

    /// Seed an empty vdir with the bundled December 2026 demo dataset.
    #[arg(long, global = true)]
    pub demo_seed: bool,

    /// Print single-line Waybar / DankMaterialShell / Noctalia status JSON to stdout and exit.
    #[arg(long)]
    pub status_json: bool,

    /// Print pretty-formatted Wayland status bar JSON to stdout and exit.
    #[arg(long)]
    pub status_json_pretty: bool,

    /// Auto-start the local Loopback CalDAV + `webcal://` sync demo server on launch.
    #[arg(long)]
    pub caldav_demo: bool,

    /// Run the headless background reminder, tray, and sync daemon without opening a window.
    #[arg(long)]
    pub daemon: bool,

    /// Enable opt-in in-memory logs and the debug/task viewer (`Ctrl+Shift+L`).
    #[arg(long, global = true)]
    pub enable_logs: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
pub enum Command {
    /// Toggle the calendar window visibility via IPC.
    Toggle,
    /// Show and focus the calendar window via IPC.
    Show,
    /// Hide the calendar window to background via IPC.
    Hide,
    /// Switch active calendar view (`month`, `week`, `day`, `agenda`, `year`).
    View { view: String },
    /// Navigate to a specific date (`YYYY-MM-DD` or `today`).
    Date { date: String },
    /// List events in a date range.
    List {
        #[arg(long, value_name = "YYYY-MM-DD")]
        from: Option<String>,
        #[arg(long, value_name = "YYYY-MM-DD")]
        to: Option<String>,
        #[arg(long, default_value_t = 7)]
        days: u32,
        #[arg(long)]
        json: bool,
    },
    /// Show upcoming events.
    Next {
        #[arg(long, default_value_t = 5)]
        limit: usize,
        #[arg(long)]
        json: bool,
    },
    /// Show due and upcoming VALARM reminders.
    Reminders {
        #[arg(long)]
        json: bool,
    },
    /// Quick-add an event using natural language.
    QuickAdd {
        #[arg(required = true)]
        text: Vec<String>,
        #[arg(long)]
        calendar: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Trigger account synchronization now.
    Sync {
        #[arg(long)]
        account: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// List configured accounts and webcal subscriptions.
    Accounts {
        #[arg(long)]
        json: bool,
    },
    /// Run the headless background reminder, tray, and sync daemon.
    Daemon,
    /// Print Waybar / DankMaterialShell / Noctalia status bar JSON.
    Status {
        #[arg(long)]
        pretty: bool,
    },
}

impl Cli {
    pub fn initial_date(&self, zone: Tz) -> NaiveDate {
        self.date
            .as_deref()
            .and_then(parse_date_input)
            .unwrap_or_else(|| {
                if self.demo_seed {
                    DEMO_TODAY
                } else {
                    Utc::now().with_timezone(&zone).date_naive()
                }
            })
    }

    pub fn initial_view(&self) -> CalendarView {
        CalendarView::from_str_opt(&self.view).unwrap_or(CalendarView::Week)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_subcommands_and_global_socket_flag() {
        let cli =
            Cli::try_parse_from(["gds-calendar", "--socket", "/tmp/c.sock", "toggle"]).unwrap();
        assert_eq!(cli.socket, Some(PathBuf::from("/tmp/c.sock")));
        assert_eq!(cli.command, Some(Command::Toggle));
        assert!(cli.files.is_empty());

        let cli_after =
            Cli::try_parse_from(["gds-calendar", "toggle", "--socket", "/tmp/c.sock"]).unwrap();
        assert_eq!(cli_after.socket, Some(PathBuf::from("/tmp/c.sock")));
        assert_eq!(cli_after.command, Some(Command::Toggle));

        let show = Cli::try_parse_from(["gds-calendar", "show"]).unwrap();
        assert_eq!(show.command, Some(Command::Show));

        let hide = Cli::try_parse_from(["gds-calendar", "hide"]).unwrap();
        assert_eq!(hide.command, Some(Command::Hide));

        let view = Cli::try_parse_from(["gds-calendar", "view", "month"]).unwrap();
        assert_eq!(
            view.command,
            Some(Command::View {
                view: "month".to_owned()
            })
        );

        let date = Cli::try_parse_from(["gds-calendar", "date", "today"]).unwrap();
        assert_eq!(
            date.command,
            Some(Command::Date {
                date: "today".to_owned()
            })
        );

        let list = Cli::try_parse_from([
            "gds-calendar",
            "--vdir",
            "/tmp/vdir",
            "list",
            "--from",
            "2026-12-01",
            "--to",
            "2026-12-31",
            "--days",
            "14",
            "--json",
        ])
        .unwrap();
        assert_eq!(list.vdir, Some(PathBuf::from("/tmp/vdir")));
        assert!(list.files.is_empty());
        assert_eq!(
            list.command,
            Some(Command::List {
                from: Some("2026-12-01".to_owned()),
                to: Some("2026-12-31".to_owned()),
                days: 14,
                json: true,
            })
        );

        let next = Cli::try_parse_from(["gds-calendar", "next", "--limit", "3", "--json"]).unwrap();
        assert_eq!(
            next.command,
            Some(Command::Next {
                limit: 3,
                json: true,
            })
        );

        let rem = Cli::try_parse_from(["gds-calendar", "reminders", "--json"]).unwrap();
        assert_eq!(rem.command, Some(Command::Reminders { json: true }));

        let qa = Cli::try_parse_from([
            "gds-calendar",
            "quick-add",
            "Team",
            "Lunch",
            "tomorrow",
            "12:00",
            "--calendar",
            "work",
            "--json",
        ])
        .unwrap();
        assert_eq!(
            qa.command,
            Some(Command::QuickAdd {
                text: vec![
                    "Team".to_owned(),
                    "Lunch".to_owned(),
                    "tomorrow".to_owned(),
                    "12:00".to_owned(),
                ],
                calendar: Some("work".to_owned()),
                json: true,
            })
        );

        let sync =
            Cli::try_parse_from(["gds-calendar", "sync", "--account", "caldav-work", "--json"])
                .unwrap();
        assert_eq!(
            sync.command,
            Some(Command::Sync {
                account: Some("caldav-work".to_owned()),
                json: true,
            })
        );

        let accounts = Cli::try_parse_from(["gds-calendar", "accounts", "--json"]).unwrap();
        assert_eq!(accounts.command, Some(Command::Accounts { json: true }));

        let daemon = Cli::try_parse_from(["gds-calendar", "daemon"]).unwrap();
        assert_eq!(daemon.command, Some(Command::Daemon));

        let status = Cli::try_parse_from(["gds-calendar", "status", "--pretty"]).unwrap();
        assert_eq!(status.command, Some(Command::Status { pretty: true }));
    }

    #[test]
    fn preserves_all_legacy_top_level_flags() {
        let cli = Cli::try_parse_from([
            "gds-calendar",
            "--status-json",
            "--status-json-pretty",
            "--view",
            "agenda",
            "--date",
            "2026-12-15",
            "--demo-seed",
            "--new-event",
            "--today",
            "--daemon",
            "--caldav-demo",
            "--enable-logs",
            "invite.ics",
        ])
        .unwrap();
        assert_eq!(cli.command, None);
        assert!(cli.status_json);
        assert!(cli.status_json_pretty);
        assert_eq!(cli.view, "agenda");
        assert_eq!(cli.initial_view(), CalendarView::Agenda);
        assert_eq!(cli.date.as_deref(), Some("2026-12-15"));
        assert!(cli.demo_seed);
        assert!(cli.new_event);
        assert!(cli.today);
        assert!(cli.daemon);
        assert!(cli.caldav_demo);
        assert!(cli.enable_logs);
        assert_eq!(cli.files, vec![PathBuf::from("invite.ics")]);
    }
}
