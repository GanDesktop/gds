//! Local migration commands work without a configured or unlocked mail account.
use crate::features::migration::{self, CsvMap, Kind, Options};
use anyhow::{Result, ensure};
use clap::{Args, Subcommand, ValueEnum, builder::PossibleValue};
use gds::service::task_manager::Supervisor;
use std::{
    io::{self, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

impl ValueEnum for Kind {
    fn value_variants<'a>() -> &'a [Self] {
        &[Self::Maildir, Self::Thunderbird, Self::Vcard, Self::Csv]
    }
    fn to_possible_value(&self) -> Option<PossibleValue> {
        Some(PossibleValue::new(match self {
            Self::Maildir => "maildir",
            Self::Thunderbird => "thunderbird",
            Self::Vcard => "vcard",
            Self::Csv => "csv",
        }))
    }
}

#[derive(Args)]
pub(super) struct Source {
    #[arg(long, value_enum)]
    format: Kind,
    /// Source directory (Maildir or Thunderbird) or contact file.
    #[arg(long)]
    source: PathBuf,
    /// Destination local folder name or UUID for mail.
    #[arg(long)]
    prefix: Option<String>,
    /// Display-name column in the CSV header. Omit to detect automatically.
    #[arg(long)]
    name_column: Option<String>,
    /// Address column in the CSV header. Repeat for multiple address columns.
    #[arg(long = "email-column")]
    email_columns: Vec<String>,
}

impl Source {
    fn options(self) -> Result<Options> {
        ensure!(
            matches!(self.format, Kind::Maildir | Kind::Thunderbird) || self.prefix.is_none(),
            "--prefix is only used for mail"
        );
        ensure!(
            self.format == Kind::Csv
                || (self.name_column.is_none() && self.email_columns.is_empty()),
            "--name-column and --email-column require --format csv"
        );
        Ok(Options {
            kind: self.format,
            source: self.source,
            prefix: self.prefix.unwrap_or_default(),
            csv: CsvMap {
                name: self.name_column.unwrap_or_default(),
                emails: self.email_columns,
            },
        })
    }
}

#[derive(Subcommand)]
pub(super) enum Command {
    /// List source items, destinations, conflicts and unsupported items before writing.
    Preview(Source),
    /// Inspect the current source, import eligible items and report individual results.
    Apply(Source),
}

impl Command {
    fn execute(self, running: &dyn Fn() -> bool) -> Result<()> {
        let write = matches!(self, Self::Apply(_));
        let options = match self {
            Self::Preview(s) | Self::Apply(s) => s.options()?,
        };
        let plan = migration::preview(&options, running)?;
        let mut out = io::stdout().lock();
        if write {
            let result = migration::apply(&plan, running)?;
            serde_json::to_writer(&mut out, &result)?;
            writeln!(out)?;
            ensure!(
                !result.cancelled,
                "Migration interrupted; rerun with the same destination to resume"
            );
            ensure!(
                result.failures.is_empty(),
                "Some items failed. See the migration report"
            );
        } else {
            serde_json::to_writer(
                &mut out,
                &serde_json::json!({"format": options.kind, "rows":plan.rows}),
            )?;
            writeln!(out)?;
        }
        Ok(())
    }
}

pub(super) fn run(command: Command) -> Result<()> {
    let supervisor = Supervisor::new(false)?;
    let scope = supervisor.scope();
    let result = supervisor.block_on(async {
        let live = Arc::new(AtomicBool::new(true));
        let task_live = live.clone();
        let mut job = scope.spawn_blocking_named("Migrate local mail data", move || {
            command.execute(&|| task_live.load(Ordering::Acquire))
        });
        tokio::select! {
            result = &mut job => result?,
            signal = tokio::signal::ctrl_c() => {
                live.store(false, Ordering::Release);
                let result = job.await?;
                signal?;
                result
            }
        }
    })?;
    supervisor.shutdown();
    result
}
