use super::*;
use tokio::net::UnixStream;
use zbus::connection::Builder;

#[tokio::test]
async fn p2p_org_freedesktop_application_roundtrips_activate_open_and_actions() {
    assert_eq!(APP_BUS_NAME, "io.github.GanDesktop.GdsCalendar");
    assert_ne!(APP_BUS_NAME, "org.gnome.Shell.CalendarServer");
    let (server_sock, client_sock) = UnixStream::pair().unwrap();
    let (service, mut events) = DesktopApplicationService::new();
    let guid = zbus::Guid::generate();

    let server_fut = Builder::unix_stream(server_sock)
        .p2p()
        .server(guid)
        .unwrap()
        .serve_at(APP_OBJECT_PATH, service)
        .unwrap()
        .build();
    let client_fut = Builder::unix_stream(client_sock).p2p().build();
    let (_server_conn, client_conn) = tokio::try_join!(server_fut, client_fut).unwrap();

    // 1. Activate with Wayland xdg-activation-v1 token
    delegate_activate(&client_conn, Some("xdg-token-activate-1"))
        .await
        .unwrap();
    assert_eq!(
        events.recv().await,
        Some(DesktopActivation::ActivateWindow {
            activation_token: Some("xdg-token-activate-1".to_owned()),
        })
    );

    // 2. Open with .ics file URI + webcal:// feed URI + activation token
    let uris = vec![
        "file:///tmp/wayland-xdg-review.ics".to_owned(),
        "webcal://127.0.0.1:8080/feeds/releases.ics".to_owned(),
    ];
    delegate_open(&client_conn, &uris, Some("xdg-token-open-2"))
        .await
        .unwrap();
    assert_eq!(
        events.recv().await,
        Some(DesktopActivation::OpenUris {
            uris,
            activation_token: Some("xdg-token-open-2".to_owned()),
        })
    );

    // 3. ActivateAction("new-event") and ActivateAction("today")
    delegate_action(
        &client_conn,
        "new-event",
        &["2026-12-15".to_owned()],
        Some("xdg-token-3"),
    )
    .await
    .unwrap();
    assert_eq!(
        events.recv().await,
        Some(DesktopActivation::TriggerAction {
            action: DesktopAction::NewEvent,
            parameter: vec!["2026-12-15".to_owned()],
            activation_token: Some("xdg-token-3".to_owned()),
        })
    );

    delegate_action(&client_conn, "today", &[], None)
        .await
        .unwrap();
    assert_eq!(
        events.recv().await,
        Some(DesktopActivation::TriggerAction {
            action: DesktopAction::Today,
            parameter: Vec::new(),
            activation_token: None,
        })
    );
}
