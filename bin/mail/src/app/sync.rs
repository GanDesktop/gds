use crate::features::{
    search,
    transport::{
        Account,
        monitor::{self, Hub},
    },
};
use anyhow::{Context, Result, bail};
use clap::Subcommand;
use serde::Deserialize;
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Subcommand)]
pub(super) enum Command {
    /// Read or update this account's automatic receive settings.
    Preferences {
        #[arg(long,action=clap::ArgAction::Set)]
        push: Option<bool>,
        #[arg(long,value_parser=clap::value_parser!(u32).range(1..=86400))]
        poll_seconds: Option<u32>,
    },
    /// Print live status as JSON lines. Commands on stdin accept refresh, cancel, retry, reload, wake, and stop.
    Watch {
        #[arg(long)]
        all: bool,
    },
}
#[derive(Deserialize)]
struct Request {
    command: String,
    account: Option<String>,
    folder: Option<String>,
    before: Option<u32>,
}

pub(super) fn run(
    account: &Account,
    cmd: Command,
    tasks: &gds::service::task_manager::Scope,
) -> Result<()> {
    match cmd {
        Command::Preferences { push, poll_seconds } => {
            let mut p = monitor::preferences(account)?;
            if let Some(push) = push {
                p.push = push;
            }
            if let Some(seconds) = poll_seconds {
                p.interval_seconds = seconds;
            }
            if push.is_some() || poll_seconds.is_some() {
                monitor::save_preferences(account, p)?;
            }
            println!("{}", serde_json::to_string(&p)?);
            Ok(())
        }
        Command::Watch { all } => {
            let configured = || -> Result<HashMap<String, Account>> {
                if all {
                    return search::sources();
                }
                let fresh = match account {
                    Account::Saved(profile) => Account::start(Some(profile.id))?,
                    Account::Environment => Account::Environment,
                };
                Ok(HashMap::from([(fresh.incoming_key()?, fresh)]))
            };
            let mut sources = configured()?;
            let hub = Arc::new(Hub::new(tasks.clone()));
            let mut changes = hub.subscribe();
            hub.reconcile(&sources, true)?;
            let quit = AtomicBool::new(false);
            std::thread::scope(|scope| -> Result<()> {
                let watch = hub.clone();
                let done = &quit;
                let printer = scope.spawn(move || -> Result<()> {
                    while !done.load(Ordering::Acquire) {
                        let mut out = std::io::stdout().lock();
                        serde_json::to_writer(&mut out, &watch.list())?;
                        writeln!(out)?;
                        out.flush()?;
                        drop(out);
                        if futures_lite::future::block_on(changes.changed()).is_err() {
                            break;
                        }
                    }
                    Ok(())
                });
                let mut commands = || -> Result<()> {
                    for line in std::io::stdin().lock().lines() {
                        let line = line?;
                        if line.trim().is_empty() {
                            continue;
                        }
                        let input: Request = serde_json::from_str(&line)?;
                        if input.command == "stop" {
                            break;
                        }
                        if input.command == "reload" {
                            sources = configured()?;
                            hub.reconcile(&sources, true)?;
                            continue;
                        }
                        if input.command == "wake" {
                            hub.wake();
                            continue;
                        }
                        let key = input.account.unwrap_or(account.incoming_key()?);
                        let target = sources.get(&key).context("Unknown account")?;
                        let folder = input.folder.as_deref().unwrap_or("INBOX");
                        match input.command.as_str() {
                            "refresh" => hub.request(target, folder, input.before)?,
                            "cancel" => hub.cancel(&key, folder)?,
                            "retry" => hub.retry(&key, folder)?,
                            _ => bail!("Unknown synchronization command"),
                        }
                    }
                    Ok(())
                };
                let result = commands();
                quit.store(true, Ordering::Release);
                hub.stop();
                printer
                    .join()
                    .map_err(|_| anyhow::anyhow!("Status output failed"))??;
                result
            })
        }
    }
}
