//! The desktop instance owns one executor, inbox monitor, renderer and draft checkpoint set.
use super::desktop::{self, Instance};
use crate::{
    entities::{desktop::Request, message::Message},
    features::{
        backup,
        draft::checkpoints::Checkpoints,
        render::Renderer,
        transport::{Account, monitor::Hub},
        workspace::display,
    },
    pages::mailbox,
};
use anyhow::{Context, Result};
use gds::app::ProcessResources;
use std::{path::PathBuf, rc::Rc, sync::Arc};

pub(super) fn launch(
    files: Vec<PathBuf>,
    account: Option<uuid::Uuid>,
    offline: bool,
    new_instance: bool,
    samples: &[&[u8]],
) -> Result<()> {
    let uris = crate::entities::desktop::uris(&files)?;
    let first = crate::entities::desktop::initial(&uris)?;
    let common = ProcessResources::new(false, None).context("Start the mail task supervisor")?;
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
    let (_bus, inbox) = match instance {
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
    let process = Rc::new(MailProcess::new(common));
    let result = process.run(first, inbox, account, offline, samples);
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
    renderer: Renderer,
    checkpoints: Checkpoints,
}

impl MailProcess {
    fn new(common: ProcessResources) -> Self {
        Self {
            renderer: Renderer::new(common.supervisor.scope()),
            hub: Arc::new(Hub::new()),
            checkpoints: Checkpoints::default(),
            common,
        }
    }

    fn run(
        self: &Rc<Self>,
        first: Request,
        inbox: Option<desktop::Inbox>,
        account: Option<uuid::Uuid>,
        offline: bool,
        samples: &[&[u8]],
    ) -> Result<()> {
        let account = Account::start(account)?;
        let display = display::load().unwrap_or_else(|error| {
            eprintln!("Cannot load mail display preferences: {error:#}");
            Default::default()
        });
        let catalog = crate::shared::i18n::catalog(display.language())?;
        let title = catalog.text("mail-title").unwrap_or("GDS Mail").to_owned();
        let samples = Rc::new(
            samples
                .iter()
                .map(|raw| Message::parse(raw))
                .collect::<Result<Vec<_>>>()?,
        );
        let supervisor = &self.common.supervisor;
        supervisor.block_on_named(
            "Read desktop appearance",
            self.common.desktop_appearance.prime(),
        )?;
        if let Err(error) =
            supervisor.block_on_named("Start mail renderer", self.renderer.warm_up())?
        {
            eprintln!("{error:#}");
        }
        let process = self.clone();
        zgui::app()
            .without_primary_window()
            .with_exit_policy(zgui::runtime::ExitPolicy::Explicit)
            .with_application_id(desktop::ID)
            .with_stylesheet(concat!(
                include_str!("../pages/mailbox/document.css"),
                "\n",
                include_str!("../pages/mailbox/document/receipts.css"),
                "\n",
                include_str!("../pages/mailbox/document/calendar.css"),
                "\n",
                include_str!("../pages/mailbox/compose.css"),
                "\n",
                include_str!("../pages/mailbox/chrome.css"),
                "\n",
                include_str!("../pages/mailbox/inbox.css"),
                "\n",
                include_str!("../pages/mailbox/conversations.css"),
                "\n",
                include_str!("../pages/mailbox/accounts.css"),
                "\n",
                include_str!("../pages/mailbox/contacts.css"),
                "\n",
                include_str!("../pages/mailbox/migration.css"),
                "\n",
                include_str!("../pages/mailbox/archive.css"),
                "\n",
                include_str!("../pages/mailbox/organize.css")
            ))
            .with_context(move || {
                let gds = process.common.install_gds();
                gds.i18n().install_catalog(catalog);
                let ui = mailbox::UiState::new(&gds, display);
                if let Err(error) = ui.apply_display(&gds) {
                    eprintln!("{error:#}");
                }
                gds.appearance().motion().follow_system();
                process.hub.listen(&process.common.supervisor.scope());
                let host = mailbox::desktop::Host::new(
                    title,
                    process.renderer.clone(),
                    account,
                    offline,
                    inbox.is_some(),
                    process.checkpoints.clone(),
                    mailbox::WindowServices::new(ui, process.hub.clone()),
                );
                let (requests, ready) = inbox.map(|inbox| (inbox.requests, inbox.ready)).unzip();
                host.start(first, requests, samples);
                if let Some(ready) = ready {
                    ready.send_replace(true);
                }
            })
            .run(|| ())
            .map_err(|error| anyhow::anyhow!(error.to_string()))
    }

    fn shutdown(&self) -> Result<()> {
        self.hub.stop();
        self.common.supervisor.scope().cancel();
        // Seal work admission before closing the worker. A retained page may still be awaiting
        // a frame; closing its renderer must precede waiting for the task scope to empty.
        let reaped = self
            .common
            .supervisor
            .runtime_handle()
            .block_on(self.renderer.shutdown())
            .context("Stop the mail renderer");
        self.hub.join();
        self.common.supervisor.shutdown();
        let saved = self.checkpoints.flush().context("Save pending mail drafts");
        match (saved, reaped) {
            (Err(drafts), Err(renderer)) => Err(drafts.context(format!("{renderer:#}"))),
            (result, renderer) => result.and(renderer),
        }
    }
}
