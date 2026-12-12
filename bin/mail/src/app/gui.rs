//! The desktop instance owns one executor, inbox monitor and draft checkpoint set.
use super::desktop::{self, Instance};
use crate::{
    entities::{desktop::Request, message::Message},
    features::{
        backup,
        draft::checkpoints::Checkpoints,
        transport::{Account, monitor::Hub},
        workspace::display,
    },
    pages::mailbox,
};
use anyhow::{Context, Result};
use gds::{
    app::{
        Gds, ProcessResources,
        bootstrap::{self, Application, EventLoopConfig, UiBootstrap},
    },
    i18n::Catalog,
    service::logs,
    ui::time,
};
use std::{path::PathBuf, rc::Rc, sync::Arc};

pub(super) fn launch(
    files: Vec<PathBuf>,
    account: Option<uuid::Uuid>,
    offline: bool,
    new_instance: bool,
    enable_logs: bool,
    samples: &[&[u8]],
) -> Result<()> {
    let uris = crate::entities::desktop::uris(&files)?;
    let first = crate::entities::desktop::initial(&uris)?;
    let logs = logs::Session::start("warn,gds=debug,gds_mail=debug", enable_logs)?;
    let common = ProcessResources::new(enable_logs, logs.store())
        .context("Start the mail task supervisor")?;
    let instance = if new_instance || !samples.is_empty() {
        Ok(Instance::Standalone)
    } else {
        common
            .supervisor
            .block_on(desktop::connect(
                &uris,
                &first,
                !offline && account.is_none(),
            ))
            .map_err(anyhow::Error::from)
            .and_then(|result| result)
    };
    let (bus, inbox) = match instance {
        Ok(Instance::Owner(bus, inbox)) => (Some(bus), Some(inbox)),
        Ok(Instance::Standalone) => (None, None),
        delegated => {
            common.supervisor.shutdown();
            return delegated.map(|_| ());
        }
    };
    // A forwarded launcher never opens a store. The process that does keeps the lock until
    // pending writes have drained, including when the compositor returns an error.
    let _profile = match backup::session(true) {
        Ok(profile) => profile,
        Err(error) => {
            common.supervisor.shutdown();
            return Err(error);
        }
    };
    let _keyring = crate::shared::keyring::Session::bind(common.supervisor.scope())?;
    let process = Rc::new(MailProcess::new(common));
    let result = MailApp::boot(
        &process,
        first,
        inbox,
        account,
        offline,
        samples,
        enable_logs,
    )
    .and_then(bootstrap::enter);
    // Release the single-instance D-Bus name immediately after the UI loop ends so a new
    // launch never blocks waiting on background shutdown cleanup.
    drop(bus);
    let stopped = process.shutdown();
    match (result, stopped) {
        (Err(startup), Err(cleanup)) => {
            Err(startup.context(format!("Mail shutdown also failed: {cleanup:#}")))
        }
        (result, cleanup) => result.and(cleanup),
    }
}

struct MailProcess {
    common: ProcessResources,
    hub: Arc<Hub>,
    checkpoints: Checkpoints,
}

impl MailProcess {
    fn new(common: ProcessResources) -> Self {
        Self {
            hub: Arc::new(Hub::new(common.supervisor.scope())),
            checkpoints: Checkpoints::default(),
            common,
        }
    }

    fn shutdown(&self) -> Result<()> {
        self.hub.stop();
        self.common.supervisor.scope().cancel();
        self.hub.join();
        self.common.supervisor.shutdown();
        self.checkpoints.flush().context("Save pending mail drafts")
    }
}

struct MailApp {
    process: Rc<MailProcess>,
    first: Request,
    inbox: Option<desktop::Inbox>,
    account: Account,
    offline: bool,
    samples: Rc<Vec<Message>>,
    display: display::Display,
    catalog: Catalog,
    settings_error: Option<String>,
    enable_logs: bool,
}

impl MailApp {
    fn boot(
        process: &Rc<MailProcess>,
        first: Request,
        inbox: Option<desktop::Inbox>,
        account: Option<uuid::Uuid>,
        offline: bool,
        samples: &[&[u8]],
        enable_logs: bool,
    ) -> Result<Self> {
        let account = Account::start(account)?;
        let (display, settings_error) = match display::load() {
            Ok(display) => (display, None),
            Err(error) => (Default::default(), Some(format!("{error:#}"))),
        };
        let catalog = crate::shared::i18n::catalog(display.language())?;
        let samples = samples
            .iter()
            .map(|raw| Message::parse(raw))
            .collect::<Result<Vec<_>>>()?;
        process.common.supervisor.block_on_named(
            "Read desktop appearance",
            process.common.desktop_appearance.prime(),
        )?;
        Ok(Self {
            process: process.clone(),
            first,
            inbox,
            account,
            offline,
            samples: Rc::new(samples),
            display,
            catalog,
            settings_error,
            enable_logs,
        })
    }
}

impl Application for MailApp {
    fn event_loop(&self) -> EventLoopConfig {
        EventLoopConfig::new(desktop::ID).with_exit_policy(zgui::runtime::ExitPolicy::Explicit)
    }

    fn process(&self) -> &ProcessResources {
        &self.process.common
    }

    fn mount(self, gds: &Gds) -> Result<()> {
        let title = self
            .catalog
            .text("mail-title")
            .unwrap_or("GDS Mail")
            .to_owned();
        let mut appearance = self.display.theme();
        let font = self.display.font();
        bootstrap::setup_ui(
            gds,
            UiBootstrap {
                catalog: self.catalog,
                logs: self.enable_logs.then(|| gds::ui::logs::Options {
                    app_id: Some(desktop::ID.into()),
                    app_name: "GDS Mail".into(),
                }),
                settings_load_error: self.settings_error,
                appearance: &mut appearance,
                font: &font,
                animations_enabled: self.display.animations_enabled,
            },
        )?;
        time::apply(self.display.dates);
        let ui = mailbox::UiState::new(gds, self.display);
        let host = mailbox::desktop::Host::new(
            title,
            self.account,
            self.offline,
            self.inbox.is_some(),
            self.process.checkpoints.clone(),
            mailbox::WindowServices::new(ui, self.process.hub.clone()),
        );
        let (requests, ready) = self
            .inbox
            .map(|inbox| (inbox.requests, inbox.ready))
            .unzip();
        host.start(self.first, requests, self.samples);
        if let Some(ready) = ready {
            ready.send_replace(true);
        }
        Ok(())
    }
}
