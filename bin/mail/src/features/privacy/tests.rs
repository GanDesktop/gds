use super::*;
use crate::{
    entities::privacy::{Concern, Scope},
    features::render,
};

fn identity(headers: &str) -> Message {
    Message::parse(format!("{headers}\r\n\r\nbody").as_bytes()).unwrap()
}

#[test]
fn ambiguous_sender_and_different_reply_never_inherit_rules() {
    let report = Some(Report {
        methods: vec!["DMARC pass".into()],
        aligned_domain: Some("sender.test".into()),
    });
    for (from, issue) in [
        (
            "From: A <a@sender.test>\r\nFrom: B <b@sender.test>",
            Concern::From,
        ),
        ("From: Group: a@sender.test, b@sender.test;", Concern::From),
        (
            "From: a@sender.test\r\nReply-To: other@sender.test",
            Concern::Reply,
        ),
        (
            "From: a@sender.test\r\nSender: other@sender.test",
            Concern::Sender,
        ),
        (
            "From: \"somebody@other.test\" <a@sender.test>",
            Concern::Display,
        ),
    ] {
        let mut m = identity(from);
        m.remote_id = Some((1, 1));
        assert!(m.identity.concerns.contains(&issue), "{from}");
        assert!(!verified(report.as_ref(), &m));
    }
    let mut message =
        identity("From: \"Library\" <Person@SENDER.test>\r\nReply-To: Person@sender.test");
    assert_eq!(
        message.identity.address.as_deref(),
        Some("Person@sender.test")
    );
    assert!(!verified(report.as_ref(), &message));
    message.remote_id = Some((1, 1));
    assert!(verified(report.as_ref(), &message));
    message.body_cached = false;
    assert!(!verified(report.as_ref(), &message));
}

#[test]
fn exceptions_are_durable_revocable_and_exact_per_account() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("privacy.sqlite3");
    let message = identity("From: contact@Sender.test");
    let alt = identity("From: CONTACT@sender.test");
    let sub = identity("From: contact@host.sender.test");
    let store = Store::open(&path).unwrap();
    store
        .rule("a", Scope::Address, "contact@sender.test", true)
        .unwrap();
    drop(store);
    let store = Store::open(&path).unwrap();
    assert!(store.load("a").unwrap().allows(&message.identity));
    assert!(!store.load("b").unwrap().allows(&message.identity));
    assert!(!store.load("a").unwrap().allows(&alt.identity));
    store
        .rule("a", Scope::Address, "contact@sender.test", false)
        .unwrap();
    assert!(!store.load("a").unwrap().allows(&message.identity));
    store.rule("a", Scope::Domain, "sender.test", true).unwrap();
    assert!(store.load("a").unwrap().allows(&alt.identity));
    assert!(!store.load("a").unwrap().allows(&sub.identity));
}

#[test]
fn host_list_matches_the_images_kept_by_original_view() {
    let body=b"Content-Type: text/html\r\n\r\n<img src='https://www.example.test/a'><img src='https://WWW.EXAMPLE.TEST/b'><img src='http://example.test:8000/a'><img src='https://user:secret@other.test/a'><img src='cid:part'><a href='https://link.test/'>Link</a><iframe><img src='https://frame.test/b'></iframe><div style='background-image:url(https://css.test/a)'>Title</div>";
    assert_eq!(
        render::external_origins(body).unwrap(),
        ["http://example.test:8000", "https://www.example.test"]
    );
    let offline = render::document(body, false).unwrap();
    assert!(!offline.contains("src=\"https://") && !offline.contains("src=\"http://"));
    let online = render::document(body, true).unwrap();
    assert!(
        online.contains("https://www.example.test/a")
            && online.contains("http://example.test:8000/a")
    );
    assert!(!online.contains("user:secret"));
}

#[tokio::test]
#[ignore = "requires GDS_MAIL_SERVO_VIEW, GDS_MAIL_AUTH_PYTHON with dkimpy/authres and openssl"]
async fn receiver_rules_control_real_servo_requests() {
    use crate::{
        features::render::{Renderer, Update},
        shared::view_protocol::Input,
    };
    use std::{fs, path::Path, time::Duration};
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        sync::mpsc,
    };
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("fixtures");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("bin/mail/tests/reader_privacy.py");
    let mut tracker = tokio::process::Command::new(
        std::env::var_os("GDS_MAIL_AUTH_PYTHON").unwrap_or_else(|| "python3".into()),
    )
    .args(["-B"])
    .arg(fixture)
    .arg(&folder)
    .arg("--serve")
    .stdout(Stdio::piped())
    .kill_on_drop(true)
    .spawn()
    .unwrap();
    let ready = tokio::time::timeout(
        Duration::from_secs(15),
        BufReader::new(tracker.stdout.take().unwrap())
            .lines()
            .next_line(),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(ready.is_some(), "tracker failed to generate fixtures");
    let pin: Boundary =
        serde_json::from_slice(&fs::read(folder.join("pin.json")).unwrap()).unwrap();
    validate(&pin).unwrap();
    let store = Store::open(&tmp.path().join("privacy.sqlite3")).unwrap();
    for account in ["first", "second"] {
        store.boundary(account, Some(&pin)).unwrap();
    }
    let renderer = Renderer::new(gds::service::task_manager::Scope::with_handle(
        tokio::runtime::Handle::current(),
        false,
    ));
    let paint = async |name: &str, account: &str, remote_id, expect_permission: bool| {
        let file = fs::read(folder.join(format!("{name}.eml"))).unwrap();
        let mut m = Message::parse(&file).unwrap();
        m.remote_id = remote_id;
        let policy = store.load(account).unwrap();
        let report = verify(&file, policy.boundary.as_ref().unwrap()).unwrap();
        let allow = verified(report.as_ref(), &m) && policy.allows(&m.identity);
        assert_eq!(allow, expect_permission, "{name}");
        let (input, rx) = mpsc::unbounded_channel();
        let (out, mut updates) = mpsc::channel(8);
        let engine = renderer.clone();
        let worker = tokio::spawn(async move { engine.read(&file, allow, rx, out).await });
        input
            .send(Input::Resize {
                width: 360,
                height: 300,
                scale: 1.,
                zoom: 100,
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if matches!(
                    updates.recv().await.expect("reader closed before load"),
                    Update::ToolsReady
                ) {
                    break;
                }
            }
        })
        .await
        .expect("load completion");
        drop(updates);
        drop(input);
        worker.await.unwrap().unwrap();
    };
    let delivered = Some((1, 1));
    let count = || fs::read_to_string(folder.join("requests.jsonl")).unwrap();
    paint("A", "first", delivered, false).await;
    assert_eq!(count(), "");
    store
        .rule("first", Scope::Address, "person@sender.test", true)
        .unwrap();
    paint("B", "first", delivered, true).await;
    for sample in ["other", "unsigned", "different-domain", "fail", "reply"] {
        paint(sample, "first", delivered, false).await;
    }
    paint("account2", "second", delivered, false).await;
    paint("A", "first", None, false).await;
    assert_eq!(count(), "\"/B.png\"\n");
    store
        .rule("first", Scope::Address, "person@sender.test", false)
        .unwrap();
    paint("C", "first", delivered, false).await;
    assert_eq!(count(), "\"/B.png\"\n");
    store
        .rule("first", Scope::Domain, "sender.test", true)
        .unwrap();
    paint("D", "first", delivered, true).await;
    paint("other", "first", delivered, true).await;
    assert_eq!(count(), "\"/B.png\"\n\"/D.png\"\n\"/other.png\"\n");
    tracker.kill().await.unwrap();
}
