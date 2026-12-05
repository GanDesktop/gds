use super::{Application, Inbox};
use crate::entities::desktop::Request;

fn request(token: &str) -> Request {
    Request {
        targets: Vec::new(),
        token: token.into(),
    }
}

#[tokio::test]
async fn concurrent_opens_wait_for_the_host_and_warm_requests_survive_startup_signal_drop() {
    let (
        app,
        Inbox {
            mut requests,
            ready,
        },
    ) = Application::channel();
    let first = app.send(request("first"));
    tokio::pin!(first);
    tokio::select! {
        biased;
        result = &mut first => panic!("Unready mail host acknowledged a request: {result:?}"),
        () = std::future::ready(()) => {}
    }
    assert!(requests.try_recv().is_err());
    ready.send_replace(true);
    drop(ready);
    first.await.unwrap();
    app.send(request("second")).await.unwrap();
    assert_eq!(requests.recv().await.unwrap().token, "first");
    assert_eq!(requests.recv().await.unwrap().token, "second");
}

#[tokio::test]
async fn failed_startup_or_closed_host_rejects_the_open_request() {
    let (
        app,
        Inbox {
            mut requests,
            ready,
        },
    ) = Application::channel();
    drop(ready);
    assert!(app.send(request("failed startup")).await.is_err());
    assert!(requests.try_recv().is_err());

    let (app, Inbox { requests, ready }) = Application::channel();
    ready.send_replace(true);
    drop(requests);
    assert!(matches!(
        app.send(request("closed")).await,
        Err(zbus::fdo::Error::Disconnected(_))
    ));
}
