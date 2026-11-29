use crate::entities::desktop::Request;
use anyhow::Result;
use std::collections::HashMap;
use tokio::sync::mpsc;
use zbus::{
    Connection,
    fdo::{RequestNameFlags, RequestNameReply},
    zvariant::OwnedValue,
};

pub(crate) const ID: &str = "io.github.GanDesktop.Mail";
const PATH: &str = "/io/github/GanDesktop/Mail";
const IFACE: &str = "org.freedesktop.Application";
struct Application(mpsc::Sender<Request>);
impl Application {
    async fn route(
        &self,
        uris: &[String],
        data: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        let token = ["activation-token", "desktop-startup-id"]
            .into_iter()
            .find_map(|key| <&str>::try_from(data.get(key)?).ok())
            .unwrap_or_default()
            .to_owned();
        let request = Request::from_uris(uris, token)
            .map_err(|e| zbus::fdo::Error::InvalidArgs(e.to_string()))?;
        self.0
            .send(request)
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Mail has closed".into()))
    }
}
#[zbus::interface(name = "org.freedesktop.Application")]
impl Application {
    async fn activate(&self, platform_data: HashMap<String, OwnedValue>) -> zbus::fdo::Result<()> {
        self.route(&[], platform_data).await
    }
    async fn open(
        &self,
        uris: Vec<String>,
        platform_data: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        self.route(&uris, platform_data).await
    }
    async fn activate_action(
        &self,
        action_name: String,
        _parameter: Vec<OwnedValue>,
        _platform_data: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        Err(zbus::fdo::Error::InvalidArgs(format!(
            "Unknown application action: {action_name}"
        )))
    }
}
pub(super) enum Instance {
    Standalone,
    Owner(Connection, mpsc::Receiver<Request>),
    Forwarded,
}
pub(super) async fn connect(uris: &[String], request: &Request, forward: bool) -> Result<Instance> {
    let (tx, rx) = mpsc::channel(32);
    let Ok(connection) = Connection::session().await else {
        return Ok(Instance::Standalone);
    };
    connection.object_server().at(PATH, Application(tx)).await?;
    match connection
        .request_name_with_flags(ID, RequestNameFlags::DoNotQueue.into())
        .await
    {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {
            return Ok(Instance::Owner(connection, rx));
        }
        Err(zbus::Error::NameTaken) | Ok(_) => {}
        Err(e) => return Err(e.into()),
    }
    if !forward {
        return Ok(Instance::Standalone);
    }
    let mut data: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
    if !request.token.is_empty() {
        data.insert("activation-token", request.token.as_str().into());
    }
    if uris.is_empty() {
        connection
            .call_method(Some(ID), PATH, Some(IFACE), "Activate", &(data,))
            .await?;
    } else {
        connection
            .call_method(Some(ID), PATH, Some(IFACE), "Open", &(uris, data))
            .await?;
    }
    Ok(Instance::Forwarded)
}
