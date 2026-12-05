use super::{Account, Protocol, monitor, quota, worker};
use crate::entities::diagnostics::{Check, Event, Outcome};
use anyhow::Error;

pub(super) fn outcome(error: &Error) -> Outcome {
    match monitor::worker_code(error) {
        Some(75) => Outcome::Connection,
        Some(76) => Outcome::Authentication,
        Some(77) => Outcome::Tls,
        Some(79) => Outcome::Dns,
        Some(80) => Outcome::ProxyAuthentication,
        Some(81) => Outcome::Proxy,
        Some(82) => Outcome::SmtpAuthDisabled,
        Some(78) => Outcome::Quota,
        _ => Outcome::Server,
    }
}

fn diagnostic_probe(account: &Account, check: Check) -> Outcome {
    if (check == Check::Smtp && !account.has_outgoing())
        || (check != Check::Smtp && !account.has_incoming())
    {
        return Outcome::NotConfigured;
    }
    let result = match check {
        Check::Imap => worker(account, Protocol::Imap, "test-imap", b"").map(|_| Outcome::Ok),
        Check::Smtp => worker(account, Protocol::Smtp, "test-smtp", b"").map(|_| Outcome::Ok),
        Check::ImapQuota => quota::read(account, "INBOX").map(|q| q.outcome()),
    };
    result.unwrap_or_else(|e| outcome(&e))
}

pub(super) fn log(operation: &str, error: Option<&Error>) {
    let check = if matches!(operation, "test-smtp" | "send") {
        Check::Smtp
    } else {
        Check::Imap
    };
    crate::entities::diagnostics::record(check, error.map_or(Outcome::Ok, outcome));
}

pub(crate) fn probe_connections(account: &Account) -> Vec<Event> {
    [Check::Imap, Check::Smtp, Check::ImapQuota]
        .into_iter()
        .map(|check| {
            let outcome = diagnostic_probe(account, check);
            Event { check, outcome }
        })
        .collect()
}
