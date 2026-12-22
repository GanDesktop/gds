//! Public settings discovery and endpoint-specific consent in the account form.
use super::*;
use crate::features::accounts::discovery::{self, Candidate, Candidates};

#[derive(Clone, Copy)]
pub(super) enum Use {
    Test(Protocol),
    Save,
}
#[derive(Clone)]
pub(super) struct Review {
    action: Use,
    settings: Settings,
    use_incoming_code: bool,
}

impl Server {
    fn apply(self, candidate: &Candidate) {
        let e = &candidate.endpoint;
        self.host.set(e.host.clone());
        self.port.set(e.port.to_string());
        self.user.set(e.user.clone());
        self.security.set(e.security);
        self.certificate.set(None);
    }
    pub(super) fn choices(self, form: Form, protocol: Protocol) -> AnyView {
        let candidates = move || {
            if form.from.get() != form.found_for.get() {
                return Vec::new();
            }
            let all = form.candidates.get();
            match protocol {
                Protocol::Imap => all.imap,
                Protocol::Smtp => all.smtp,
            }
        };
        AnyView::new(view! {
            {move || {
                let rows = candidates();
                (!rows.is_empty()).then(|| {
                    let index = self.choice;
                    let options = rows.clone();
                    let sources = options.clone();
                    let selected = Binding::controlled(
                        Signal::derive_local(move || index.get().to_string()),
                        move |key: String| {
                            if let Ok(i) = key.parse::<usize>() && let Some(c) = rows.get(i) {
                                self.apply(c); index.set(i);
                            }
                        }
                    );
                    let select_options: Vec<SelectOption> = options
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let e = &c.endpoint;
                            SelectOption::new(
                                i.to_string(),
                                format!("{}:{} · {}", e.host, e.port, e.security.wire().to_uppercase()),
                            )
                        })
                        .collect();
                    view!{ column(class="mail-discovery-choice") {
                        SelectField(
                            value = selected,
                            options = select_options,
                            label = text("mail-account-candidates"),
                            class = "mail-account-select",
                        )
                        text(class="mail-accounts-notice") {{move ||sources.get(index.get()).map(|c|gds::t!("mail-account-source",source=c.source.clone())).unwrap_or_default()}}
                    }}
                })
            }}
        })
    }
    pub(super) fn inspect(self, page: Page, protocol: Protocol, form: Form) {
        let Ok(endpoint) = self.endpoint() else {
            page.notice.set(text("mail-account-invalid-port"));
            return;
        };
        if endpoint.security == Security::PlainLocal {
            page.notice.set(text("mail-account-no-certificate"));
            return;
        }
        let (host, port, mode) = (endpoint.host.clone(), endpoint.port, endpoint.security);
        let route = form.connection();
        page.task(
            "Inspect mail server certificate",
            move || discovery::inspect(protocol, &host, port, mode, &route()?),
            move |cert| {
                self.certificate.set(Some((
                    endpoint.host,
                    endpoint.port,
                    endpoint.security,
                    gds::t!(
                        "mail-account-certificate-details",
                        host = format!("{}:{}", cert.host, cert.port),
                        tls = cert.tls,
                        subject = cert.subject,
                        issuer = cert.issuer,
                        expires = cert.expires,
                        fingerprint = cert.sha256
                    ),
                )));
            },
        );
    }
}

impl Form {
    pub(super) fn discover(self, page: Page) {
        let addr = self.from.get_untracked();
        if addr.trim().is_empty() {
            page.notice.set(text("mail-account-enter-address"));
            return;
        }
        self.connection_open.set(true);
        let original = addr.clone();
        let snapshot = |s: Server| {
            (
                s.host.get_untracked(),
                s.port.get_untracked(),
                s.user.get_untracked(),
                s.security.get_untracked(),
            )
        };
        let endpoints = [snapshot(self.imap), snapshot(self.smtp)];
        let route = self.connection();
        page.task(
            "Find mail servers for this domain",
            move || discovery::discover(&addr, &route()?),
            move |found| {
                if self.from.get_untracked() != original
                    || endpoints != [snapshot(self.imap), snapshot(self.smtp)]
                {
                    return;
                }
                let Candidates { imap, smtp } = &found;
                for (server, list) in [(self.imap, imap), (self.smtp, smtp)] {
                    if let Some(candidate) = list.first() {
                        server.apply(candidate);
                        server.choice.set(0);
                    }
                }
                let status = match (imap.is_empty(), smtp.is_empty()) {
                    (true, true) => "mail-account-discovery-empty",
                    (false, false) => "mail-account-discovery-found",
                    _ => "mail-account-discovery-partial",
                };
                self.found_for.set(original);
                self.candidates.set(found);
                page.notice.set(text(status));
            },
        );
    }
    pub(super) fn request(self, page: Page, action: Use) {
        let review = (|| -> Result<Review> {
            let mut s = self.settings(match action {
                Use::Test(p) => Some(p),
                Use::Save => None,
            })?;
            let mut use_incoming_code = false;
            if matches!(action, Use::Save) && self.previous.with_value(Option::is_none) {
                let shared_login = s.complete_netease_smtp();
                use_incoming_code = shared_login
                    && self.smtp.password.with_untracked(String::is_empty)
                    && self.imap.password.with_untracked(|p| !p.is_empty());
            }
            if !matches!(action, Use::Test(Protocol::Smtp)) && !s.imap.has_valid_server() {
                self.tab.set("imap".into());
                anyhow::bail!(text("mail-account-invalid-imap-server"));
            }
            if !matches!(action, Use::Test(Protocol::Imap)) && !s.smtp.has_valid_server() {
                self.tab.set("smtp".into());
                anyhow::bail!(text("mail-account-invalid-smtp-server"));
            }
            match action {
                Use::Test(Protocol::Imap) => s.imap.normalize()?,
                Use::Test(Protocol::Smtp) => s.smtp.normalize()?,
                Use::Save => s.normalize()?,
            };
            Ok(Review {
                action,
                settings: s,
                use_incoming_code,
            })
        })();
        let review = match review {
            Ok(v) => v,
            Err(e) => {
                page.notice.set(e.to_string());
                return;
            }
        };
        let settings = &review.settings;
        let known = self.previous.with_value(|old| {
            old.as_ref().is_some_and(|p| {
                p.settings.same_ews_destination(settings)
                    && p.settings.jmap == settings.jmap
                    && match action {
                        Use::Save => {
                            p.settings.imap == settings.imap && p.settings.smtp == settings.smtp
                        }
                        Use::Test(Protocol::Imap) => p.settings.imap == settings.imap,
                        Use::Test(Protocol::Smtp) => p.settings.smtp == settings.smtp,
                    }
            })
        });
        page.notice.set(String::new());
        if known {
            self.execute(page, review);
        } else {
            self.review.set(Some(review));
        }
    }
    fn execute(self, page: Page, review: Review) {
        self.review.set(None);
        match review.action {
            Use::Save => self.save(page, review.settings, review.use_incoming_code),
            Use::Test(p) => self.test(page, p, review.settings),
        }
    }
    pub(super) fn confirmation(self, page: Page, review: Review) -> AnyView {
        let endpoint = |protocol: &str, e: &Endpoint| {
            format!(
                "{protocol} · {}:{} · {} · {}",
                e.host,
                e.port,
                if e.security == Security::PlainLocal {
                    text("mail-account-local")
                } else {
                    e.security.wire().to_uppercase()
                },
                e.user
            )
        };
        let inbound = !matches!(review.action, Use::Test(Protocol::Smtp));
        let outbound = !matches!(review.action, Use::Test(Protocol::Imap));
        let confirm = text(if matches!(review.action, Use::Save) {
            "mail-account-confirm-save"
        } else {
            "mail-account-confirm-test"
        });
        let jmap = review.settings.jmap.as_ref();
        let incoming = jmap.map_or_else(
            || endpoint("IMAP", &review.settings.imap),
            |j| format!("JMAP · {} · {}", j.session_url, j.user),
        );
        let ews = review.settings.ews.as_ref();
        let incoming = ews
            .map(|e| {
                format!(
                    "EWS · {} · {} · {}",
                    e.url,
                    e.user,
                    e.mailbox.as_ref().unwrap_or(&review.settings.from)
                )
            })
            .unwrap_or(incoming);
        let inbound = inbound || jmap.is_some() || ews.is_some();
        let outbound = outbound && jmap.is_none() && ews.is_none();
        let outgoing = endpoint("SMTP", &review.settings.smtp);
        let use_incoming_code = review.use_incoming_code;
        let stored = StoredValue::new_local(review);
        let action = AnyView::new(
            view! {Button(size=ButtonSize::Sm,on:click=move |_|self.execute(page,stored.get_value())) {{confirm}}},
        );
        let body = AnyView::new(view! {column(class="mail-accounts-body"){
            text(class="mail-accounts-notice") {{text("mail-account-review-hint")}}
            {inbound.then(||view!{text(class="mail-account-endpoint") {{incoming}}})}
            {outbound.then(||view!{text(class="mail-account-endpoint") {{outgoing}}})}
            {use_incoming_code.then(||view!{text(class="mail-accounts-notice") {{text("mail-account-netease-smtp-code")}}})}
        }});
        page.screen(
            text("mail-account-review"),
            Some(move || self.review.set(None)),
            Some(action),
            body,
        )
    }
}
