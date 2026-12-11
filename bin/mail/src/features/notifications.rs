//! Publish committed INBOX arrivals to the desktop. Notification payloads never contain a
//! sender, account name, subject or message body. Only opaque local tokens cross the bus.
use crate::{
    entities::{
        inbox::{
            Store,
            notifications::{Group, Target},
        },
        workspace::{Notice, Store as Preferences},
    },
    shared::data::{data_dir, database_path},
};
use anyhow::Result;
use futures_lite::StreamExt;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zbus::{Connection, Proxy, zvariant::Value};

const SERVICE: &str = "org.freedesktop.Notifications";
const OBJECT: &str = "/org/freedesktop/Notifications";
#[derive(Clone)]
pub(crate) struct Captions {
    pub new_mail: String,
    pub open: String,
}
pub(crate) type Open = (Uuid, String);
pub(crate) fn resolve(id: Uuid) -> Result<Option<Target>> {
    Store::open(&database_path()?)?.notice_target(id)
}

fn own_publisher() -> Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(data_dir()?.join("desktop-notifications.lock"))?;
    file.try_lock()?;
    let path = database_path()?;
    if path.exists() {
        Store::open(&path)?.recover_notices()?;
    }
    Ok(file)
}
fn ready(enabled: fn() -> Result<HashSet<String>>) -> Result<Vec<Group>> {
    let path = database_path()?;
    if !path.exists() {
        return Ok(vec![]);
    }
    let mut db = Store::open(&path)?;
    if !db.pending_notices()? {
        return Ok(vec![]);
    }
    let enabled = enabled()?;
    let prefs = Preferences::open(&data_dir()?)?;
    let mut result = vec![];
    for group in db.claim_notices()? {
        if enabled.contains(&group.target.account)
            && prefs
                .notices(&group.target.account)
                .is_ok_and(|n| n.allows(Notice::Arrivals))
        {
            result.push(group)
        } else {
            db.complete_notice(group.token)?;
        }
    }
    Ok(result)
}
async fn privacy(c: &Connection, system: Option<&Connection>) -> bool {
    async fn state(c: &Connection, system: Option<&Connection>) -> Option<bool> {
        let mut unlocked = false;
        if let Ok(p) = Proxy::new(
            c,
            "org.freedesktop.ScreenSaver",
            "/org/freedesktop/ScreenSaver",
            "org.freedesktop.ScreenSaver",
        )
        .await
            && let Ok(active) = p.call::<_, _, bool>("GetActive", &()).await
        {
            if active {
                return Some(true);
            }
            unlocked = true;
        }
        if let Some(bus) = system
            && let Ok(session) = Proxy::new(
                bus,
                "org.freedesktop.login1",
                "/org/freedesktop/login1/session/self",
                "org.freedesktop.login1.Session",
            )
            .await
            && let Ok(locked) = session.get_property::<bool>("LockedHint").await
        {
            return Some(locked);
        }
        unlocked.then_some(false)
    }
    tokio::time::timeout(Duration::from_secs(1), state(c, system))
        .await
        .ok()
        .flatten()
        .unwrap_or(true)
}
struct Banner {
    id: u32,
    count: i64,
    token: Uuid,
    activation: String,
    private: bool,
}
#[derive(Default)]
struct Native {
    owner: String,
    actionable: bool,
    accounts: HashMap<String, Banner>,
}
impl Native {
    async fn send(
        &mut self,
        c: &Connection,
        p: &Proxy<'_>,
        group: &Group,
        words: &Captions,
        private: bool,
    ) -> Result<()> {
        let dbus = zbus::fdo::DBusProxy::new(c).await?;
        let owner = dbus.get_name_owner(SERVICE.try_into()?).await?;
        if self.owner != owner.as_str() {
            self.accounts.clear();
            let caps: Vec<String> = p.call("GetCapabilities", &()).await?;
            self.actionable = caps.iter().any(|s| s == "actions");
            self.owner = owner.to_string();
        }
        anyhow::ensure!(
            self.actionable,
            "Desktop notification service cannot open mail"
        );
        let prior = self.accounts.get(&group.target.account);
        let id = prior.map_or(0, |n| n.id);
        let count = prior.map_or(0, |n| n.count).saturating_add(group.count);
        let id = Self::publish(p, words, id, count, private, false).await?;
        self.accounts.insert(
            group.target.account.clone(),
            Banner {
                id,
                count,
                token: group.token,
                activation: String::new(),
                private,
            },
        );
        Ok(())
    }
    async fn publish(
        p: &Proxy<'_>,
        words: &Captions,
        id: u32,
        count: i64,
        private: bool,
        silent: bool,
    ) -> Result<u32> {
        let title = if private {
            words.new_mail.clone()
        } else {
            format!("{} · {count}", words.new_mail)
        };
        let actions = vec!["default", words.open.as_str()];
        let hints = HashMap::from([
            ("desktop-entry", Value::from("io.github.GanDesktop.Mail")),
            ("category", Value::from("email.arrived")),
            ("suppress-sound", Value::from(silent)),
        ]);
        Ok(p.call(
            "Notify",
            &(
                "GDS Mail",
                id,
                "io.github.GanDesktop.Mail",
                title,
                "",
                actions,
                hints,
                if private { 0_i32 } else { -1 },
            ),
        )
        .await?)
    }
    async fn conceal(
        &mut self,
        c: &Connection,
        system: Option<&Connection>,
        p: &Proxy<'_>,
        words: &Captions,
    ) {
        if !self.accounts.values().any(|n| !n.private) || !privacy(c, system).await {
            return;
        }
        let owner = match zbus::fdo::DBusProxy::new(c).await {
            Ok(d) => d
                .get_name_owner(SERVICE.try_into().expect("static notifications name"))
                .await
                .ok(),
            Err(_) => None,
        };
        if owner.as_ref().map(|n| n.as_str()) != Some(self.owner.as_str()) {
            self.accounts.clear();
            return;
        }
        for n in self.accounts.values_mut().filter(|n| !n.private) {
            if let Ok(id) = Self::publish(p, words, n.id, n.count, true, true).await {
                n.id = id;
                n.private = true;
            }
        }
    }
    fn event(&mut self, msg: zbus::Message) -> Option<(u32, Open)> {
        let h = msg.header();
        if h.sender()?.as_str() != self.owner {
            return None;
        }
        match h.member()?.as_str() {
            "ActivationToken" => {
                let (id, token) = msg.body().deserialize::<(u32, String)>().ok()?;
                if let Some(n) = self.accounts.values_mut().find(|n| n.id == id) {
                    n.activation = token;
                }
                None
            }
            "ActionInvoked" => {
                let (id, action) = msg.body().deserialize::<(u32, String)>().ok()?;
                if action != "default" {
                    return None;
                }
                let key = self.accounts.iter().find(|(_, n)| n.id == id)?.0.clone();
                let n = self.accounts.remove(&key)?;
                Some((id, (n.token, n.activation)))
            }
            "NotificationClosed" => {
                let (id, _) = msg.body().deserialize::<(u32, u32)>().ok()?;
                self.accounts.retain(|_, n| n.id != id);
                None
            }
            _ => None,
        }
    }
}
async fn portal(c: &Connection, group: &Group, words: &Captions, private: bool) -> Result<()> {
    use sha2::{Digest, Sha256};
    let proxy = Proxy::new(
        c,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Notification",
    )
    .await?;
    let token = group.token.to_string();
    let version = proxy.get_property::<u32>("version").await?;
    // A v1 portal has no lock-screen presentation hints. Use the generic title
    // there even when the notification was posted on an unlocked desktop.
    let body = format!("{} · {}", words.new_mail, group.count);
    let mut payload = HashMap::from([
        ("title", Value::from(words.new_mail.as_str())),
        ("default-action", Value::from("app.open-arrival")),
        ("default-action-target", Value::from(token.as_str())),
    ]);
    if version >= 2 {
        // This spelling is the wire value specified by the portal.
        payload.insert(
            "display-hint",
            Value::from(vec!["hide-content-on-lockscreen"]),
        );
        if !private {
            payload.insert("body", Value::from(body.as_str()));
        }
    }
    let id = format!(
        "incoming-{:x}",
        Sha256::digest(group.target.account.as_bytes())
    );
    let _: () = proxy.call("AddNotification", &(id, payload)).await?;
    Ok(())
}

pub(crate) async fn run(
    scope: gds::service::task_manager::Scope,
    mut changes: watch::Receiver<u64>,
    open: mpsc::Sender<Open>,
    captions: watch::Receiver<Captions>,
    enabled: fn() -> Result<HashSet<String>>,
    cancel: CancellationToken,
) {
    let retry = Duration::from_secs(8);
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let connected = async {
            let _exclusive = scope
                .spawn_blocking_named("Acquire mail notification publisher", own_publisher)
                .await??;
            let conn = Connection::session().await?;
            let system = tokio::time::timeout(Duration::from_secs(1), Connection::system())
                .await
                .ok()
                .and_then(Result::ok);
            let proxy = Proxy::new(&conn, SERVICE, OBJECT, SERVICE).await?;
            let mut signals = proxy.receive_all_signals().await?;
            let mut native = Native::default();
            let mut interval = tokio::time::interval(Duration::from_secs(1));
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut dirty = true;
            let mut next_scan = tokio::time::Instant::now();
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => return Ok::<(),anyhow::Error>(()),
                    result = changes.changed() => {
                        if result.is_err(){return Ok(())}
                        dirty=true;
                    },
                    message = signals.next() => {
                        let Some(message)=message else {anyhow::bail!("Notification service disconnected")};
                        if let Some((id, action))=native.event(message) {
                            let _=open.send(action).await;
                            let _:zbus::Result<()>=proxy.call("CloseNotification",&(id,)).await;
                        }
                    },
                    _ = interval.tick() => {
                        let words=captions.borrow().clone();
                        native.conceal(&conn,system.as_ref(),&proxy,&words).await;
                        let now=tokio::time::Instant::now();
                        if !dirty && now<next_scan {continue;}
                        dirty=false;
                        next_scan=now+retry;
                        let groups=scope.spawn_blocking_named("Read pending mail notifications", move||ready(enabled)).await??;
                        if groups.is_empty(){continue;}
                        let private=privacy(&conn,system.as_ref()).await;
                        for group in groups {
                            let posted=native.send(&conn,&proxy,&group,&words,private).await.is_ok()
                                || portal(&conn,&group,&words,private).await.is_ok();
                            scope.spawn_blocking_named("Record mail notification delivery", move||{
                                let mut db=Store::open(&database_path()?)?;
                                if posted {db.complete_notice(group.token)} else {db.retry_notice(&group)}
                            }).await??;
                        }
                    }
                }
            }
        };
        tokio::select! {_=cancel.cancelled()=>return,result=connected=>{if result.is_ok(){return}}}
        tokio::select! {_=cancel.cancelled()=>return,_=tokio::time::sleep(retry)=>{}}
    }
}
