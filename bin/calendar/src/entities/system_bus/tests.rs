use super::*;
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};
use zbus::connection::Builder;
use zbus::object_server::SignalEmitter;

struct MockLogin1;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl MockLogin1 {
    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, active: bool) -> zbus::Result<()>;
}

struct MockTimedate1 {
    timezone: String,
}

#[zbus::interface(name = "org.freedesktop.timedate1")]
impl MockTimedate1 {
    #[zbus(property)]
    fn timezone(&self) -> &str {
        &self.timezone
    }
}

#[tokio::test]
async fn p2p_system_bus_emits_resume_and_timezone_change_events() {
    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    let guid = zbus::Guid::generate();

    let server_fut = Builder::unix_stream(server_sock)
        .p2p()
        .server(guid)
        .unwrap()
        .serve_at(LOGIN1_OBJECT_PATH, MockLogin1)
        .unwrap()
        .serve_at(
            TIMEDATE1_OBJECT_PATH,
            MockTimedate1 {
                timezone: "Asia/Shanghai".to_owned(),
            },
        )
        .unwrap()
        .build();
    let client_fut = Builder::unix_stream(client_sock).p2p().build();
    let (server_conn, client_conn) = tokio::try_join!(server_fut, client_fut).unwrap();

    // Subscribe BEFORE emitting signals so zero race is possible.
    let watcher = SystemBusWatcher::subscribe(&client_conn).await.unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (shutdown_tx, shutdown_rx) = oneshot::channel();

    let emitter_flow = async {
        let login_iface = server_conn
            .object_server()
            .interface::<_, MockLogin1>(LOGIN1_OBJECT_PATH)
            .await
            .unwrap();
        let td_iface = server_conn
            .object_server()
            .interface::<_, MockTimedate1>(TIMEDATE1_OBJECT_PATH)
            .await
            .unwrap();

        // 1. PrepareForSleep(true) = suspending (ignored), then PrepareForSleep(false) = resumed!
        MockLogin1::prepare_for_sleep(login_iface.signal_emitter(), true)
            .await
            .unwrap();
        MockLogin1::prepare_for_sleep(login_iface.signal_emitter(), false)
            .await
            .unwrap();
        assert_eq!(rx.recv().await, Some(SystemClockEvent::ResumedFromSleep));

        // 2. Real org.freedesktop.timedate1 Timezone property change -> PropertiesChanged signal!
        {
            let mut iface_mut = td_iface.get_mut().await;
            iface_mut.timezone = "Europe/Berlin".to_owned();
            iface_mut
                .timezone_changed(td_iface.signal_emitter())
                .await
                .unwrap();
        }
        assert_eq!(
            rx.recv().await,
            Some(SystemClockEvent::TimezoneChanged(Some(
                "Europe/Berlin".to_owned()
            )))
        );

        let _ = shutdown_tx.send(());
    };

    tokio::join!(watcher.run(tx, shutdown_rx), emitter_flow);
}
