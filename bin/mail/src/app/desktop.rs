use crate::entities::desktop::Request;
use anyhow::Result;
use futures_lite::StreamExt;
use std::{collections::HashMap, time::Duration};
use tokio::sync::{mpsc, watch};
use zbus::{
    Connection,
    fdo::{RequestNameFlags, RequestNameReply},
    zvariant::OwnedValue,
};

pub(crate) const ID: &str = "io.github.GanDesktop.Mail";
const PATH: &str = "/io/github/GanDesktop/Mail";
const IFACE: &str = "org.freedesktop.Application";
struct Application {
    requests: mpsc::Sender<Request>,
    ready: watch::Receiver<bool>,
}
impl Application {
    fn channel() -> (Self, Inbox) {
        let (sender, requests) = mpsc::channel(32);
        let (ready, startup) = watch::channel(false);
        (
            Self {
                requests: sender,
                ready: startup,
            },
            Inbox { requests, ready },
        )
    }

    fn token(data: &HashMap<String, OwnedValue>) -> String {
        ["activation-token", "desktop-startup-id"]
            .into_iter()
            .find_map(|k| <&str>::try_from(data.get(k)?).ok())
            .unwrap_or_default()
            .to_owned()
    }
    async fn route(
        &self,
        uris: &[String],
        data: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        let token = Self::token(&data);
        let request = Request::from_uris(uris, token)
            .map_err(|e| zbus::fdo::Error::InvalidArgs(e.to_string()))?;
        self.send(request).await
    }

    async fn send(&self, request: Request) -> zbus::fdo::Result<()> {
        // The bus name can be claimed before opening the profile or creating the first window.
        // A concurrent launcher must observe a startup failure rather than a lost open request.
        self.ready
            .clone()
            .wait_for(|ready| *ready)
            .await
            .map_err(|_| zbus::fdo::Error::Failed("Mail could not start".into()))?;
        self.requests
            .send(request)
            .await
            .map_err(|_| zbus::fdo::Error::Disconnected("Mail has closed".into()))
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
        parameter: Vec<OwnedValue>,
        platform_data: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        let id = match (action_name.as_str(), parameter.as_slice()) {
            ("open-arrival", [token]) => <&str>::try_from(token)
                .ok()
                .and_then(|s| uuid::Uuid::parse_str(s).ok()),
            _ => None,
        }
        .ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs("Expected an open-arrival notification token".into())
        })?;
        self.send(Request {
            targets: vec![crate::entities::desktop::Target::Arrival(id)],
            token: Self::token(&platform_data),
        })
        .await
    }
}

pub(super) struct Inbox {
    pub(super) requests: mpsc::Receiver<Request>,
    pub(super) ready: watch::Sender<bool>,
}

pub(super) enum Instance {
    Standalone,
    Owner(Connection, Inbox),
    Forwarded,
}
pub(super) async fn connect(uris: &[String], request: &Request, forward: bool) -> Result<Instance> {
    let Ok(connection) = Connection::session().await else {
        return Ok(Instance::Standalone);
    };
    let (service, inbox) = Application::channel();
    connection.object_server().at(PATH, service).await?;
    loop {
        match connection
            .request_name_with_flags(ID, RequestNameFlags::DoNotQueue.into())
            .await
        {
            Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => {
                return Ok(Instance::Owner(connection, inbox));
            }
            Err(zbus::Error::NameTaken) | Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        if !forward {
            return Ok(Instance::Standalone);
        }

        // An exiting owner can still hold the bus name after its UI receiver closes.
        // Subscribe before forwarding so we can wait for its release without losing a signal.
        let bus = zbus::fdo::DBusProxy::new(&connection).await?;
        let mut owners = bus.receive_name_owner_changed_with_args(&[(0, ID)]).await?;
        match forward_request(&connection, uris, request)
            .await
            .map_err(zbus::fdo::Error::from)
        {
            Ok(()) => return Ok(Instance::Forwarded),
            Err(zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_)) => {}
            Err(zbus::fdo::Error::Disconnected(reason)) if reason == "Mail has closed" => {
                if !matches!(
                    tokio::time::timeout(Duration::from_secs(10), owners.next()).await,
                    Ok(Some(_))
                ) {
                    return Err(zbus::fdo::Error::Disconnected(reason).into());
                }
            }
            Err(error) => return Err(error.into()),
        }
    }
}

async fn forward_request(
    connection: &Connection,
    uris: &[String],
    request: &Request,
) -> zbus::Result<()> {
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
    Ok(())
}

#[cfg(test)]
mod tests;
