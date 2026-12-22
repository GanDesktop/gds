//! Pure-`zbus` StatusNotifierItem (`org.kde.StatusNotifierItem`) and `com.canonical.dbusmenu`
//! system tray export for GDS Calendar.
//!
//! Uses only `zbus` over Tokio and short-lived `std::sync::Mutex` guards (zero `async-io`, zero
//! `tokio::sync::Mutex`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const SNI_ITEM_ID: &str = "io.github.GanDesktop.GdsCalendar";
const SNI_OBJECT_PATH: &str = "/StatusNotifierItem";
const MENU_OBJECT_PATH: &str = "/MenuBar";
const WATCHER_BUS_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_OBJECT_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_INTERFACE: &str = "org.kde.StatusNotifierWatcher";

/// Action emitted when the user activates the tray icon or chooses a menu entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayCommand {
    ToggleWindow,
    SyncNow,
    Quit,
}

/// Live summary displayed in the tray tooltip and disabled header menu row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySummary {
    pub title: String,
    pub next_event_label: String,
    pub tooltip_body: String,
}

impl Default for TraySummary {
    fn default() -> Self {
        Self {
            title: "GDS Calendar".to_owned(),
            next_event_label: "No upcoming events".to_owned(),
            tooltip_body: "No upcoming events".to_owned(),
        }
    }
}

/// Errors produced when exporting the SNI tray interfaces onto a `zbus::Connection`.
#[derive(Debug, thiserror::Error)]
pub enum TrayError {
    #[error("D-Bus tray error: {0}")]
    Dbus(#[from] zbus::Error),
}

/// Keeps the exported tray D-Bus connection alive and allows live summary updates.
#[derive(Clone)]
pub struct TrayHandle {
    summary: Arc<Mutex<TraySummary>>,
    _connection: zbus::Connection,
}

impl TrayHandle {
    /// Updates the tooltip and next-event header row shown by the tray host.
    pub fn update_summary(&self, summary: TraySummary) {
        let mut guard = self.summary.lock().unwrap_or_else(PoisonError::into_inner);
        *guard = summary;
    }
}

struct StatusNotifierItem {
    summary: Arc<Mutex<TraySummary>>,
    sender: mpsc::UnboundedSender<TrayCommand>,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        SNI_ITEM_ID
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.summary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .title
            .clone()
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        SNI_ITEM_ID
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::from(ObjectPath::from_static_str_unchecked(MENU_OBJECT_PATH))
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<(i32, i32, Vec<u8>)>, String, String) {
        let guard = self.summary.lock().unwrap_or_else(PoisonError::into_inner);
        (
            SNI_ITEM_ID.to_owned(),
            Vec::new(),
            guard.title.clone(),
            guard.tooltip_body.clone(),
        )
    }

    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.sender.send(TrayCommand::ToggleWindow);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.sender.send(TrayCommand::ToggleWindow);
    }

    fn context_menu(&self, _x: i32, _y: i32) {
        let _ = self.sender.send(TrayCommand::ToggleWindow);
    }
}

struct DbusMenu {
    summary: Arc<Mutex<TraySummary>>,
    sender: mpsc::UnboundedSender<TrayCommand>,
}

type MenuLayout = (u32, (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>));

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    fn get_layout(
        &self,
        _parent_id: i32,
        _recursion_depth: i32,
        _property_names: Vec<String>,
    ) -> MenuLayout {
        let next_event = self
            .summary
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .next_event_label
            .clone();

        let mut root_props = HashMap::new();
        if let Ok(val) = Value::from("submenu").try_to_owned() {
            root_props.insert("children-display".to_owned(), val);
        }

        let children = vec![
            menu_child(1, &next_event, false),
            menu_child(2, "Show / Hide Calendar", true),
            menu_child(3, "Sync Now", true),
            menu_child(4, "Quit", true),
        ]
        .into_iter()
        .flatten()
        .collect();

        (1, (0, root_props, children))
    }

    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        if event_id != "clicked" {
            return;
        }
        let cmd = match id {
            2 => TrayCommand::ToggleWindow,
            3 => TrayCommand::SyncNow,
            4 => TrayCommand::Quit,
            _ => return,
        };
        let _ = self.sender.send(cmd);
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
}

fn menu_child(id: i32, label: &str, enabled: bool) -> Option<OwnedValue> {
    let mut props: HashMap<&'static str, Value<'_>> = HashMap::with_capacity(2);
    props.insert("label", Value::from(label));
    props.insert("enabled", Value::from(enabled));
    let empty_children: Vec<Value<'_>> = Vec::new();
    Value::from((id, props, empty_children)).try_to_owned().ok()
}

/// Serves `/StatusNotifierItem` and `/MenuBar` on `connection`, optionally registering with
/// `org.kde.StatusNotifierWatcher`.
///
/// # Errors
///
/// Fails if serving either D-Bus interface on `connection` fails.
pub async fn register_tray_on_connection(
    connection: zbus::Connection,
    register_with_watcher: bool,
) -> Result<(TrayHandle, mpsc::UnboundedReceiver<TrayCommand>), TrayError> {
    let summary = Arc::new(Mutex::new(TraySummary::default()));
    let (sender, receiver) = mpsc::unbounded_channel();

    connection
        .object_server()
        .at(
            SNI_OBJECT_PATH,
            StatusNotifierItem {
                summary: Arc::clone(&summary),
                sender: sender.clone(),
            },
        )
        .await?;
    connection
        .object_server()
        .at(
            MENU_OBJECT_PATH,
            DbusMenu {
                summary: Arc::clone(&summary),
                sender,
            },
        )
        .await?;

    if register_with_watcher {
        let well_known = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let service_name = match connection.request_name(well_known.as_str()).await {
            Ok(()) => well_known,
            Err(error) => {
                tracing::debug!(%error, "could not claim SNI well-known name; using unique name");
                connection
                    .unique_name()
                    .map(|n| n.as_str().to_owned())
                    .unwrap_or(well_known)
            }
        };
        if let Ok(watcher) = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&connection)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .destination(WATCHER_BUS_NAME)
            .and_then(|b| b.path(WATCHER_OBJECT_PATH))
            .and_then(|b| b.interface(WATCHER_INTERFACE))
        {
            match watcher.build().await {
                Ok(proxy) => {
                    if let Err(error) = proxy
                        .call_method("RegisterStatusNotifierItem", &(service_name.as_str(),))
                        .await
                    {
                        tracing::debug!(%error, "StatusNotifierWatcher registration unavailable");
                    }
                }
                Err(error) => {
                    tracing::debug!(%error, "StatusNotifierWatcher proxy unavailable");
                }
            }
        }
    }

    Ok((
        TrayHandle {
            summary,
            _connection: connection,
        },
        receiver,
    ))
}

/// Connects to the user's session D-Bus and exports the SNI system tray item.
///
/// # Errors
///
/// Fails if no session D-Bus daemon is reachable or exporting tray interfaces fails.
pub async fn register_session_tray()
-> Result<(TrayHandle, mpsc::UnboundedReceiver<TrayCommand>), TrayError> {
    let connection = zbus::Connection::session().await?;
    register_tray_on_connection(connection, true).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixStream;
    use zbus::connection::Builder;

    #[tokio::test]
    async fn p2p_sni_tray_and_dbusmenu_roundtrip_and_live_summary_update() {
        let (server_sock, client_sock) = UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();

        let server_fut = Builder::unix_stream(server_sock)
            .p2p()
            .server(guid)
            .unwrap()
            .build();
        let client_fut = Builder::unix_stream(client_sock).p2p().build();
        let (server_conn, client_conn) = tokio::try_join!(server_fut, client_fut).unwrap();

        let (handle, mut cmds) = register_tray_on_connection(server_conn, false)
            .await
            .unwrap();

        let sni = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&client_conn)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .destination(SNI_ITEM_ID)
            .unwrap()
            .path(SNI_OBJECT_PATH)
            .unwrap()
            .interface("org.kde.StatusNotifierItem")
            .unwrap()
            .build()
            .await
            .unwrap();
        assert_eq!(sni.get_property::<String>("Id").await.unwrap(), SNI_ITEM_ID);
        assert_eq!(
            sni.get_property::<String>("Title").await.unwrap(),
            "GDS Calendar"
        );
        assert_eq!(
            sni.get_property::<String>("Status").await.unwrap(),
            "Active"
        );
        let tip: (String, Vec<(i32, i32, Vec<u8>)>, String, String) =
            sni.get_property("ToolTip").await.unwrap();
        assert_eq!(tip.2, "GDS Calendar");
        assert_eq!(tip.3, "No upcoming events");

        sni.call_method("Activate", &(0_i32, 0_i32)).await.unwrap();
        assert_eq!(cmds.recv().await, Some(TrayCommand::ToggleWindow));

        let menu = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(&client_conn)
            .cache_properties(zbus::proxy::CacheProperties::No)
            .destination(SNI_ITEM_ID)
            .unwrap()
            .path(MENU_OBJECT_PATH)
            .unwrap()
            .interface("com.canonical.dbusmenu")
            .unwrap()
            .build()
            .await
            .unwrap();

        let (_, (root_id, _root_props, children)): MenuLayout = menu
            .call_method("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
        assert_eq!(root_id, 0);
        assert_eq!(children.len(), 4);

        let empty_data = Value::from("").try_to_owned().unwrap();
        menu.call_method("Event", &(3_i32, "clicked", &empty_data, 0_u32))
            .await
            .unwrap();
        assert_eq!(cmds.recv().await, Some(TrayCommand::SyncNow));

        handle.update_summary(TraySummary {
            title: "GDS Calendar".to_owned(),
            next_event_label: "14:00 Wayland Sync".to_owned(),
            tooltip_body: "Next: 14:00 Wayland Sync".to_owned(),
        });
        let updated_tip: (String, Vec<(i32, i32, Vec<u8>)>, String, String) =
            sni.get_property("ToolTip").await.unwrap();
        assert_eq!(updated_tip.3, "Next: 14:00 Wayland Sync");

        let (_, (_, _, updated_children)): MenuLayout = menu
            .call_method("GetLayout", &(0_i32, -1_i32, Vec::<String>::new()))
            .await
            .unwrap()
            .body()
            .deserialize()
            .unwrap();
        let first_child: (i32, HashMap<String, OwnedValue>, Vec<OwnedValue>) =
            updated_children[0].clone().try_into().unwrap();
        assert_eq!(first_child.0, 1);
        let label = first_child
            .1
            .get("label")
            .unwrap()
            .downcast_ref::<zbus::zvariant::Str<'_>>()
            .unwrap();
        assert_eq!(label.as_str(), "14:00 Wayland Sync");
    }
}
